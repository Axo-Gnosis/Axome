use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axo::{Axo, Command, ConfigLayer, ConfigSource, PromptRequest, SessionOptions, UserConfig};
use axo_ai::testing::{reply_text, reply_tool_calls};
use axo_ai::{FileCredentialStore, Models, ModelsConfig, ModelsOptions, ScriptedApi, ScriptedTurn};
use axome_protocol::chat::{
    ChatAnswer, ChatAnswerValue, ChatAskBlock, ChatBackend, ChatBlock, ChatCapabilities,
    ChatChangeGroup, ChatCommandKind, ChatEntry, ChatEntryBody, ChatEvent, ChatForkOutcome,
    ChatJobKind, ChatJobStatus, ChatLinkTarget, ChatLive, ChatOutputChunk, ChatOutputStream,
    ChatPart, ChatRunOutcome, ChatServiceTier, ChatThinking,
};
use axome_protocol::file_diff::GitStatus;
use axome_protocol::memory::{MemoryCaptureQuery, MemoryCaptureTrigger, MemoryFactOutcome};
use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::engine::Engine;
use super::{live, AxoService};
use crate::events::{EventSink, HostEvent};
use crate::services::db::DatabaseService;
use crate::services::notes::NotesService;

struct FixtureConfig(Value);

impl ConfigSource for FixtureConfig {
    fn user(&self) -> Result<UserConfig, axo::Error> {
        Ok(UserConfig {
            layer: ConfigLayer {
                origin: "fixture".into(),
                settings: Some(self.0.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    fn project(&self, cwd: &Path) -> Result<ConfigLayer, axo::Error> {
        Ok(ConfigLayer {
            agent_roots: vec![cwd.join(".axome/axo/agents")],
            ..Default::default()
        })
    }
}

type Events = Arc<Mutex<Vec<ChatEvent>>>;

struct Fixture {
    service: Arc<AxoService>,
    folder: PathBuf,
    dir: PathBuf,
    api: Arc<ScriptedApi>,
    host_events: Arc<Mutex<Vec<HostEvent>>>,
}

impl Fixture {
    async fn new(turns: Vec<ScriptedTurn>) -> Self {
        Self::with_settings(turns, json!({})).await
    }

    async fn with_settings(turns: Vec<ScriptedTurn>, settings: Value) -> Self {
        let host_events = Arc::new(Mutex::new(Vec::new()));
        let collected = Arc::clone(&host_events);
        let events: EventSink<HostEvent> = Arc::new(move |event| {
            collected.lock().push(event);
            Ok(())
        });
        let dir = std::env::temp_dir().join(format!("axome-axo-{}", uuid::Uuid::new_v4()));
        let folder = dir.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::fs::create_dir_all(folder.join("docs")).unwrap();
        std::fs::write(folder.join("src/lib.rs"), "pub fn hello() {}\n").unwrap();
        std::fs::write(folder.join("docs/guide.md"), "# Guide\n").unwrap();
        std::fs::write(folder.join("notes.txt"), "Remember the greeting.\n").unwrap();
        std::fs::write(folder.join("pixel.png"), pixel()).unwrap();
        write_skill(
            &folder,
            "greet",
            "<name> [tone]",
            "Say hello to $1 in a ${2:-friendly} tone.",
        );
        let config = ModelsConfig::parse_jsonc(
            &json!({"providers": {"test": {
                "api": "openai-completions",
                "baseUrl": "http://127.0.0.1:9/v1",
                "models": [
                    {"id": "m", "input": ["text", "image"]},
                    {"id": "m2", "input": ["text", "image"]}
                ]
            }}})
            .to_string(),
        )
        .unwrap();
        let models = Arc::new(
            Models::load(ModelsOptions {
                cache_dir: None,
                config,
                extended_context: false,
                credentials: Arc::new(FileCredentialStore::new(dir.join("auth.json"))),
                http_client: None,
                websocket_client: None,
            })
            .await
            .unwrap(),
        );
        let dirs = crate::HostDirs::under(&dir);
        // A title request would take a scripted reply; tests of titling turn it back on.
        std::fs::create_dir_all(&dirs.config).unwrap();
        std::fs::write(
            dirs.settings_path(),
            json!({"axo": {"generateTitles": false, "pi": {"enabled": false}}}).to_string(),
        )
        .unwrap();
        super::engine::register_providers(&models).unwrap();
        let api = Arc::new(ScriptedApi::new(turns));
        axo_ai::testing::serve_scripted(&models, api.clone());
        let db = Arc::new(DatabaseService::new(dir.join("test.db")).unwrap());
        let notes = NotesService::new(Arc::clone(&events));
        let share = crate::services::share::ShareService::noop(dirs.clone(), Arc::clone(&events));
        let service = AxoService::new(
            db,
            dirs.clone(),
            axome_protocol::server_config::Supervision::ProcessGroup,
            None,
            events,
            notes,
            Arc::new(axome_browser::BrowserService::new()),
            share,
        );
        // The service's own store, so history listing and the engine see the same sessions.
        let axo = Axo::builder(models.clone(), service.store.clone())
            .config(Arc::new(FixtureConfig(settings)))
            .build();
        let axo = Arc::new(axo);
        let extensions = super::extensions::ExtensionService::new(axo.clone(), &dirs, None)
            .await
            .unwrap();
        let policy = super::engine::EnginePolicy::new(&models);
        let bundled_skills = super::bundled::ensure_bundled_skills(&dirs.cache).unwrap();
        service
            .install_engine(Engine {
                axo,
                models,
                bundled_skills,
                extensions,
                policy,
                pi: super::pi::PiBridge::new(axome_protocol::axo_settings::AxoPiSettings {
                    enabled: false,
                    ..Default::default()
                }),
                agy: super::agy::AgyBridge::new(Default::default()),
            })
            .await;
        Self {
            service,
            folder,
            dir,
            api,
            host_events,
        }
    }

    /// The global `axo` settings section on disk.
    fn global(&self) -> Value {
        super::config::read_settings(
            &self.service.dirs.settings_path(),
            axome_protocol::settings::SettingsLayerKind::Global,
        )
        .unwrap()
        .unwrap()
    }

    async fn create(&self) -> String {
        self.service
            .create(
                &self.folder,
                "test/m".into(),
                ChatThinking::Off,
                ChatServiceTier::Standard,
            )
            .await
            .unwrap()
    }

    async fn attach(&self, id: &str, attach_id: &str) -> Events {
        self.attach_with_sink(id, attach_id).await.0
    }

    async fn attach_with_sink(&self, id: &str, attach_id: &str) -> (Events, EventSink<ChatEvent>) {
        let (events, sink) = collector();
        self.service
            .attach(&self.folder, id, false, attach_id.into(), sink.clone())
            .await
            .unwrap();
        (events, sink)
    }

    async fn prompt(&self, id: &str, text: &str, events: &Events, runs: usize) {
        self.service
            .prompt(
                &self.folder,
                id,
                format!("request-{text}"),
                text_parts(text),
            )
            .await
            .unwrap();
        wait_settled(events, runs).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_first_pick_sets_the_default() {
    let fixture = Fixture::new(vec![]).await;
    fixture.create().await;
    fixture.service.adopt_default_model("test/m2");
    let settings = super::config::read_settings(
        &fixture.service.dirs.settings_path(),
        axome_protocol::settings::SettingsLayerKind::Global,
    )
    .unwrap()
    .unwrap();
    assert_eq!(settings["defaultModel"], "test/m");
    assert_eq!(settings["generateTitles"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_model_policy_applies_without_reload_and_refuses_blocked_roles() {
    use crate::errors::ApiError;
    use axome_protocol::axo_settings::AxoSettings;

    let fixture = Fixture::new(vec![]).await;
    let engine = fixture.service.engine().await.unwrap();
    assert!(engine.models.lookup("test", "m2").is_some());
    fixture.host_events.lock().clear();
    std::fs::write(
        fixture.service.dirs.settings_path(),
        json!({"axo": {"pi": {"enabled": false}, "modelPolicy": {"block": ["test/m2"]}}})
            .to_string(),
    )
    .unwrap();
    fixture.service.engine().await.unwrap();
    assert!(engine.models.lookup("test", "m2").is_none());
    assert!(engine.models.lookup("test", "m").is_some());
    assert_eq!(
        engine.models.blocked_by("test", "m2"),
        Some(vec![axome_protocol::axo::POLICY_ORIGIN.to_owned()])
    );
    assert!(fixture
        .host_events
        .lock()
        .iter()
        .any(|event| matches!(event, HostEvent::ModelsChanged)));

    let mut previous = AxoSettings::default();
    previous.model_policy.block = vec!["test/m2".into()];
    let mut settings = previous.clone();
    settings.model_roles.insert("work".into(), "test/m2".into());
    let error = fixture
        .service
        .validate_model_selectors(&previous, &settings, &engine.models, engine.axo.drivers())
        .unwrap_err();
    assert!(
        matches!(&error, ApiError::InvalidArgument(message) if message.contains("blocked by Axome settings")),
        "{error:?}"
    );

    // A hand-edited rule that is not a valid regex keeps the last working policy in effect.
    std::fs::write(
        fixture.service.dirs.settings_path(),
        json!({"axo": {"pi": {"enabled": false}, "modelPolicy": {"rules": {"block": ["["]}}}})
            .to_string(),
    )
    .unwrap();
    fixture.service.engine().await.unwrap();
    assert!(engine.models.lookup("test", "m2").is_none());
    assert!(engine.models.lookup("test", "m").is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn explicit_picks_adopt_the_accepted_selector_not_separate_controls() {
    let fixture = Fixture::new(vec![]).await;
    let id = fixture
        .service
        .create(
            &fixture.folder,
            "test/m".into(),
            ChatThinking::High,
            ChatServiceTier::Standard,
        )
        .await
        .unwrap();
    assert_eq!(fixture.global()["defaultModel"], "test/m");
    std::fs::write(
        fixture.service.dirs.settings_path(),
        json!({"axo": {"generateTitles": false, "pi": {"enabled": false}}}).to_string(),
    )
    .unwrap();
    fixture
        .service
        .run_command(
            &fixture.folder,
            &id,
            "model".into(),
            json!({"model": "test/m2:high"}),
        )
        .await
        .unwrap();
    assert_eq!(fixture.global()["defaultModel"], "test/m2:high");
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_off_reports_off_and_attributes_nothing() {
    use axome_protocol::axo::AxoPiState;

    let fixture = Fixture::new(vec![]).await;
    let payload = fixture.service.providers(None).await.unwrap();
    assert_eq!(payload.pi.state, AxoPiState::Off);
    assert!(!payload.pi.enabled);
    assert!(payload
        .providers
        .iter()
        .all(|provider| provider.via.is_none()));
    let models = fixture.service.models().await.unwrap();
    assert!(!models.is_empty());
    assert!(models.iter().all(|model| model.via.is_none()));
}

#[tokio::test(flavor = "multi_thread")]
async fn oauth_providers_require_login_without_catalog_or_api_key() {
    use axome_protocol::axo::AxoAuthState;

    let fixture = Fixture::new(vec![]).await;
    let id = "anthropic-auth";
    let assert_logged_out = |payload: axome_protocol::axo::AxoProvidersPayload| {
        let provider = payload
            .providers
            .iter()
            .find(|provider| provider.id == id)
            .expect("subscription login must remain visible without catalog rows");
        assert_eq!(provider.models, 0);
        assert!(provider.methods.key.is_none());
        assert!(provider.methods.login);
        assert!(!provider.methods.external);
        assert!(provider.supports_usage);
        assert_eq!(provider.state, AxoAuthState::SignedOut);
        assert!(provider.source.is_none());
        assert!(provider.problem.is_none());
        assert!(provider.actions.login);
        assert!(!provider.actions.set_key);
        assert!(!provider.actions.logout);
    };
    assert_logged_out(fixture.service.providers(None).await.unwrap());
    let error = fixture
        .service
        .provider_set_key(id, "synthetic-api-key".into(), None)
        .await
        .expect_err("the service must reject API keys for subscription login");
    assert!(
        matches!(&error, crate::errors::ApiError::InvalidArgument(message) if message.contains("does not accept an API key")),
        "{error}"
    );
    assert_logged_out(fixture.service.providers(None).await.unwrap());
    assert!(fixture
        .service
        .refresh_usage(None)
        .await
        .unwrap()
        .is_empty());
    assert!(fixture
        .service
        .refresh_usage(Some(&[]))
        .await
        .unwrap()
        .is_empty());
    assert!(fixture.service.usage().await.unwrap().is_empty());
}

/// Stored subscription logins stay reachable: the registration owner names their store slot.
#[tokio::test(flavor = "multi_thread")]
async fn subscription_credential_slots_are_unchanged() {
    let fixture = Fixture::new(vec![]).await;
    let engine = fixture.service.engine().await.unwrap();
    for id in ["anthropic-auth", "openai-codex"] {
        assert_eq!(
            engine.models.credential_slot(id).unwrap(),
            format!("registered/axo-extras/{id}")
        );
    }
}

fn collector() -> (Events, EventSink<ChatEvent>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let collected = Arc::clone(&events);
    let sink: EventSink<ChatEvent> = Arc::new(move |event| {
        collected.lock().push(event);
        Ok(())
    });
    (events, sink)
}

/// The assistant entry that made tool call `call`: what a change of that call is anchored to.
fn tool_call_entry(events: &Events, call: &str) -> String {
    events
        .lock()
        .iter()
        .find_map(|event| match event {
            ChatEvent::Entry {
                entry:
                    ChatEntry {
                        id,
                        body: ChatEntryBody::Assistant { blocks, .. },
                        ..
                    },
            } => blocks
                .iter()
                .any(|block| matches!(block, ChatBlock::ToolCall { id, .. } if id == call))
                .then(|| id.clone()),
            _ => None,
        })
        .unwrap()
}

async fn wait_settled(events: &Events, runs: usize) {
    wait_until(|| settled(&events.lock(), runs)).await;
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.service.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn isolated_reopen_test(name: &str) -> bool {
    let test = format!("services::axo::tests::{name}");
    const MARKER: &str = "AXOME_ISOLATED_TEST";
    const MATCHED: &str = "AXOME_ISOLATED_MATCHED";
    if std::env::var(MARKER).as_deref() == Ok(test.as_str()) {
        std::fs::write(
            std::env::var_os(MATCHED).expect("isolated marker missing"),
            "",
        )
        .expect("write isolated marker");
        return false;
    }
    // libtest exits 0 when `--exact` matches nothing, so the child writes a marker file
    // and a missing one fails here: a renamed test cannot pass vacuously.
    let scratch = tempfile::tempdir().expect("isolated marker dir");
    let matched = scratch.path().join("matched");
    // The pinned axo writer releases flock by closing its file. Unrelated PTY tests
    // can fork with that descriptor, keeping the lock alive until their child execs.
    // Isolate reopen assertions from inherited descriptors, not from retirement tasks.
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test, "--nocapture"])
        .env(MARKER, &test)
        .env(MATCHED, &matched)
        .status()
        .expect("launch isolated axo reopen test");
    assert!(
        status.success(),
        "isolated axo reopen test failed: {status}"
    );
    assert!(
        matched.exists(),
        "isolated axo reopen test {test} matched no test"
    );
    true
}

async fn wait_until(mut predicate: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !predicate() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("timed out waiting for axo events");
}

fn settled(events: &[ChatEvent], runs: usize) -> bool {
    let done = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                ChatEvent::Entry {
                    entry: ChatEntry {
                        body: ChatEntryBody::RunEnd {
                            outcome: ChatRunOutcome::Done,
                            ..
                        },
                        ..
                    }
                }
            )
        })
        .count();
    done == runs
        && events.iter().rev().find_map(|event| match event {
            ChatEvent::Live { live } => Some(idle(live)),
            ChatEvent::Snapshot { state } => Some(idle(&state.live)),
            _ => None,
        }) == Some(true)
}

/// Live idle comes from axo's `Activity`, published after queued input and wakes drain.
fn idle(live: &ChatLive) -> bool {
    !live.running && live.maintenance.is_none() && live.questions.is_empty()
}

fn entries(events: &[ChatEvent]) -> Vec<ChatEntry> {
    let mut entries = Vec::new();
    for event in events {
        match event {
            ChatEvent::Snapshot { state } => entries.clone_from(&state.entries),
            ChatEvent::Entry { entry } => entries.push(entry.clone()),
            _ => {}
        }
    }
    entries
}

fn last_user(entries: &[ChatEntry]) -> &ChatEntry {
    entries
        .iter()
        .rev()
        .find(|entry| matches!(entry.body, ChatEntryBody::User { .. }))
        .expect("user entry")
}

#[tokio::test(flavor = "multi_thread")]
async fn tree_reads_the_held_journal_only_for_its_folder() {
    use axome_protocol::chat::{ChatTreeAssistantBlock, ChatTreeRecordKind};

    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("hello"))]).await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "hi", &events, 1).await;
    let journal = fixture
        .service
        .tree(&fixture.folder, &id)
        .unwrap()
        .expect("held journal");
    let user = journal
        .records
        .iter()
        .position(|r| matches!(&r.kind, ChatTreeRecordKind::User { text } if text == "hi"))
        .expect("user record");
    assert!(journal.records[user + 1..].iter().any(|r| matches!(
        &r.kind,
        ChatTreeRecordKind::Assistant { blocks }
            if blocks == &[ChatTreeAssistantBlock::Text("hello".into())]
    )));
    assert!(fixture.service.tree(&fixture.dir, &id).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_subscribers_see_same_stream() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("hello"))]).await;
    let id = fixture.create().await;
    let a = fixture.attach(&id, "a").await;
    let b = fixture.attach(&id, "b").await;
    fixture.prompt(&id, "hi", &a, 1).await;
    wait_until(|| settled(&b.lock(), 1)).await;
    let a = a.lock();
    let b = b.lock();
    assert!(matches!(a.first(), Some(ChatEvent::Snapshot { .. })));
    assert!(matches!(b.first(), Some(ChatEvent::Snapshot { .. })));
    let user = a
        .iter()
        .position(|event| {
            matches!(event,
                ChatEvent::Entry { entry: ChatEntry { body: ChatEntryBody::User { parts, .. }, .. } }
                if parts == &text_parts("hi")
            )
        })
        .expect("user entry");
    let assistant = a
        .iter()
        .position(|event| {
            matches!(
                event,
                ChatEvent::Entry {
                    entry: ChatEntry {
                        body: ChatEntryBody::Assistant { .. },
                        ..
                    }
                }
            )
        })
        .expect("assistant entry");
    let end = a
        .iter()
        .position(|event| {
            matches!(
                event,
                ChatEvent::Entry {
                    entry: ChatEntry {
                        body: ChatEntryBody::RunEnd {
                            outcome: ChatRunOutcome::Done,
                            ..
                        },
                        ..
                    }
                }
            )
        })
        .expect("successful run end");
    assert!(user < assistant && assistant < end);
    assert_eq!(*a, *b);
}

#[tokio::test(flavor = "multi_thread")]
async fn memory_capture_is_cursor_bound_and_never_recursive() {
    if isolated_reopen_test("memory_capture_is_cursor_bound_and_never_recursive") {
        return;
    }
    let fixture = Fixture::with_settings(
        vec![
            ScriptedTurn::Reply(reply_text("Agreed, the lazy icon loader stays.")),
            ScriptedTurn::Reply(reply_text("That is the project decision.")),
            ScriptedTurn::Reply(reply_text("Writer-directory session.")),
        ],
        json!({"modelRoles": {"memory": "test/m2"}}),
    )
    .await;
    fixture.api.lane(
        "m2",
        vec![ScriptedTurn::Reply(reply_text(
            "proj/Icons :: [decision] The lazy icon loader stays.",
        ))],
    );
    let dirs = crate::HostDirs::under(&fixture.dir);
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(
        dirs.config.join("settings.jsonc"),
        r#"{"axo":{"generateTitles":false},"memory":{"enabled":true,"semantic":false}}"#,
    )
    .unwrap();
    let id = fixture.create().await;
    let events = fixture.attach(&id, "memory").await;
    fixture
        .prompt(&id, "Keep the lazy icon loader.", &events, 1)
        .await;
    fixture
        .prompt(
            &id,
            "Yes, remember that decision for this project.",
            &events,
            2,
        )
        .await;
    let (axo, path) = {
        let sessions = fixture.service.sessions.lock();
        let live = &sessions[&id];
        (live.engine.axo.clone(), live.session.path().to_owned())
    };
    fixture.service.close(&id).await.unwrap();
    wait_until(|| !fixture.service.memory.capture_pending()).await;
    let note = dirs.data.join("memory/banks/main/proj/Icons.md");
    assert!(std::fs::read_to_string(&note)
        .unwrap()
        .contains("- [decision] The lazy icon loader stays."));
    let runs = fixture
        .service
        .memory
        .captures(MemoryCaptureQuery {
            session_id: Some(id.clone()),
            bank: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.trigger, MemoryCaptureTrigger::Close);
    assert!(run.error.is_none(), "{run:?}");
    assert!(run.ended_at.is_some());
    assert_eq!(run.facts.len(), 1);
    let fact = &run.facts[0];
    assert_eq!(fact.outcome, MemoryFactOutcome::New);
    assert_eq!(fact.note, "proj/Icons");
    // Forget must remove exactly the captured line, once.
    let reverted = fixture.service.memory.revert_fact(fact.id).await.unwrap();
    assert!(reverted.facts[0].reverted);
    assert!(!std::fs::read_to_string(&note)
        .unwrap()
        .contains("The lazy icon loader stays."));
    assert!(fixture.service.memory.revert_fact(fact.id).await.is_err());
    let (_, entries) = axo.open_session_read(&path).await.unwrap();
    let last_seq = entries.last().unwrap().seq;
    assert_eq!(
        fixture.service.memory.store.cursor(&id).unwrap(),
        Some(last_seq)
    );
    assert_eq!(fixture.api.requests().len(), 3);
    let writer_dir = dirs.data.join("memory/writer");
    let writer_count = axo.list_sessions(&writer_dir).await.unwrap().len();
    assert_eq!(writer_count, 0);
    fixture.attach(&id, "reopened").await;
    let entry_id = entries
        .iter()
        .rev()
        .find_map(|seq| seq.entry.id())
        .unwrap()
        .to_owned();
    let fork = fixture
        .service
        .fork(&fixture.folder, &id, entry_id)
        .await
        .unwrap();
    fixture.service.close(&fork.session_id).await.unwrap();
    wait_until(|| !fixture.service.memory.capture_pending()).await;
    assert_eq!(fixture.api.requests().len(), 3);
    // A chat only viewed, never conversed in, must not capture even without a cursor.
    rusqlite::Connection::open(dirs.data.join("memory/captures.db"))
        .unwrap()
        .execute("DELETE FROM cursor WHERE session_id = ?1", [&id])
        .unwrap();
    fixture.service.close(&id).await.unwrap();
    wait_until(|| !fixture.service.memory.capture_pending()).await;
    assert_eq!(fixture.api.requests().len(), 3);
    assert_eq!(
        axo.list_sessions(&writer_dir).await.unwrap().len(),
        writer_count
    );

    let writer_id = fixture
        .service
        .create(
            &writer_dir,
            "test/m".into(),
            ChatThinking::Off,
            ChatServiceTier::Standard,
        )
        .await
        .unwrap();
    let (writer_events, sink) = collector();
    fixture
        .service
        .attach(&writer_dir, &writer_id, false, "writer".into(), sink)
        .await
        .unwrap();
    fixture
        .service
        .prompt(
            &writer_dir,
            &writer_id,
            "writer-cwd".into(),
            text_parts("This session must not capture itself."),
        )
        .await
        .unwrap();
    wait_settled(&writer_events, 1).await;
    fixture.service.close(&writer_id).await.unwrap();
    wait_until(|| !fixture.service.memory.capture_pending()).await;
    assert_eq!(
        fixture.service.memory.store.cursor(&writer_id).unwrap(),
        None
    );
    assert_eq!(fixture.api.requests().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_round_trip() {
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_text("An earlier reply.")),
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "ask-1",
            "ask",
            json!({
                "blocks": [{
                    "type": "choice",
                    "id": "choice", "question": "Which file?",
                    "options": [
                        {"value": "first", "label": "first"},
                        {"value": "second", "label": "second"}
                    ]
                }, {
                    "type": "markdown", "text": "Optional details"
                }, {
                    "type": "text", "id": "details", "question": "Why?", "optional": true
                }]
            }),
        )])),
        ScriptedTurn::Reply(reply_text("Opening the first file.")),
    ])
    .await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "hello", &events, 1).await;
    fixture
        .service
        .prompt(
            &fixture.folder,
            &id,
            "ask".into(),
            text_parts("Choose a file"),
        )
        .await
        .unwrap();
    wait_until(|| {
        events.lock().iter().any(|event| {
            matches!(event,
                ChatEvent::Live { live } if live.questions.len() == 1
            )
        })
    })
    .await;
    let pending = events
        .lock()
        .iter()
        .rev()
        .find_map(|event| match event {
            ChatEvent::Live { live } if live.questions.len() == 1 => {
                Some(live.questions[0].clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(pending.blocks.len(), 3);
    let summary = fixture.service.active_chats().pop().unwrap().summary;
    assert_eq!(summary.pending_questions, Some(2));
    assert_eq!(summary.waiting_agent_text, None, "tool-only ask");
    let ChatAskBlock::Choice {
        id: question_id,
        options,
        ..
    } = &pending.blocks[0]
    else {
        panic!("expected the pending choice block");
    };
    assert_eq!(question_id, "choice");
    assert_eq!(options[0].value, "first");
    fixture
        .service
        .answer(
            &fixture.folder,
            &id,
            pending.call_id.clone(),
            vec![ChatAnswer {
                id: "choice".into(),
                value: Some(ChatAnswerValue::Text("first".into())),
                other: None,
                note: None,
            }],
        )
        .await
        .unwrap();
    wait_settled(&events, 2).await;
    let summary = fixture.service.active_chats().pop().unwrap().summary;
    assert_eq!(summary.pending_questions, None);
    assert_eq!(summary.waiting_agent_text, None);
    let events = events.lock();
    let live = events
        .iter()
        .rev()
        .find_map(|event| match event {
            ChatEvent::Live { live } => Some(live),
            _ => None,
        })
        .unwrap();
    assert!(live.questions.is_empty());
    assert!(entries(&events).iter().any(|entry| matches!(&entry.body,
        ChatEntryBody::ToolResult { call_id, is_error: false, .. } if call_id == "ask-1"
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_preview_survives_run_end_until_review_is_accepted() {
    let mut reply = reply_tool_calls(&[(
        "review-1",
        "yield",
        json!({"title": "Draft", "file": "local://draft.md", "saveAs": "draft.md"}),
    )]);
    reply.content.insert(
        0,
        axo_ai::AssistantBlock::Text {
            text: "  Ready\nfor review.  ".into(),
            text_signature: None,
        },
    );
    let fixture = Fixture::with_settings(
        vec![ScriptedTurn::Reply(reply)],
        json!({"modelRoles": {"reason": "test/m"}}),
    )
    .await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture
        .service
        .set_mode(&fixture.folder, &id, Some("plan".into()), vec![])
        .await
        .unwrap();
    fixture.prompt(&id, "plan", &events, 1).await;
    let summary = || fixture.service.active_chats().pop().unwrap().summary;
    assert_eq!(summary().pending_reviews, 1);
    assert_eq!(
        summary().waiting_agent_text.as_deref(),
        Some("Ready for review.")
    );
    fixture
        .service
        .accept_result(&fixture.folder, &id, "review-1".into())
        .await
        .unwrap();
    wait_until(|| summary().pending_reviews == 0).await;
    assert_eq!(summary().waiting_agent_text, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_creates_sibling_and_switches_back() {
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_text("first reply")),
        ScriptedTurn::Reply(reply_text("second reply")),
        ScriptedTurn::Reply(reply_text("edited reply")),
    ])
    .await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "one", &events, 1).await;
    fixture.prompt(&id, "two", &events, 2).await;
    let two = last_user(&entries(&events.lock())).clone();
    let ChatEntryBody::User { parts, anchor, .. } = &two.body else {
        unreachable!()
    };
    assert_eq!(parts, &text_parts("two"));
    fixture
        .service
        .navigate(&fixture.folder, &id, anchor.clone())
        .await
        .unwrap();
    fixture.prompt(&id, "three", &events, 3).await;

    // A fresh subscriber must see the edited branch and all its sibling metadata.
    let edited = fixture.attach(&id, "edited").await;
    {
        let snapshot = edited.lock();
        let Some(ChatEvent::Snapshot { state }) = snapshot.first() else {
            panic!("attach must begin with a snapshot");
        };
        let ChatEntryBody::User {
            parts,
            anchor: edited_anchor,
            siblings,
            ..
        } = &last_user(&state.entries).body
        else {
            unreachable!()
        };
        assert_eq!(parts, &text_parts("three"));
        assert_eq!(edited_anchor, anchor);
        assert_eq!(siblings.len(), 2);
        assert!(siblings.contains(&two.id));
    }

    fixture
        .service
        .select_branch(&fixture.folder, &id, two.id)
        .await
        .unwrap();
    wait_until(|| {
        events.lock().iter().rev().find_map(|event| match event {
            ChatEvent::Snapshot { state } => Some(matches!(&last_user(&state.entries).body,
                ChatEntryBody::User { parts, .. } if parts == &text_parts("two")
            )),
            _ => None,
        }) == Some(true)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_session_unloads_and_reopens() {
    if isolated_reopen_test("idle_session_unloads_and_reopens") {
        return;
    }
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("hello"))]).await;
    let id = fixture.create().await;
    let (events, sink) = fixture.attach_with_sink(&id, "a").await;
    fixture.prompt(&id, "hi", &events, 1).await;
    let before = entries(&events.lock());
    fixture.service.detach_sink(&id, "a", &sink);
    wait_until(|| fixture.service.loaded() == 0).await;
    assert_eq!(fixture.service.loaded(), 0);
    let reopened = fixture.attach(&id, "reopened").await;
    let reopened = reopened.lock();
    let Some(ChatEvent::Snapshot { state }) = reopened.first() else {
        panic!("reopen must begin with a snapshot");
    };
    assert_eq!(state.session_id, id);
    assert_eq!(state.entries, before);
    assert!(!state.live.running);
    assert_eq!(fixture.service.loaded(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn list_history_reads_title_and_model() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("hello"))]).await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "hi", &events, 1).await;
    fixture
        .service
        .run_command(
            &fixture.folder,
            &id,
            "model".into(),
            json!({"model": "test/m2"}),
        )
        .await
        .unwrap();
    let service = Arc::clone(&fixture.service);
    let folder = fixture.folder.clone();
    let (rows, skipped) = tokio::task::spawn_blocking(move || service.list_history(&folder))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.id, id);
    assert_eq!(row.title.as_deref(), Some("hi"));
    assert_eq!(
        row.last_message,
        Some(axome_protocol::session::LastMessage {
            role: axome_protocol::session::MessageRole::Agent,
            text: "hello".into(),
        })
    );
    assert_eq!(row.message_count, Some(2));
    assert_eq!(row.model.as_deref(), Some("test/m"));
    assert!(row.updated_at.is_some());
}

#[test]
fn list_history_rejects_a_stopped_runtime() {
    let dir = std::env::temp_dir().join(format!("axome-axo-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Arc::new(DatabaseService::new(dir.join("test.db")).unwrap());
    let host_events = Arc::new(Mutex::new(Vec::new()));
    let collected = Arc::clone(&host_events);
    let events: EventSink<HostEvent> = Arc::new(move |event| {
        collected.lock().push(event);
        Ok(())
    });
    let fixture = Fixture {
        service: AxoService::new(
            db,
            crate::HostDirs::under(&dir),
            axome_protocol::server_config::Supervision::ProcessGroup,
            None,
            Arc::clone(&events),
            NotesService::new(Arc::clone(&events)),
            Arc::new(axome_browser::BrowserService::new()),
            crate::services::share::ShareService::noop(crate::HostDirs::under(&dir), events),
        ),
        folder: dir.clone(),
        dir,
        api: Arc::new(ScriptedApi::default()),
        host_events,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    {
        let _entered = runtime.enter();
        fixture.service.bind_runtime();
    }
    drop(runtime);
    let error = fixture.service.list_history(&fixture.folder).unwrap_err();
    assert!(error.contains("cancelled"), "{error}");
}

const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";

fn pixel() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(PIXEL)
        .unwrap()
}

fn text_parts(text: &str) -> Vec<ChatPart> {
    vec![ChatPart::Text { text: text.into() }]
}

fn write_skill(folder: &Path, name: &str, hint: &str, body: &str) {
    let dir = folder.join(".agents/skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Greeting fixture\nargument-hint: '{hint}'\n---\n{body}\n"),
    ).unwrap();
}

fn mixed_parts(folder: &Path) -> Vec<ChatPart> {
    vec![
        ChatPart::Text {
            text: "Look at ".into(),
        },
        ChatPart::File {
            path: "src/lib.rs".into(),
        },
        ChatPart::Text {
            text: " and ".into(),
        },
        ChatPart::File {
            path: "docs/".into(),
        },
        ChatPart::Text {
            text: " please. ".into(),
        },
        ChatPart::Content {
            name: "notes.txt".into(),
            bytes: base64::engine::general_purpose::STANDARD
                .encode(std::fs::read(folder.join("notes.txt")).unwrap()),
        },
        ChatPart::Text { text: " ".into() },
        ChatPart::Content {
            name: "pixel.png".into(),
            bytes: PIXEL.into(),
        },
    ]
}

fn session_path(fixture: &Fixture, id: &str) -> PathBuf {
    fixture
        .service
        .sessions
        .lock()
        .get(id)
        .unwrap()
        .session
        .path()
        .to_owned()
}

async fn submit_parts(fixture: &Fixture, id: &str, events: &Events) {
    fixture
        .service
        .prompt(
            &fixture.folder,
            id,
            "parts".into(),
            mixed_parts(&fixture.folder),
        )
        .await
        .unwrap();
    wait_settled(events, 1).await;
}

fn jsonl(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn normalized_jsonl(path: &Path, root: &Path) -> Vec<Value> {
    let mut rows = jsonl(path);
    let mut identities = HashMap::new();
    for (position, row) in rows.iter().enumerate() {
        for key in ["id", "submissionId", "runId", "sessionId"] {
            if let Some(value) = row.get(key).and_then(Value::as_str) {
                identities
                    .entry(value.to_owned())
                    .or_insert_with(|| format!("{key}-{position}"));
            }
        }
    }
    fn normalize(value: &mut Value, root: &str, identities: &HashMap<String, String>) {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if key == "timestamp" {
                        *value = json!("<timestamp>");
                    } else {
                        normalize(value, root, identities);
                    }
                }
            }
            Value::Array(values) => {
                for value in values {
                    normalize(value, root, identities);
                }
            }
            Value::String(text) => {
                if let Some(identity) = identities.get(text) {
                    *text = identity.clone();
                } else {
                    *text = text.replace(root, "<fixture>");
                }
            }
            _ => {}
        }
    }
    for row in &mut rows {
        normalize(row, root.to_str().unwrap(), &identities);
    }
    rows
}

fn sha256(path: &Path) -> String {
    crate::encode_hex(&Sha256::digest(std::fs::read(path).unwrap()))
}

fn replies() -> Vec<ScriptedTurn> {
    vec![
        ScriptedTurn::Reply(reply_text("Files received.")),
        ScriptedTurn::Reply(reply_text("Hello Alice!")),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn structured_prompts_and_commands_match_direct_axo_jsonl() {
    let direct = Fixture::new(replies()).await;
    let wrapped = Fixture::new(replies()).await;
    let mut tools = direct.service.web.host_tools(&direct.folder);
    tools.extend(direct.service.browser.host_tools(
        direct.folder.to_string_lossy().into_owned(),
        super::config::browser_config(&direct.service.dirs, &direct.folder),
    ));
    tools.extend(direct.service.memory.host_tools(&direct.folder));
    tools.extend(direct.service.notes.host_tools(&direct.folder));
    tools.push(axo_steps::host_tool());
    let engine = direct.service.engine().await.unwrap();
    let session = engine
        .axo
        .create_session(SessionOptions {
            cwd: direct.folder.clone(),
            model: Some("test/m".into()),
            thinking: Some(axo_ai::ThinkingLevel::Off),
            ask_enabled: true,
            host: axo::Registrations {
                definitions: super::bundled::definitions(
                    super::bundled::modes().to_vec(),
                    engine.bundled_skills.clone(),
                ),
                sections: super::bundled::sections(),
                tools,
                schemes: direct.service.host_schemes(&direct.folder),
                ..Default::default()
            },
            ..Default::default()
        })
        .await
        .unwrap();
    session
        .prompt_with(PromptRequest {
            input: axo::PromptInput {
                parts: vec![
                    axo::PromptPart::Text {
                        text: "Look at ".into(),
                    },
                    axo::PromptPart::File {
                        path: "src/lib.rs".into(),
                    },
                    axo::PromptPart::Text {
                        text: " and ".into(),
                    },
                    axo::PromptPart::File {
                        path: "docs/".into(),
                    },
                    axo::PromptPart::Text {
                        text: " please. ".into(),
                    },
                    axo::PromptPart::Content {
                        name: "notes.txt".into(),
                        bytes: std::fs::read(direct.folder.join("notes.txt")).unwrap(),
                    },
                    axo::PromptPart::Text { text: " ".into() },
                    axo::PromptPart::Content {
                        name: "pixel.png".into(),
                        bytes: pixel(),
                    },
                ],
            },
            request_id: Some("parts".into()),
        })
        .await
        .unwrap();
    let id = wrapped.create().await;
    let events = wrapped.attach(&id, "parity").await;
    submit_parts(&wrapped, &id, &events).await;
    for (name, args) in [
        ("thinking", json!({"level": "high"})),
        ("model", json!({"model": "test/m2"})),
    ] {
        session
            .run_command(Command::decode(name, args.clone()).unwrap())
            .await
            .unwrap();
        wrapped
            .service
            .run_command(&wrapped.folder, &id, name.into(), args)
            .await
            .unwrap();
    }
    session
        .prompt_with(PromptRequest {
            input: axo::PromptInput {
                parts: vec![axo::PromptPart::Text {
                    text: "/greet Alice cheerful".into(),
                }],
            },
            request_id: Some("request-/greet Alice cheerful".into()),
        })
        .await
        .unwrap();
    wrapped
        .prompt(&id, "/greet Alice cheerful", &events, 2)
        .await;
    let wrapped_path = session_path(&wrapped, &id);
    assert_eq!(
        normalized_jsonl(session.path(), &direct.dir),
        normalized_jsonl(&wrapped_path, &wrapped.dir),
    );
    for name in ["notes.txt", "pixel.png"] {
        assert_eq!(
            sha256(&session.path().with_extension("").join("local").join(name)),
            sha256(&wrapped_path.with_extension("").join("local").join(name)),
        );
    }
    session.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_receives_exact_file_references_and_image_blocks() {
    let fixture = Fixture::new(replies()).await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "provider").await;
    submit_parts(&fixture, &id, &events).await;
    let requests = fixture.api.requests();
    assert_eq!(requests.len(), 1);
    let user = requests[0]
        .transcript
        .messages()
        .iter()
        .find_map(|message| match message {
            axo_ai::Message::User(user) => Some(&user.content),
            _ => None,
        })
        .expect("provider user message");
    assert_eq!(
        serde_json::to_value(user).unwrap(),
        json!([
            {"type": "text", "text": "Look at @src/lib.rs and @docs/ please. @local://notes.txt @local://pixel.png"},
            {"type": "text", "text": "local://pixel.png"},
            {"type": "image", "data": PIXEL, "mimeType": "image/png"},
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_parts_survive_retirement_reopen_and_editable_fork() {
    if isolated_reopen_test("saved_parts_survive_retirement_reopen_and_editable_fork") {
        return;
    }
    let fixture = Fixture::new(replies()).await;
    let id = fixture.create().await;
    let (events, sink) = fixture.attach_with_sink(&id, "saved").await;
    submit_parts(&fixture, &id, &events).await;
    let user = last_user(&entries(&events.lock())).clone();
    let ChatEntryBody::User { parts, .. } = &user.body else {
        unreachable!()
    };
    let mut expected = mixed_parts(&fixture.folder);
    expected[5] = ChatPart::Saved {
        url: "local://notes.txt".into(),
        image: false,
    };
    expected[7] = ChatPart::Saved {
        url: "local://pixel.png".into(),
        image: true,
    };
    assert_eq!(parts, &expected);
    fixture.service.detach_sink(&id, "saved", &sink);
    wait_until(|| fixture.service.loaded() == 0).await;
    let reopened = fixture.attach(&id, "reopened-parts").await;
    assert_eq!(last_user(&entries(&reopened.lock())), &user);
    let fork = fixture
        .service
        .fork(&fixture.folder, &id, user.id)
        .await
        .unwrap();
    assert_eq!(fork.editable.as_ref(), Some(&expected));
    for part in expected {
        if let ChatPart::Saved { url, .. } = part {
            let original = fixture
                .service
                .resolve_link(&fixture.folder, &id, url.clone())
                .await
                .unwrap();
            let copied = fixture
                .service
                .resolve_link(&fixture.folder, &fork.session_id, url)
                .await
                .unwrap();
            let (
                ChatLinkTarget::File { path: original, .. },
                ChatLinkTarget::File { path: copied, .. },
            ) = (original, copied)
            else {
                panic!("saved parts must resolve to files")
            };
            assert_ne!(original, copied);
            assert_eq!(sha256(Path::new(&original)), sha256(Path::new(&copied)));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn links_resolve_loaded_and_unloaded_without_recovery_or_writes() {
    let fixture = Fixture::new(replies()).await;
    let id = fixture.create().await;
    let (events, sink) = fixture.attach_with_sink(&id, "links").await;
    submit_parts(&fixture, &id, &events).await;
    let path = session_path(&fixture, &id);
    let artifacts = path.with_extension("").join("out");
    std::fs::create_dir_all(&artifacts).unwrap();
    let artifact = artifacts.join("0.bash.fixture.log");
    std::fs::write(&artifact, "Full fixture output\n").unwrap();
    let urls = ["out://0", "local://notes.txt", "skill://greet"];
    let before = std::fs::read(&path).unwrap();
    let files = [
        artifact,
        path.with_extension("").join("local/notes.txt"),
        fixture.folder.join(".agents/skills/greet/SKILL.md"),
    ];
    let file_hashes = files.iter().map(|path| sha256(path)).collect::<Vec<_>>();
    let requests_before = fixture.api.requests().len();
    let mut targets = Vec::new();
    for url in urls {
        let target = fixture
            .service
            .resolve_link(&fixture.folder, &id, url.into())
            .await
            .unwrap();
        let ChatLinkTarget::File { path, is_dir, .. } = &target else {
            panic!("fixture URL must resolve to a file: {url}");
        };
        assert!(Path::new(path).is_file());
        assert!(!is_dir);
        targets.push(target);
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(fixture.api.requests().len(), requests_before);
    for (file, hash) in files.iter().zip(&file_hashes) {
        assert_eq!(&sha256(file), hash);
    }
    fixture.service.detach_sink(&id, "links", &sink);
    wait_until(|| fixture.service.loaded() == 0).await;
    fixture.service.wait_retiring(&id).await;
    // A dangling run_start would trigger recovery if URL resolution opened this session.
    let rows = jsonl(&path);
    let mut run = rows
        .iter()
        .find(|row| row["type"] == "run_start")
        .unwrap()
        .clone();
    run["id"] = json!("unresolved-run-entry");
    run["parentId"] = rows.last().unwrap()["id"].clone();
    run["runId"] = json!("unresolved-run");
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    writeln!(file, "{}", run).unwrap();
    drop(file);
    let before = std::fs::read(&path).unwrap();
    let hashes = targets
        .iter()
        .map(|target| match target {
            ChatLinkTarget::File { path, .. } => sha256(Path::new(path)),
            _ => unreachable!(),
        })
        .collect::<Vec<_>>();
    let requests = fixture.api.requests().len();
    for (index, url) in urls.iter().enumerate() {
        let target = fixture
            .service
            .resolve_link(&fixture.folder, &id, (*url).into())
            .await
            .unwrap();
        assert_eq!(target, targets[index]);
        let ChatLinkTarget::File {
            path: target_path, ..
        } = target
        else {
            unreachable!()
        };
        assert_eq!(sha256(Path::new(&target_path)), hashes[index]);
        assert_eq!(fixture.service.loaded(), 0);
        assert_eq!(fixture.api.requests().len(), requests);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn new_and_reopened_sessions_discover_skill_argument_hints() {
    if isolated_reopen_test("new_and_reopened_sessions_discover_skill_argument_hints") {
        return;
    }
    let fixture = Fixture::new(replies()).await;
    let id = fixture.create().await;
    let (events, sink) = fixture.attach_with_sink(&id, "catalog").await;
    fixture.prompt(&id, "persist", &events, 1).await;
    write_skill(&fixture.folder, "zz-new", "<name> [tone]", "Greet $1.");
    let (loaded, loaded_sink) = fixture.attach_with_sink(&id, "loaded-catalog").await;
    let catalog = |events: &Events| {
        let events = events.lock();
        let Some(ChatEvent::Snapshot { state }) = events.first() else {
            panic!("snapshot")
        };
        state.commands.clone()
    };
    assert!(!catalog(&loaded)
        .iter()
        .any(|command| command.name == "zz-new"));
    let fresh = fixture.create().await;
    let fresh_events = fixture.attach(&fresh, "fresh-catalog").await;
    fixture.service.detach_sink(&id, "catalog", &sink);
    fixture
        .service
        .detach_sink(&id, "loaded-catalog", &loaded_sink);
    wait_until(|| !fixture.service.sessions.lock().contains_key(&id)).await;
    let reopened = fixture.attach(&id, "reopened-catalog").await;
    for events in [&fresh_events, &reopened] {
        let commands = catalog(events);
        let skill = commands
            .iter()
            .find(|command| command.name == "zz-new")
            .expect("new skill");
        assert!(
            matches!(&skill.kind, ChatCommandKind::Skill { argument_hint }
            if argument_hint.as_deref() == Some("<name> [tone]"))
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_thinking_preserves_axo_error_without_appending() {
    let fixture = Fixture::new(replies()).await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "invalid").await;
    fixture.prompt(&id, "persist", &events, 1).await;
    let path = session_path(&fixture, &id);
    let before = std::fs::read(&path).unwrap();
    let expected = Command::decode("thinking", json!({"level": "bogus"}))
        .unwrap_err()
        .to_string();
    let error = fixture
        .service
        .run_command(
            &fixture.folder,
            &id,
            "thinking".into(),
            json!({"level": "bogus"}),
        )
        .await
        .unwrap_err();
    let crate::errors::ApiError::InvalidArgument(message) = error else {
        panic!("invalid thinking must be InvalidArgument");
    };
    assert_eq!(message, expected);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn maintenance_command_returns_once_started() {
    let settings = json!({"compaction": {"enabled": true, "keepRecentTokens": 0}});
    let fixture = Fixture::with_settings(
        vec![
            ScriptedTurn::Reply(reply_text(&"history ".repeat(1000))),
            ScriptedTurn::HangUntilCancel,
        ],
        settings,
    )
    .await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "remember history", &events, 1).await;
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        fixture
            .service
            .run_command(&fixture.folder, &id, "compact".into(), json!({})),
    )
    .await;
    assert!(
        matches!(result, Ok(Ok(()))),
        "compact must return once maintenance starts: {result:?}"
    );
    wait_until(|| {
        events.lock().iter().rev().find_map(|event| match event {
            ChatEvent::Live { live } => Some(live.maintenance.is_some()),
            _ => None,
        }) == Some(true)
    })
    .await;
    fixture.service.abort(&fixture.folder, &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn unwritten_sessions_are_reclaimed_after_grace() {
    let fixture = Fixture::new(vec![]).await;
    let orphan = fixture.create().await;
    // Each grace runs from that session's own unload check; asserting both together would
    // also require the second create and attach to finish within the orphan's grace.
    assert!(fixture.service.sessions.lock().contains_key(&orphan));
    let id = fixture.create().await;
    let (_, sink) = fixture.attach_with_sink(&id, "a").await;
    fixture.service.detach_sink(&id, "a", &sink);
    assert!(fixture.service.sessions.lock().contains_key(&id));
    let (_, sink) = fixture.attach_with_sink(&id, "b").await;
    fixture.service.detach_sink(&id, "b", &sink);
    wait_until(|| fixture.service.loaded() == 0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_stream_detach_keeps_replacement_subscriber() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("one"))]).await;
    let id = fixture.create().await;
    let (_, first) = collector();
    let (second_events, second) = collector();
    for sink in [&first, &second] {
        fixture
            .service
            .attach(&fixture.folder, &id, false, "same".into(), sink.clone())
            .await
            .unwrap();
    }
    // The reconnected stream reused the id; the stale stream's teardown must not remove it.
    fixture.service.detach_sink(&id, "same", &first);
    fixture.prompt(&id, "hello", &second_events, 1).await;
    fixture.service.detach_sink(&id, "same", &second);
    wait_until(|| fixture.service.loaded() == 0).await;
}

/// Paths of keys in `axo` (an `axo::Settings` JSON value) that `mirror` lacks; Axome-only keys are allowed.
fn missing_keys(axo: &Value, mirror: &Value, path: &str, out: &mut Vec<String>) {
    let (Value::Object(axo), Value::Object(mirror)) = (axo, mirror) else {
        return;
    };
    for (key, value) in axo {
        let path = format!("{path}.{key}");
        match mirror.get(key) {
            Some(m) => missing_keys(value, m, &path, out),
            None => out.push(path),
        }
    }
}

#[test]
fn settings_mirror_defaults_match_axo() {
    let mirrored = serde_json::to_value(axome_protocol::axo_settings::AxoSettings::default())
        .expect("Axome settings serialize");
    let mut axo_value =
        serde_json::to_value(axo::Settings::default()).expect("axo settings serialize");
    // Effort belongs to the defaultModel selector; without a suffix we use axo's default.
    axo_value
        .as_object_mut()
        .unwrap()
        .remove("defaultThinkingLevel");
    let mut missing = Vec::new();
    missing_keys(&axo_value, &mirrored, "", &mut missing);
    assert!(
        missing.is_empty(),
        "axo settings missing from AxoSettings: {missing:?}"
    );
    let settings = serde_json::from_value::<axo::Settings>(mirrored)
        .expect("Axome settings deserialize as axo settings");
    assert_eq!(settings, axo::Settings::default());
}

#[tokio::test(flavor = "multi_thread")]
async fn active_job_keeps_detached_session_loaded_until_completion() {
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "job",
            "bash",
            json!({"command": "while [ ! -f release-job ]; do sleep 0.05; done; echo done", "async": true}),
        )])),
        ScriptedTurn::Reply(reply_text("started")),
        ScriptedTurn::Reply(reply_text("finished")),
    ]).await;
    let id = fixture.create().await;
    let (events, sink) = fixture.attach_with_sink(&id, "a").await;
    fixture.prompt(&id, "start a job", &events, 1).await;
    {
        let sessions = fixture.service.sessions.lock();
        let jobs = sessions[&id].session.jobs();
        assert_eq!(jobs.len(), 1);
        assert!(matches!(jobs[0].status, axo::JobStatus::Running));
    }
    fixture.service.detach_sink(&id, "a", &sink);
    assert_eq!(
        fixture.service.loaded(),
        1,
        "detach must retain an active job"
    );
    std::fs::write(fixture.folder.join("release-job"), "").unwrap();
    wait_until(|| fixture.service.loaded() == 0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn close_shuts_down_and_notifies_other_attachment_then_reopens() {
    if isolated_reopen_test("close_shuts_down_and_notifies_other_attachment_then_reopens") {
        return;
    }
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "job",
            "bash",
            json!({"command": "sleep 300", "async": true}),
        )])),
        ScriptedTurn::Reply(reply_text("started")),
    ])
    .await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    let other = fixture.attach(&id, "b").await;
    fixture.prompt(&id, "start a job", &events, 1).await;
    let session = fixture.service.sessions.lock()[&id].session.clone();
    assert_eq!(session.jobs().len(), 1);
    fixture.service.close(&id).await.unwrap();
    assert_eq!(fixture.service.loaded(), 0);
    assert!(other
        .lock()
        .iter()
        .any(|event| matches!(event, ChatEvent::Closed { .. })));
    assert!(matches!(
        session.jobs()[0].kind,
        axo::JobKind::Command {
            exit: Some(axo::CommandExit::Interrupted),
            ..
        }
    ));
    drop(session);
    let reopened = fixture.attach(&id, "reopened").await;
    assert!(matches!(
        reopened.lock().first(),
        Some(ChatEvent::Snapshot { state }) if state.session_id == id && !state.live.running
    ));
    assert_eq!(fixture.service.loaded(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn list_history_excludes_spawned_child() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("noted"))]).await;
    fixture
        .api
        .lane("m2", vec![ScriptedTurn::Reply(reply_text("child done"))]);
    let id = fixture.create().await;
    let _events = fixture.attach(&id, "a").await;
    let session = fixture.service.sessions.lock()[&id].session.clone();
    let child = session
        .spawn(axo::SpawnRequest {
            task: "check".into(),
            agent: Some("scout".into()),
            model: Some("test/m2".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let live = child.session.attach(None).await.live;
            if !live.running && live.maintenance.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let all = fixture
        .service
        .axo()
        .await
        .unwrap()
        .list_sessions(&fixture.folder)
        .await
        .unwrap();
    assert!(all
        .iter()
        .any(|info| info.id == child.session.id() && info.spawn.is_some()));
    let service = fixture.service.clone();
    let folder = fixture.folder.clone();
    let (rows, _) = tokio::task::spawn_blocking(move || service.list_history(&folder))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        [id.as_str()]
    );
    session.shutdown().await;
}

#[test]
fn chat_close_succeeds_after_folder_is_deleted() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = std::env::temp_dir().join(format!("axome-close-missing-{}", uuid::Uuid::new_v4()));
    let folder = dir.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let dirs = crate::HostDirs::under(&dir);
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(
        dirs.models_path(),
        json!({"providers": {"test": {
            "api": "openai-completions",
            "baseUrl": "http://127.0.0.1:9/v1",
            "models": [{"id": "m", "input": ["text"]}]
        }}})
        .to_string(),
    )
    .unwrap();
    let host = crate::Host::new(
        crate::HostOptions::new(dirs, "test.db"),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    {
        let _entered = runtime.enter();
        host.axo.bind_runtime();
    }
    let folder_str = folder.to_string_lossy().into_owned();
    let session_id = host
        .chat_create(
            folder_str.clone(),
            "test/m".into(),
            ChatThinking::Off,
            ChatServiceTier::Standard,
        )
        .unwrap();
    assert_eq!(host.axo.loaded(), 1);
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(!folder.exists());
    host.chat_close(folder_str, session_id).unwrap();
    assert_eq!(host.axo.loaded(), 0);
    host.axo.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn active_work_notification_refetches_a_title_only_change() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("hello"))]).await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "view").await;
    assert!(
        fixture.service.active_chats().is_empty(),
        "unwritten draft must not be listed"
    );

    fixture.prompt(&id, "hi", &events, 1).await;
    let before = fixture.service.active_chats();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].session_id, id);
    let initial_summary = before[0].summary.clone();
    let initial_updated_at = before[0].updated_at;

    fixture.host_events.lock().clear();
    fixture
        .service
        .set_title(&fixture.folder, &id, Some("Renamed without sending".into()))
        .await
        .unwrap();

    // A late notification from the prompt can arrive after the clear, so wait for the
    // rename itself to show alongside one.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let notified = fixture
            .host_events
            .lock()
            .iter()
            .any(|event| matches!(event, HostEvent::ActiveWorkChanged));
        let renamed = fixture
            .service
            .active_chats()
            .first()
            .is_some_and(|chat| chat.title == "Renamed without sending");
        if notified && renamed {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for ActiveWorkChanged after title-only rename"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let after = fixture.service.active_chats();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].session_id, id);
    assert_eq!(after[0].title, "Renamed without sending");
    assert_eq!(after[0].summary, initial_summary);
    assert!(initial_updated_at <= after[0].updated_at);
}

#[tokio::test(flavor = "multi_thread")]
async fn first_reply_generates_a_title_and_icon_and_a_rename_keeps_the_icon() {
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_text("hello")),
        ScriptedTurn::Reply(reply_text(
            r#"{"title":"Greeting test","icons":["message","bug-01"]}"#,
        )),
    ])
    .await;
    std::fs::write(fixture.service.dirs.settings_path(), r#"{"axo":{}}"#).unwrap();
    let id = fixture.create().await;
    let events = fixture.attach(&id, "view").await;
    fixture.prompt(&id, "hi", &events, 1).await;

    let chat = |title: &'static str| {
        let fixture = &fixture;
        async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(chat) = fixture.service.active_chats().into_iter().next() {
                    if chat.title == title {
                        return chat;
                    }
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timed out waiting for the title {title:?}"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    assert_eq!(
        chat("Greeting test").await.icon.as_deref(),
        Some("message,bug-01")
    );

    fixture
        .service
        .set_title(&fixture.folder, &id, Some("Mine".into()))
        .await
        .unwrap();
    assert_eq!(chat("Mine").await.icon.as_deref(), Some("message,bug-01"));

    // An icon alone keeps the name; clearing it clears only the icon.
    let service = &fixture.service;
    service
        .set_icon(&fixture.folder, &id, Some("rocket-01".into()))
        .await
        .unwrap();
    wait_until(|| service.active_chats()[0].icon.as_deref() == Some("rocket-01")).await;
    assert_eq!(chat("Mine").await.icon.as_deref(), Some("rocket-01"));
    service.set_icon(&fixture.folder, &id, None).await.unwrap();
    wait_until(|| service.active_chats()[0].icon.is_none()).await;
    assert_eq!(chat("Mine").await.icon, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn engine_reloads_in_place() {
    let dir = std::env::temp_dir().join(format!("axome-reload-{}", uuid::Uuid::new_v4()));
    let dirs = crate::HostDirs::under(&dir);
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::create_dir_all(&dirs.data).unwrap();
    std::fs::write(
        dirs.models_path(),
        json!({"providers": {"test": {
            "api": "openai-completions",
            "baseUrl": "http://127.0.0.1:9/v1",
            "models": [{"id": "m", "input": ["text"]}]
        }}})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dirs.settings_path(),
        json!({"axo": {"extendedContext": true, "pi": {"enabled": false}}}).to_string(),
    )
    .unwrap();
    let db = Arc::new(DatabaseService::new(dirs.data.join("test.db")).unwrap());
    let service = AxoService::new(
        db,
        dirs.clone(),
        axome_protocol::server_config::Supervision::ProcessGroup,
        None,
        Arc::new(|_| Ok(())),
        NotesService::new(Arc::new(|_| Ok(()))),
        Arc::new(axome_browser::BrowserService::new()),
        crate::services::share::ShareService::noop(dirs.clone(), Arc::new(|_| Ok(()))),
    );
    service.bind_runtime();
    let selectors = |engine: &Engine| {
        engine
            .models
            .all()
            .iter()
            .map(|model| format!("{}/{}", model.provider, model.id))
            .collect::<Vec<_>>()
    };

    let first = service.engine().await.unwrap();
    assert!(first.models.find("test/m").is_some());

    std::fs::write(
        dirs.settings_path(),
        json!({"axo": {"extendedContext": false, "pi": {"enabled": false}}}).to_string(),
    )
    .unwrap();
    let second = service.engine().await.unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    let before = selectors(&second);

    // An invalid file keeps the last good registry and reports the error.
    std::fs::write(dirs.models_path(), "{").unwrap();
    let third = service.engine().await.unwrap();
    assert!(Arc::ptr_eq(&first, &third));
    assert!(service
        .providers(None)
        .await
        .unwrap()
        .models_file
        .error
        .is_some());
    assert_eq!(selectors(&third), before);

    service.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn job_output_preserves_stream_order_and_split_utf8() {
    use axo::{OutputChunk, OutputStream};
    let mut pending = None;
    let chunks = live::decode_output(
        vec![
            OutputChunk {
                stream: OutputStream::Stdout,
                bytes: vec![0xa9, b'a', 0xc3],
            },
            OutputChunk {
                stream: OutputStream::Stdout,
                bytes: vec![0xa9],
            },
            OutputChunk {
                stream: OutputStream::Stderr,
                bytes: b"error".to_vec(),
            },
            OutputChunk {
                stream: OutputStream::Stdout,
                bytes: vec![0xe2, 0x82],
            },
        ],
        &mut pending,
        true,
        false,
    );
    assert_eq!(
        chunks,
        vec![
            ChatOutputChunk {
                stream: ChatOutputStream::Stdout,
                text: "aé".into()
            },
            ChatOutputChunk {
                stream: ChatOutputStream::Stderr,
                text: "error".into()
            },
        ]
    );
    let chunks = live::decode_output(
        vec![OutputChunk {
            stream: OutputStream::Stdout,
            bytes: vec![0xac],
        }],
        &mut pending,
        false,
        true,
    );
    assert_eq!(
        chunks,
        vec![ChatOutputChunk {
            stream: ChatOutputStream::Stdout,
            text: "€".into(),
        }]
    );
    assert!(pending.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn background_watch_job_live_and_unloaded_and_kill_job() {
    if isolated_reopen_test("background_watch_job_live_and_unloaded_and_kill_job") {
        return;
    }
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "call_bg",
            "bash",
            json!({"command": "touch cmd-started; while [ ! -f bg-release ]; do sleep 0.05; done; echo after-release; echo error-output >&2"}),
        )])),
        ScriptedTurn::Reply(reply_text("promoted")),
        ScriptedTurn::Reply(reply_text("job finished")),
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "call_kill",
            "bash",
            json!({"command": "sleep 300", "async": true}),
        )])),
        ScriptedTurn::Reply(reply_text("started second")),
        ScriptedTurn::Reply(reply_text("second killed")),
    ])
    .await;
    let id = fixture.create().await;
    let (events, sink) = fixture.attach_with_sink(&id, "a").await;

    fixture
        .service
        .prompt(&fixture.folder, &id, "req-bg".into(), text_parts("run bg"))
        .await
        .unwrap();
    wait_until(|| fixture.folder.join("cmd-started").exists()).await;

    let promoted = fixture
        .service
        .background(&fixture.folder, &id, "call_bg".into())
        .await
        .unwrap();
    assert!(promoted, "foreground command should promote to background");
    wait_settled(&events, 1).await;

    let live_out = fixture
        .service
        .watch_job(&fixture.folder, &id, "a".into(), Some("bg_1".into()))
        .await
        .unwrap()
        .expect("live command job output");
    assert!(!live_out.done);

    std::fs::write(fixture.folder.join("bg-release"), "").unwrap();
    wait_until(|| {
        events.lock().iter().any(|event| {
            matches!(
                event,
                ChatEvent::JobOutput {
                    job_id,
                    output: axome_protocol::chat::ChatJobOutput { done: true, .. },
                    ..
                } if job_id == "bg_1"
            )
        })
    })
    .await;
    let streamed: Vec<ChatOutputChunk> = events
        .lock()
        .iter()
        .filter_map(|event| match event {
            ChatEvent::JobOutput { job_id, output, .. } if job_id == "bg_1" => {
                Some(output.chunks.clone())
            }
            _ => None,
        })
        .flatten()
        .collect();
    for (stream, text) in [
        (ChatOutputStream::Stdout, "after-release"),
        (ChatOutputStream::Stderr, "error-output"),
    ] {
        assert!(
            live_out
                .chunks
                .iter()
                .chain(&streamed)
                .any(|chunk| chunk.stream == stream && chunk.text.contains(text)),
            "missing {stream:?} output {text:?}"
        );
    }
    assert!(!live_out.capture_failed);
    wait_settled(&events, 2).await;

    fixture.service.detach_sink(&id, "a", &sink);
    wait_until(|| fixture.service.loaded() == 0).await;

    let unloaded_out = fixture
        .service
        .watch_job(&fixture.folder, &id, "other".into(), Some("bg_1".into()))
        .await
        .unwrap()
        .expect("unloaded out fallback output");
    assert!(unloaded_out.done);
    assert!(!unloaded_out.capture_failed);
    for (stream, text) in [
        (ChatOutputStream::Stdout, "after-release"),
        (ChatOutputStream::Stderr, "error-output"),
    ] {
        assert!(unloaded_out
            .chunks
            .iter()
            .any(|chunk| chunk.stream == stream && chunk.text.contains(text)));
    }
    assert_eq!(
        fixture.service.loaded(),
        0,
        "unloaded watch_job must not load the session"
    );

    let events_b = fixture.attach(&id, "b").await;
    fixture.prompt(&id, "start killable", &events_b, 1).await;
    let running_job_id = events_b
        .lock()
        .iter()
        .rev()
        .find_map(|event| match event {
            ChatEvent::Live { live } => live.jobs.iter().find_map(|job| {
                matches!(job.kind, ChatJobKind::Command { .. })
                    .then_some(job)
                    .filter(|j| j.status == ChatJobStatus::Running)
                    .map(|j| j.id.clone())
            }),
            ChatEvent::Snapshot { state } => state.live.jobs.iter().find_map(|job| {
                matches!(job.kind, ChatJobKind::Command { .. })
                    .then_some(job)
                    .filter(|j| j.status == ChatJobStatus::Running)
                    .map(|j| j.id.clone())
            }),
            _ => None,
        })
        .expect("running command job");
    let killed = fixture
        .service
        .kill_job(&fixture.folder, &id, running_job_id.clone())
        .await
        .unwrap();
    assert!(killed);
    wait_until(|| {
        events_b.lock().iter().rev().any(|event| {
            matches!(
                event,
                ChatEvent::Live { live }
                    if live.jobs.iter().any(|j| {
                        j.id == running_job_id
                            && matches!(j.status, ChatJobStatus::Failed | ChatJobStatus::Finished | ChatJobStatus::Interrupted)
                    })
            )
        })
    })
    .await;
    wait_settled(&events_b, 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn active_work_follows_chat_activity() {
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "call_1",
            "bash",
            json!({"command": "while [ ! -f sum-release ]; do sleep 0.05; done; echo ok"}),
        )])),
        ScriptedTurn::Reply(reply_text("done")),
    ])
    .await;
    let id = fixture.create().await;
    let (events, sink) = fixture.attach_with_sink(&id, "a").await;
    let has_active_work_event = || {
        fixture
            .host_events
            .lock()
            .iter()
            .any(|event| matches!(event, HostEvent::ActiveWorkChanged))
    };
    assert!(
        fixture.service.active_chats().is_empty(),
        "unwritten idle draft"
    );
    assert!(!has_active_work_event());

    fixture
        .service
        .prompt(&fixture.folder, &id, "req-sum".into(), text_parts("work"))
        .await
        .unwrap();
    wait_until(|| {
        has_active_work_event()
            && fixture
                .service
                .active_chats()
                .iter()
                .any(|chat| chat.session_id == id && chat.summary.running)
    })
    .await;

    fixture.host_events.lock().clear();
    std::fs::write(fixture.folder.join("sum-release"), "").unwrap();
    wait_settled(&events, 1).await;
    wait_until(|| {
        has_active_work_event()
            && fixture.service.active_chats().iter().any(|chat| {
                chat.session_id == id && !chat.summary.running && chat.summary.active_commands == 0
            })
    })
    .await;

    fixture.host_events.lock().clear();
    fixture.service.detach_sink(&id, "a", &sink);
    wait_until(|| has_active_work_event() && fixture.service.active_chats().is_empty()).await;
    assert_eq!(fixture.service.loaded(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn bundled_definitions_load_and_project_agents_override() {
    let fixture = Fixture::new(vec![]).await;
    let agents_dir = fixture.folder.join(".axome/axo/agents");
    std::fs::create_dir_all(&agents_dir).unwrap();
    std::fs::write(
        agents_dir.join("scout.md"),
        "---\nname: scout\ndescription: Custom project scout\nrunAs: subagent\nmodel: \"@work\"\n---\nOverride body.\n",
    )
    .unwrap();

    let engine = fixture.service.engine().await.unwrap();
    let catalog = super::bundled::catalog(
        &engine,
        &fixture.folder,
        super::project_access(&fixture.folder),
    )
    .unwrap();
    let catalog_scout = catalog
        .agents
        .iter()
        .find_map(|def| match def {
            axo::context::agents::AgentDef::Agent(spec) if spec.name == "scout" => Some(spec),
            _ => None,
        })
        .expect("catalog scout");
    assert_eq!(catalog_scout.description, "Custom project scout");
    assert_eq!(catalog_scout.model.as_deref(), Some("@work"));

    let catalog_task = catalog
        .agents
        .iter()
        .find_map(|def| match def {
            axo::context::agents::AgentDef::Agent(spec) if spec.name == "task" => Some(spec),
            _ => None,
        })
        .expect("catalog task");
    assert_eq!(catalog_task.run_as, axo::RunAs::Subagent);
    assert_eq!(catalog_task.model.as_deref(), Some("@work"));

    // Programmatic definitions that fail validation are dropped with a diagnostic.
    let keywords: Vec<_> = catalog.keywords.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(keywords, ["orchestrate"]);
    let modes: Vec<_> = catalog.modes.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        modes,
        [
            "plan",
            "plan:roadmap",
            "plan:step",
            "research",
            "axome:background"
        ]
    );
    for mode in &catalog.modes {
        assert!(mode.disable_model_invocation, "{}", mode.name);
        if mode.name == "axome:background" {
            assert_eq!(
                mode.extra
                    .get("axome")
                    .and_then(|axome| axome.get("hidden")),
                Some(&json!(true))
            );
            assert_eq!(
                mode.extra.get("axome").and_then(|axome| axome.get("plan")),
                None
            );
            continue;
        }
        assert_eq!(mode.model.as_deref(), Some("@reason"), "{}", mode.name);
        assert_eq!(mode.bash, axo::BashAccess::ReadOnly, "{}", mode.name);
        let plan = mode.extra.get("axome").and_then(|axome| axome.get("plan"));
        let save_as = mode.result.as_ref().map(|result| {
            (
                result.review,
                &result.schema["properties"]["saveAs"]["pattern"],
            )
        });
        if mode.name == "research" {
            assert_eq!(plan, None);
            assert_eq!(save_as, None);
            assert_eq!(
                mode.writes.as_deref(),
                Some(&["local://".to_owned(), ".axome/research/".to_owned()][..])
            );
        } else {
            assert_eq!(plan, Some(&json!(true)), "{}", mode.name);
            assert_eq!(mode.writes.as_deref(), Some(&["local://".to_owned()][..]));
            let pattern = match mode.name.as_str() {
                "plan" => r"^[a-z0-9][a-z0-9-]*\.md$",
                "plan:roadmap" => r"^[a-z0-9][a-z0-9-]*/roadmap\.md$",
                _ => r"^[a-z0-9][a-z0-9-]*/[0-9]{2}-[a-z0-9][a-z0-9-]*\.md$",
            };
            assert_eq!(save_as, Some((true, &json!(pattern))), "{}", mode.name);
        }
    }

    let mockup_skill = catalog
        .skills
        .iter()
        .find(|skill| skill.name == "ui-mockup")
        .expect("bundled ui-mockup skill");
    assert_eq!(mockup_skill.origin.as_deref(), Some("axome"));
    assert!(mockup_skill.path.is_file());
    assert!(!mockup_skill.disable_model_invocation);
}

#[test]
fn keyword_matches_count_utf16_units_after_multibyte_text() {
    // "é" is 2 bytes / 1 unit, U+1F33F 4 bytes / 2 units: bytes 7..18 are units 4..15, and
    // the second match, after one more "é", bytes 22..33 are units 18..29.
    let text = "é\u{1F33F} orchestrate é orchestrate";
    let found = |range| axo::KeywordMatch {
        name: "orchestrate".into(),
        range,
    };
    let matches = super::utf16_matches(text, vec![found(7..18), found(22..33)]);
    let expected = |start, end| axome_protocol::chat::ChatKeywordMatch {
        name: "orchestrate".into(),
        start,
        end,
    };
    assert_eq!(matches, [expected(4, 15), expected(18, 29)]);
}

/// A host whose engine is the fixture's service, with a bound inbox index.
fn indexed_host(fixture: &Fixture) -> crate::Host {
    let mut host = crate::Host::new(
        crate::HostOptions::new(fixture.service.dirs.clone(), "inbox.db"),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    host.axo = fixture.service.clone();
    host.session_index = crate::services::session_index::SessionIndexService::new(
        host.db.clone(),
        host.events.clone(),
        host.axo.clone(),
        host.admission.clone(),
    );
    host.axo.bind_index(&host.session_index);
    host
}

/// Creates a chat, runs one turn and waits until the inbox lists it.
async fn indexed_chat(fixture: &Fixture, host: &crate::Host) -> (String, Events) {
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "hello", &events, 1).await;
    wait_until(|| {
        host.chats_list()
            .unwrap()
            .chats
            .iter()
            .any(|chat| chat.session_id == id)
    })
    .await;
    (id, events)
}

fn closed(events: &Events) -> bool {
    events
        .lock()
        .iter()
        .any(|event| matches!(event, ChatEvent::Closed { .. }))
}

#[tokio::test(flavor = "multi_thread")]
async fn done_refuses_an_admitted_prompt_and_then_turns_prompts_away() {
    if isolated_reopen_test("done_refuses_an_admitted_prompt_and_then_turns_prompts_away") {
        return;
    }
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("done"))]).await;
    let host = indexed_host(&fixture);
    let (id, events) = indexed_chat(&fixture, &host).await;
    // A prompt is admitted from load until axo accepts it.
    let admitted = fixture
        .service
        .admitted(&fixture.folder, &id)
        .await
        .unwrap();
    let error = fixture.service.finish(&id).await.unwrap_err();
    assert!(matches!(error, crate::errors::ApiError::InvalidArgument(_)));
    assert!(!host.axo.is_done(&id));
    assert!(!closed(&events));
    drop(admitted);
    // A pin alone (title generation) does not hold Done off, and an eviction refuses admission.
    let pinned = fixture.service.live(&fixture.folder, &id).await.unwrap();
    fixture.service.finish(&id).await.unwrap();
    assert!(pinned.admit().is_none());
    assert!(host.axo.is_done(&id));
    assert!(closed(&events));
    let error = fixture
        .service
        .prompt(&fixture.folder, &id, "late".into(), text_parts("late"))
        .await
        .unwrap_err();
    assert!(
        matches!(error, crate::errors::ApiError::InvalidArgument(message) if message == "Session is read-only until resumed")
    );
    assert_eq!(fixture.service.loaded(), 0);
    host.session_index.shutdown();
}

// Fixture shutdown waits synchronously for runtime work, so keep a worker separate from the test driver.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn done_cannot_split_mode_selection_from_its_steer() {
    let fixture = Fixture::with_settings(
        vec![
            ScriptedTurn::Reply(reply_text("initial")),
            ScriptedTurn::Reply(reply_text("executed")),
        ],
        json!({"modelRoles": {"reason": "test/m"}}),
    )
    .await;
    let host = indexed_host(&fixture);
    let (id, events) = indexed_chat(&fixture, &host).await;
    let path = session_path(&fixture, &id);
    let service = fixture.service.clone();
    let folder = fixture.folder.clone();
    let chat = id.clone();
    // Poll on the sole worker: axo's detached mode selection can't run until
    // this task yields. Don't poll the caller on to the steer until after Done.
    tokio::spawn(async move {
        let submit = service.set_mode(
            &folder,
            &chat,
            Some("research".into()),
            text_parts("run this"),
        );
        tokio::pin!(submit);
        assert!(futures_util::poll!(&mut submit).is_pending());
        wait_until(|| service.sessions.lock()[&chat].session.mode().is_some()).await;
        assert!(service.finish(&chat).await.is_err());
        submit.await.unwrap();
    })
    .await
    .unwrap();
    wait_settled(&events, 2).await;
    let journal = jsonl(&path);
    assert!(journal
        .iter()
        .any(|row| row["type"] == "submission" && row.to_string().contains("run this")));
    assert!(journal
        .iter()
        .any(|row| row["type"] == "message" && row.to_string().contains("executed")));

    fixture.service.finish(&id).await.unwrap();
    let finished = jsonl(&path);
    assert!(fixture
        .service
        .set_mode(&fixture.folder, &id, None, text_parts("late"))
        .await
        .is_err());
    assert_eq!(jsonl(&path), finished);
    host.session_index.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_done_mark_leaves_the_chat_open() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("done"))]).await;
    let host = indexed_host(&fixture);
    let (id, events) = indexed_chat(&fixture, &host).await;
    // A shut-down index refuses every flag write.
    host.session_index.shutdown();
    assert!(fixture.service.finish(&id).await.is_err());
    assert!(!host.axo.is_done(&id));
    assert!(!closed(&events));
    assert_eq!(fixture.service.loaded(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_resume_keeps_only_done_roots_read_only() {
    if isolated_reopen_test("failed_resume_keeps_only_done_roots_read_only") {
        return;
    }
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_text("done")),
        ScriptedTurn::Reply(reply_text("open")),
    ])
    .await;
    let host = indexed_host(&fixture);
    let (done, _) = indexed_chat(&fixture, &host).await;
    let (open, _) = indexed_chat(&fixture, &host).await;
    let service = &fixture.service;
    service.finish(&done).await.unwrap();
    service.close(&open).await.unwrap();
    let view = fixture.attach(&done, "reader").await;
    host.session_index.shutdown();
    // Keep the provisional loads alive through a failed write, as another caller could.
    for id in [&done, &open] {
        let super::Loaded::Live(_held) = service.load(&fixture.folder, id, true).await.unwrap()
        else {
            panic!("resume must load the root");
        };
        assert!(service.resume(&fixture.folder, id).await.is_err());
        let events = fixture.attach(id, "late").await;
        assert!(
            matches!(events.lock().first(), Some(ChatEvent::Snapshot { state }) if state.read_only == (id == &done))
        );
    }
    assert!(service.is_done(&done));
    assert_eq!(view.lock().len(), 1);
    assert!(service.admitted(&fixture.folder, &done).await.is_err());
    assert!(service.admitted(&fixture.folder, &open).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_resumes_and_done_leave_one_consistent_state() {
    if isolated_reopen_test("concurrent_resumes_and_done_leave_one_consistent_state") {
        return;
    }
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("done"))]).await;
    let host = indexed_host(&fixture);
    let (id, _events) = indexed_chat(&fixture, &host).await;
    let service = &fixture.service;
    service.finish(&id).await.unwrap();
    let (first, second) = tokio::join!(
        service.resume(&fixture.folder, &id),
        service.resume(&fixture.folder, &id)
    );
    first.unwrap();
    second.unwrap();
    assert!(!host.axo.is_done(&id));
    for _ in 0..5 {
        let (done, resumed) =
            tokio::join!(service.finish(&id), service.resume(&fixture.folder, &id));
        resumed.unwrap();
        // Done is refused while the resume holds the chat, or ran wholly before or after it.
        match done {
            Ok(()) if host.axo.is_done(&id) => assert_eq!(service.loaded(), 0),
            Ok(()) => {}
            Err(error) => {
                assert!(matches!(error, crate::errors::ApiError::InvalidArgument(_)));
                assert!(!host.axo.is_done(&id));
            }
        }
    }
    host.session_index.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn done_root_is_read_only_until_resumed() {
    if isolated_reopen_test("done_root_is_read_only_until_resumed") {
        return;
    }
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("done"))]).await;
    let host = indexed_host(&fixture);
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "hello", &events, 1).await;
    wait_until(|| {
        host.chats_list().unwrap().chats.iter().any(|chat| {
            chat.session_id == id && chat.unseen_run_id.is_some() && chat.last_run.is_some()
        })
    })
    .await;
    let chat = host.chats_list().unwrap().chats.pop().unwrap();
    let run = chat.last_run.unwrap();
    assert_eq!(run.detail.as_deref(), Some("done"));
    assert_eq!(chat.unseen_run_id.as_ref(), Some(&run.run_id));
    tokio::task::block_in_place(|| host.chat_done(id.clone())).unwrap();
    assert!(host.axo.is_done(&id));
    let events = fixture.attach(&id, "b").await;
    assert!(
        matches!(events.lock().last(), Some(ChatEvent::Snapshot { state }) if state.read_only && !state.is_child)
    );
    assert_eq!(host.axo.loaded(), 0);
    let error = host
        .axo
        .prompt(&fixture.folder, &id, "no".into(), text_parts("no"))
        .await
        .unwrap_err();
    assert!(
        matches!(error, crate::errors::ApiError::InvalidArgument(message) if message == "Session is read-only until resumed")
    );
    let folder = fixture.folder.to_string_lossy().into_owned();
    tokio::task::block_in_place(|| host.chat_resume(folder, id.clone())).unwrap();
    assert!(!host.axo.is_done(&id));
    assert_eq!(host.axo.loaded(), 1);
    let chat = host.chats_list().unwrap().chats.pop().unwrap();
    assert_eq!(chat.unseen_run_id, None);
    assert_eq!(chat.last_run, Some(run));
    assert!(
        matches!(events.lock().last(), Some(ChatEvent::Snapshot { state }) if !state.read_only)
    );
    host.session_index.shutdown();
}

/// Runs one turn while the relay is stuck in a subscriber, so the run ends inside a lag
/// gap of the session's event buffer. Only a completion in the gap can raise unread.
async fn check_unseen_after_lag(abort: bool) {
    const BLOCKS: usize = 600; // ~2400 stream events against a 1024-event buffer.
    let mut reply = reply_text("");
    reply.content = (0..BLOCKS)
        .map(|i| axo_ai::AssistantBlock::Text {
            text: format!("block {i}"),
            text_signature: None,
        })
        .collect();
    let turn = if abort {
        ScriptedTurn::HangAfter(reply)
    } else {
        ScriptedTurn::Reply(reply)
    };
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("earlier")), turn]).await;
    let host = indexed_host(&fixture);
    let (id, _) = indexed_chat(&fixture, &host).await;
    let earlier = host
        .chats_list()
        .unwrap()
        .chats
        .pop()
        .unwrap()
        .unseen_run_id
        .unwrap();
    host.chat_seen(id.clone(), earlier).unwrap();

    // The relay delivers to subscribers under its state lock: a closed gate stalls it.
    let gate = Arc::new(std::sync::Mutex::new(()));
    let (events, collect) = collector();
    let held = Arc::clone(&gate);
    let sink: EventSink<ChatEvent> = Arc::new(move |event| {
        let _open = held.lock().unwrap();
        collect(event)
    });
    fixture
        .service
        .attach(&fixture.folder, &id, false, "a".into(), sink)
        .await
        .unwrap();
    events.lock().clear(); // Drop the initial snapshot; the next one is the lag rebuild.
    let session = fixture.service.sessions.lock()[&id].session.clone();
    let mut observed = session.subscribe();
    let closed = gate.lock().unwrap();
    let service = fixture.service.clone();
    let (folder, chat) = (fixture.folder.clone(), id.clone());
    tokio::spawn(async move {
        let _ = service
            .prompt(&folder, &chat, "request-lag".into(), text_parts("lag"))
            .await;
    });
    let run_id = tokio::time::timeout(Duration::from_secs(20), async {
        let mut aborted = false;
        loop {
            let event = match observed.recv().await {
                Ok(event) => event,
                // This receiver kept up better than the stalled relay, so the relay lagged too.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if abort && !aborted {
                        aborted = true;
                        session.abort();
                    }
                    continue;
                }
                Err(error) => panic!("session events closed: {error}"),
            };
            match &*event {
                axo::SessionEvent::Agent(axo_agent::AgentEvent::MessageUpdate {
                    event: axo_ai::AssistantEvent::TextEnd { content_index, .. },
                }) if abort && !aborted && *content_index == BLOCKS - 1 => {
                    aborted = true;
                    session.abort();
                }
                axo::SessionEvent::Entry(seq) => {
                    if let axo::store::Entry::RunEnd { run_id, .. } = &*seq.entry {
                        break run_id.clone();
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the run ends while the relay is stalled");
    drop(closed);

    wait_until(|| {
        events
            .lock()
            .iter()
            .any(|event| matches!(event, ChatEvent::Snapshot { .. }))
    })
    .await;
    // The snapshot is sent before notify. Wait for a later relay step so even the
    // negative assertion observes the flag after the lag followup has run.
    fixture
        .service
        .set_title(&fixture.folder, &id, Some("After lag".into()))
        .await
        .unwrap();
    wait_until(|| fixture.service.active_chats()[0].title == "After lag").await;
    let chat = host.chats_list().unwrap().chats.pop().unwrap();
    assert_eq!(chat.unseen_run_id, (!abort).then_some(run_id));
    host.session_index.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_completed_inside_a_lag_gap_marks_the_chat_unseen() {
    check_unseen_after_lag(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_aborted_inside_a_lag_gap_leaves_the_chat_seen() {
    check_unseen_after_lag(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn working_chat_keeps_its_extension_scope_after_release() {
    let fixture = Fixture::new(vec![ScriptedTurn::HangUntilCancel]).await;
    let folder = &fixture.folder;
    std::fs::create_dir_all(folder.join(".axome/axo/extensions")).unwrap();
    let id = fixture.create().await;
    let service = &fixture.service;
    let engine = service.engine().await.unwrap();
    service
        .prompt(folder, &id, "first".into(), text_parts("start"))
        .await
        .unwrap();
    wait_until(|| service.sessions.lock()[&id].busy()).await;
    tokio::task::block_in_place(|| service.release_extension_scope(folder));
    assert!(engine.extensions.scope_active(folder).await);
    assert!(service.finish(&id).await.is_err());
    service.close(&id).await.unwrap();
    assert!(!engine.extensions.scope_active(folder).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn child_readonly_resume_pinning_and_close_lifecycle() {
    if isolated_reopen_test("child_readonly_resume_pinning_and_close_lifecycle") {
        return;
    }
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_text("root reply")),
        ScriptedTurn::Reply(reply_text("wake reply")),
    ])
    .await;
    fixture
        .api
        .lane("m2", vec![ScriptedTurn::Reply(reply_text("child done"))]);

    let host = indexed_host(&fixture);
    let root_id = fixture.create().await;
    let (root_events, sink) = fixture.attach_with_sink(&root_id, "a").await;
    fixture.prompt(&root_id, "hello", &root_events, 1).await;

    let root_session = fixture.service.sessions.lock()[&root_id].session.clone();
    let child = root_session
        .spawn(axo::SpawnRequest {
            task: "check".into(),
            model: Some("test/m2".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let child_id = child.session.id().to_owned();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let live = child.session.attach(None).await.live;
            if !live.running && live.maintenance.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    drop(child);
    drop(root_session);
    wait_settled(&root_events, 2).await;
    fixture.service.detach_sink(&root_id, "a", &sink);
    wait_until(|| fixture.service.loaded() == 0).await;
    fixture.service.wait_retiring(&root_id).await;
    wait_until(|| host.session_index.contains(&root_id).unwrap()).await;
    fixture.service.finish(&root_id).await.unwrap();
    let (root_view, root_sink) = fixture.attach_with_sink(&root_id, "root").await;
    let (old, stale_sink) = fixture.attach_with_sink(&child_id, "b").await;
    let child_events = fixture.attach(&child_id, "b").await;
    let (detached, detached_sink) = fixture.attach_with_sink(&child_id, "detached").await;
    fixture
        .service
        .detach_sink(&child_id, "detached", &detached_sink);
    let check_snapshots = |read_only| {
        for (view, id, child) in [
            (&root_view, &root_id, false),
            (&child_events, &child_id, true),
        ] {
            let events = view.lock();
            let snapshot = events
                .iter()
                .rev()
                .find_map(|event| match event {
                    ChatEvent::Snapshot { state } => Some(state),
                    _ => None,
                })
                .expect("attached session snapshot");
            assert_eq!(&snapshot.session_id, id);
            assert_eq!(snapshot.is_child, child);
            assert_eq!(snapshot.read_only, read_only);
        }
    };
    check_snapshots(true);
    assert_eq!(fixture.service.loaded(), 0);
    assert!(fixture
        .service
        .prompt(
            &fixture.folder,
            &child_id,
            "req-ro".into(),
            text_parts("nope"),
        )
        .await
        .is_err());

    fixture
        .service
        .resume(&fixture.folder, &child_id)
        .await
        .unwrap();
    assert_eq!(fixture.service.loaded(), 2);
    assert!(!host.axo.is_done(&root_id));
    check_snapshots(false);
    fixture.service.detach_sink(&child_id, "b", &stale_sink);
    for (id, view, title) in [
        (&root_id, &root_view, "parent"),
        (&child_id, &child_events, "worker"),
    ] {
        fixture
            .service
            .set_title(&fixture.folder, id, Some(title.into()))
            .await
            .unwrap();
        wait_until(|| {
            view.lock().iter().any(|event| {
                matches!(event,
                    ChatEvent::Live { live } if live.title.as_deref() == Some(title)
                )
            })
        })
        .await;
    }
    assert_eq!(old.lock().len(), 1);
    assert_eq!(detached.lock().len(), 1);
    fixture.service.detach_sink(&root_id, "root", &root_sink);
    let active = fixture.service.active_chats();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].session_id, root_id);

    let (_root_events2, sink) = fixture.attach_with_sink(&root_id, "a2").await;
    fixture.service.detach_sink(&root_id, "a2", &sink);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fixture.service.loaded(), 2);

    let root_events3 = fixture.attach(&root_id, "a3").await;
    fixture.service.close(&child_id).await.unwrap();
    assert!(child_events
        .lock()
        .iter()
        .any(|event| matches!(event, ChatEvent::Closed { .. })));
    assert_eq!(fixture.service.loaded(), 1);
    assert!(!root_events3
        .lock()
        .iter()
        .any(|event| matches!(event, ChatEvent::Closed { .. })));

    let child_events2 = fixture.attach(&child_id, "b2").await;
    {
        let events = child_events2.lock();
        let snapshot = events
            .iter()
            .find_map(|event| match event {
                ChatEvent::Snapshot { state } => Some(state),
                _ => None,
            })
            .expect("reattached child snapshot");
        assert!(!snapshot.read_only);
        assert!(snapshot.is_child);
    }
    assert_eq!(fixture.service.loaded(), 2);

    fixture.service.close(&root_id).await.unwrap();
    assert!(root_events3
        .lock()
        .iter()
        .any(|event| matches!(event, ChatEvent::Closed { .. })));
    assert!(child_events2
        .lock()
        .iter()
        .any(|event| matches!(event, ChatEvent::Closed { .. })));
    assert_eq!(fixture.service.loaded(), 0);
    host.session_index.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn child_readonly_upgrades_when_root_opens() {
    if isolated_reopen_test("child_readonly_upgrades_when_root_opens") {
        return;
    }
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_text("root reply")),
        ScriptedTurn::Reply(reply_text("wake reply")),
    ])
    .await;
    fixture.api.lane(
        "m2",
        vec![
            ScriptedTurn::Reply(reply_text("child done")),
            ScriptedTurn::Reply(reply_text("child follow-up")),
        ],
    );

    let root_id = fixture.create().await;
    let (root_events, root_sink) = fixture.attach_with_sink(&root_id, "a").await;
    fixture.prompt(&root_id, "hello", &root_events, 1).await;

    let root_session = fixture.service.sessions.lock()[&root_id].session.clone();
    let child = root_session
        .spawn(axo::SpawnRequest {
            task: "check".into(),
            model: Some("test/m2".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let child_id = child.session.id().to_owned();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let live = child.session.attach(None).await.live;
            if !live.running && live.maintenance.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    drop(child);
    drop(root_session);
    wait_settled(&root_events, 2).await;

    // Unload the root so attaching the child first falls back to a read-only snapshot
    // (as happens on tab restore before the root chat attaches).
    fixture.service.detach_sink(&root_id, "a", &root_sink);
    wait_until(|| fixture.service.loaded() == 0).await;
    fixture.service.wait_retiring(&root_id).await;

    let child_events = fixture.attach(&child_id, "side-tab").await;
    {
        let events = child_events.lock();
        let snapshot = events
            .iter()
            .rev()
            .find_map(|event| match event {
                ChatEvent::Snapshot { state } => Some(state),
                _ => None,
            })
            .expect("initial read-only child snapshot");
        assert!(snapshot.is_child);
        assert!(snapshot.read_only);
    }

    // Attaching the root must automatically upgrade the waiting child side-chat subscriber to live.
    let _root_reopened = fixture.attach(&root_id, "root-reopen").await;
    wait_until(|| {
        child_events.lock().iter().rev().any(|event| {
            matches!(event, ChatEvent::Snapshot { state } if state.is_child && !state.read_only)
        })
    })
    .await;

    // Subsequent live activity on the child streams directly to the upgraded side-chat tab.
    fixture
        .service
        .set_title(&fixture.folder, &child_id, Some("live-child".into()))
        .await
        .unwrap();
    wait_until(|| {
        child_events.lock().iter().any(|event| {
            matches!(event, ChatEvent::Live { live } if live.title.as_deref() == Some("live-child"))
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_group_by_anchor_across_live_and_closed_sessions() {
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[("r1", "read", json!({"path": "notes.txt"}))])),
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "e1",
            "edit",
            json!({
                "path": "notes.txt",
                "edits": [{"oldText": "greeting.", "newText": "updated greeting."}]
            }),
        )])),
        ScriptedTurn::Reply(reply_tool_calls(&[
            (
                "e2",
                "edit",
                json!({
                    "path": "notes.txt",
                    "edits": [{"oldText": "updated greeting.", "newText": "final greeting.\nextra line"}]
                }),
            ),
            (
                "w1",
                "write",
                json!({
                    "path": "local://scratch.md",
                    "content": "# Scratch\nLine 2\n"
                }),
            ),
        ])),
        ScriptedTurn::Reply(reply_text("done")),
    ])
    .await;

    let session_id = fixture.create().await;
    let events = fixture.attach(&session_id, "a1").await;
    fixture
        .prompt(&session_id, "update files", &events, 1)
        .await;

    let groups = vec![
        ChatChangeGroup {
            id: "a".into(),
            entries: vec![tool_call_entry(&events, "e1")],
        },
        ChatChangeGroup {
            id: "b".into(),
            entries: vec![tool_call_entry(&events, "e2")],
        },
        ChatChangeGroup {
            id: "none".into(),
            entries: vec![tool_call_entry(&events, "r1")],
        },
    ];

    let live = fixture
        .service
        .changes(&fixture.folder, &session_id, groups.clone())
        .await
        .unwrap();
    assert_eq!(live.session.len(), 2);
    let notes = &live.session[0];
    assert_eq!(notes.status, GitStatus::Modified);
    assert!(!notes.discontinuous && !notes.observed && !notes.unfinished);
    assert_eq!(
        (notes.additions, notes.deletions),
        (Some(2), Some(1)),
        "re-diffed multi-mutation diff"
    );
    let local = &live.session[1];
    assert_eq!(local.url.as_deref(), Some("local://scratch.md"));
    assert_eq!(local.status, GitStatus::Added);
    assert_eq!(local.before, None);

    assert_eq!(
        live.groups.keys().map(String::as_str).collect::<Vec<_>>(),
        ["a", "b"],
        "a group whose entries changed nothing is omitted"
    );
    let first = &live.groups["a"];
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].key, notes.key);
    let second = &live.groups["b"];
    assert_eq!(
        second
            .iter()
            .map(|file| file.key.as_str())
            .collect::<Vec<_>>(),
        [notes.key.as_str(), local.key.as_str()]
    );
    assert_eq!(
        first[0].after, second[0].before,
        "the turns chain on one blob"
    );

    let notes_content = fixture
        .service
        .change_diff(&fixture.folder, notes.before.clone(), notes.after.clone())
        .await
        .unwrap();
    assert!(!notes_content.binary);
    assert_eq!(
        notes_content.old_content.as_deref(),
        Some("Remember the greeting.\n")
    );
    assert_eq!(
        notes_content.new_content.as_deref(),
        Some("Remember the final greeting.\nextra line\n")
    );
    let local_content = fixture
        .service
        .change_diff(&fixture.folder, None, local.after.clone())
        .await
        .unwrap();
    assert_eq!(local_content.old_content, None);
    assert_eq!(
        local_content.new_content.as_deref(),
        Some("# Scratch\nLine 2\n")
    );

    // A blob is read only through a session of this folder.
    let outside = std::env::temp_dir();
    assert!(fixture
        .service
        .change_diff(&outside, None, local.after.clone())
        .await
        .is_err());

    // Closed session: the lock-free Axo path gives the same answer.
    fixture.service.close(&session_id).await.unwrap();
    let closed = fixture
        .service
        .changes(&fixture.folder, &session_id, groups)
        .await
        .unwrap();
    assert_eq!(closed, live);
    let notes_closed = fixture
        .service
        .change_diff(&fixture.folder, notes.before.clone(), notes.after.clone())
        .await
        .unwrap();
    assert_eq!(notes_closed.old_content, notes_content.old_content);
    assert_eq!(notes_closed.new_content, notes_content.new_content);
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_include_a_child_session_and_read_its_blobs() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("noted"))]).await;
    fixture.api.lane(
        "m2",
        vec![
            ScriptedTurn::Reply(reply_tool_calls(&[(
                "w1",
                "write",
                json!({"path": "child.txt", "content": "from the child\n"}),
            )])),
            ScriptedTurn::Reply(reply_text("child done")),
        ],
    );
    let id = fixture.create().await;
    let _events = fixture.attach(&id, "a").await;
    let session = fixture.service.sessions.lock()[&id].session.clone();
    let child = session
        .spawn(axo::SpawnRequest {
            task: "write it".into(),
            model: Some("test/m2".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let live = child.session.attach(None).await.live;
            if !live.running && live.maintenance.is_none() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let changes = fixture
        .service
        .changes(&fixture.folder, &id, Vec::new())
        .await
        .unwrap();
    assert_eq!(changes.session.len(), 1);
    let file = &changes.session[0];
    assert!(file.path.ends_with("child.txt"));
    assert_eq!(file.status, GitStatus::Added);
    let after = file.after.clone().unwrap();
    assert_eq!(after.session_id, child.session.id());
    assert!(changes.groups.is_empty());

    let content = fixture
        .service
        .change_diff(&fixture.folder, None, Some(after))
        .await
        .unwrap();
    assert_eq!(content.old_content, None);
    assert_eq!(content.new_content.as_deref(), Some("from the child\n"));
    session.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_mark_files_a_command_created_modified_and_deleted() {
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "b1",
            "bash",
            json!({"command": "printf 'made\\n' > made.txt && printf 'more\\n' >> notes.txt && mkdir gone && printf 'x\\n' > gone/old.txt"}),
        )])),
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "b2",
            "bash",
            json!({"command": "rm gone/old.txt && rm made.txt && false"}),
        )])),
        ScriptedTurn::Reply(reply_text("done")),
    ])
    .await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "run it", &events, 1).await;

    let changes = fixture
        .service
        .changes(
            &fixture.folder,
            &id,
            vec![
                ChatChangeGroup {
                    id: "first".into(),
                    entries: vec![tool_call_entry(&events, "b1")],
                },
                ChatChangeGroup {
                    id: "second".into(),
                    entries: vec![tool_call_entry(&events, "b2")],
                },
            ],
        )
        .await
        .unwrap();
    let rows = |files: &[axome_protocol::chat::ChatFileChange]| {
        let mut rows: Vec<_> = files
            .iter()
            .map(|file| {
                assert!(file.observed, "{} was changed by a command", file.path);
                // A command that exits non-zero still finished.
                assert!(!file.unfinished);
                let name = file.path.rsplit('/').next().unwrap().to_owned();
                (name, file.status)
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows
    };
    let named = |name: &str, status| (name.to_owned(), status);
    assert_eq!(
        rows(&changes.groups["first"]),
        [
            named("made.txt", GitStatus::Added),
            named("notes.txt", GitStatus::Modified),
            named("old.txt", GitStatus::Added),
        ]
    );
    assert_eq!(
        rows(&changes.groups["second"]),
        [
            named("made.txt", GitStatus::Deleted),
            named("old.txt", GitStatus::Deleted),
        ]
    );
    // Created then deleted is nothing on disk over the whole chat, even though axo cannot tie a
    // command's deletion to the bytes it removed and so keeps the file as discontinuous.
    assert_eq!(
        rows(&changes.session),
        [named("notes.txt", GitStatus::Modified)]
    );
    // Outside git, a command changes files whose earlier bytes nobody saved: no diff to show.
    let modified = &changes.session[0];
    assert!(modified.before.is_none() && modified.after.is_some());
    let deleted = changes.groups["second"]
        .iter()
        .find(|file| file.path.ends_with("made.txt"))
        .unwrap();
    assert!(deleted.before.is_none() && deleted.after.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_orders_steers_first_withdraws_and_send_now_releases_held_input() {
    let fixture = Fixture::new(vec![
        ScriptedTurn::HangUntilCancel,
        ScriptedTurn::Reply(reply_text("delivered after send_now")),
    ])
    .await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;

    fixture
        .service
        .prompt(
            &fixture.folder,
            &id,
            "p1".into(),
            vec![ChatPart::Text {
                text: "start".into(),
            }],
        )
        .await
        .unwrap();
    wait_until(|| {
        events
            .lock()
            .iter()
            .any(|event| matches!(event, ChatEvent::Delta { .. }))
    })
    .await;

    // Queue a follow-up first, then a steer: live.queue keeps steers before follow-ups.
    fixture
        .service
        .follow_up(
            &fixture.folder,
            &id,
            vec![ChatPart::Text {
                text: "later".into(),
            }],
        )
        .await
        .unwrap();
    fixture
        .service
        .steer(
            &fixture.folder,
            &id,
            vec![ChatPart::Text {
                text: "sooner".into(),
            }],
        )
        .await
        .unwrap();

    let latest_queue = || {
        events
            .lock()
            .iter()
            .rev()
            .find_map(|event| match event {
                ChatEvent::Live { live } => Some(live.queue.clone()),
                _ => None,
            })
            .unwrap_or_default()
    };
    wait_until(|| latest_queue().len() == 2).await;
    let queue = latest_queue();
    assert_eq!(queue[0].kind, axome_protocol::chat::ChatQueueKind::Steer);
    assert_eq!(
        queue[0].parts,
        vec![ChatPart::Text {
            text: "sooner".into()
        }]
    );
    assert_eq!(queue[1].kind, axome_protocol::chat::ChatQueueKind::FollowUp);
    assert_eq!(
        queue[1].parts,
        vec![ChatPart::Text {
            text: "later".into()
        }]
    );

    // Withdraw the follow-up; re-withdrawing fails with NotFound.
    let withdrawn = fixture
        .service
        .withdraw(&fixture.folder, &id, queue[1].submission_id.clone())
        .await
        .unwrap();
    assert_eq!(
        withdrawn,
        vec![ChatPart::Text {
            text: "later".into()
        }]
    );
    assert!(matches!(
        fixture
            .service
            .withdraw(&fixture.folder, &id, queue[1].submission_id.clone())
            .await,
        Err(crate::errors::ApiError::NotFound(_))
    ));
    wait_until(|| latest_queue().len() == 1).await;

    // Interrupt and send now aborts the active run and delivers the held steer immediately.
    fixture
        .service
        .send_now(&fixture.folder, &id)
        .await
        .unwrap();
    wait_settled(&events, 1).await;
    assert!(latest_queue().is_empty());
    let texts: Vec<_> = events
        .lock()
        .iter()
        .filter_map(|event| match event {
            ChatEvent::Entry {
                entry:
                    ChatEntry {
                        body: ChatEntryBody::Assistant { blocks, .. },
                        ..
                    },
            } => blocks.iter().find_map(|b| match b {
                axome_protocol::chat::ChatBlock::Text { text } => Some(text.clone()),
                _ => None,
            }),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|text| text == "delivered after send_now"));
}

#[test]
fn diff_content_marks_binary_sides() {
    use super::changes::diff_content;
    let text = diff_content(Some(b"a".to_vec()), Some(b"b".to_vec()));
    assert_eq!(text.old_content.as_deref(), Some("a"));
    assert_eq!(text.new_content.as_deref(), Some("b"));
    assert!(!text.binary);

    let created = diff_content(None, Some(b"b".to_vec()));
    assert_eq!(created.old_content, None);
    assert_eq!(created.new_content.as_deref(), Some("b"));
    assert!(!created.binary);

    let deleted = diff_content(Some(b"a".to_vec()), None);
    assert_eq!(deleted.old_content.as_deref(), Some("a"));
    assert_eq!(deleted.new_content, None);
    assert!(!deleted.binary);

    for content in [
        diff_content(Some(vec![0]), Some(b"b".to_vec())),
        diff_content(Some(b"a".to_vec()), Some(vec![0xff])),
        diff_content(Some(vec![0]), None),
    ] {
        assert!(content.binary);
        assert_eq!(content.old_content, None);
        assert_eq!(content.new_content, None);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn search_docs_indexes_llms_txt_and_doc_scheme_resolves_live_and_closed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, ctype, body) = match path {
                    "/llms.txt" => (
                        "200 OK",
                        "text/plain",
                        "# Docs\n- [Client](/guide.md): HTTP client guide\n",
                    ),
                    "/guide.md" => (
                        "200 OK",
                        "text/markdown",
                        "# Client {#client}\n\nUse `ClientBuilder::timeout` to set timeouts.\n",
                    ),
                    _ => ("404 Not Found", "text/plain", "missing"),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let llms_url = format!("http://{addr}/llms.txt");
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "docs_1",
            "call",
            json!({"tool": "search_docs", "args": {"query": "ClientBuilder timeout", "source": llms_url}}),
        )])),
        ScriptedTurn::Reply(reply_text("found timeout docs")),
    ])
    .await;
    let id = fixture.create().await;
    let (events, sink) = fixture.attach_with_sink(&id, "a").await;
    fixture
        .prompt(&id, "look up ClientBuilder timeout", &events, 1)
        .await;

    let doc_url = entries(&events.lock())
        .into_iter()
        .find_map(|entry| match &entry.body {
            axome_protocol::chat::ChatEntryBody::ToolResult {
                tool_name, details, ..
            } if tool_name == "search_docs" => details
                .as_ref()
                .and_then(|d| d["hits"][0]["docUrl"].as_str())
                .map(str::to_owned),
            _ => None,
        })
        .expect("search_docs tool result with docUrl");
    assert!(doc_url.starts_with("doc://"), "{doc_url}");

    // Live resolve_link works for doc://
    let live_target = fixture
        .service
        .resolve_link(&fixture.folder, &id, doc_url.clone())
        .await
        .unwrap();
    assert!(matches!(
        live_target,
        ChatLinkTarget::File { is_dir: false, .. }
    ));

    // Closed session resolve_link also resolves doc://
    fixture.service.detach_sink(&id, "a", &sink);
    wait_until(|| fixture.service.loaded() == 0).await;
    let closed_target = fixture
        .service
        .resolve_link(&fixture.folder, &id, doc_url)
        .await
        .unwrap();
    assert!(matches!(
        closed_target,
        ChatLinkTarget::File { is_dir: false, .. }
    ));

    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn web_search_tool_uses_configured_searxng_backend() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let body = json!({
                "results": [{
                    "title": "Axome Docs",
                    "url": "https://example.com/axome",
                    "content": "SearXNG mock snippet"
                }]
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "ws_1",
            "web_search",
            json!({"query": "axome docs"}),
        )])),
        ScriptedTurn::Reply(reply_text("done")),
    ])
    .await;
    std::fs::create_dir_all(&fixture.service.dirs.config).unwrap();
    std::fs::write(
        fixture.service.dirs.settings_path(),
        json!({
            "axo": {
                "generateTitles": false,
                "webSearch": {
                    "enabled": true,
                    "providers": ["searxng"],
                    "searxngUrl": format!("http://{addr}")
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "search axome docs", &events, 1).await;

    let provider = entries(&events.lock())
        .into_iter()
        .find_map(|entry| match &entry.body {
            axome_protocol::chat::ChatEntryBody::ToolResult {
                tool_name,
                is_error,
                details,
                ..
            } if tool_name == "web_search" => {
                assert!(!is_error);
                details
                    .as_ref()
                    .and_then(|d| d["provider"].as_str())
                    .map(str::to_owned)
            }
            _ => None,
        })
        .expect("web_search tool result");
    assert_eq!(provider, "searxng");

    server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_whose_folder_is_gone_or_cannot_open_attaches_read_only() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("hello"))]).await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "first", &events, 1).await;
    fixture.service.close(&id).await.unwrap();

    let blocked = |events: &Events| match events.lock().first() {
        Some(ChatEvent::Snapshot { state }) => {
            assert!(state.read_only);
            assert!(!state.entries.is_empty());
            state.blocked.clone()
        }
        other => panic!("expected a snapshot, got {other:?}"),
    };
    let attach = async |folder_missing: bool, attach_id: &str| {
        let (events, sink) = collector();
        fixture
            .service
            .attach(&fixture.folder, &id, folder_missing, attach_id.into(), sink)
            .await
            .unwrap();
        events
    };

    std::fs::remove_dir_all(&fixture.folder).unwrap();
    let gone = attach(true, "gone").await;
    assert_eq!(
        blocked(&gone),
        Some(axome_protocol::chat::ChatBlocked::FolderMissing {
            path: fixture.folder.to_string_lossy().into_owned()
        })
    );

    // Something that is not a folder now sits at the path, so the session cannot open.
    std::fs::write(&fixture.folder, "").unwrap();
    let failed = attach(false, "failed").await;
    assert!(
        matches!(blocked(&failed), Some(axome_protocol::chat::ChatBlocked::OpenFailed { message }) if !message.is_empty())
    );
    // A session that does not exist is still refused.
    let (_events, sink) = collector();
    assert!(matches!(
        fixture
            .service
            .attach(&fixture.folder, "missing", false, "none".into(), sink)
            .await,
        Err(crate::errors::ApiError::NotFound(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn release_stops_a_running_chat_so_its_copy_has_nothing_to_resume() {
    if isolated_reopen_test("release_stops_a_running_chat_so_its_copy_has_nothing_to_resume") {
        return;
    }
    let fixture = Fixture::new(vec![
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "call_bg",
            "bash",
            json!({"command": "sleep 300", "async": true}),
        )])),
        ScriptedTurn::Reply(reply_tool_calls(&[(
            "call_fg",
            "bash",
            json!({"command": "touch fg-started; sleep 300"}),
        )])),
    ])
    .await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture
        .service
        .prompt(&fixture.folder, &id, "req".into(), text_parts("work"))
        .await
        .unwrap();
    wait_until(|| fixture.folder.join("fg-started").exists()).await;
    assert!(fixture.service.finish(&id).await.is_err());

    fixture.service.release(&id).await.unwrap();
    wait_until(|| {
        events.lock().iter().any(|event| {
            matches!(
                event,
                ChatEvent::Entry {
                    entry: ChatEntry {
                        body: ChatEntryBody::RunEnd {
                            outcome: ChatRunOutcome::Aborted,
                            ..
                        },
                        ..
                    }
                }
            )
        })
    })
    .await;
    {
        let sessions = fixture.service.sessions.lock();
        assert!(sessions[&id].idle_and_unadmitted());
        assert!(sessions[&id]
            .session
            .jobs()
            .iter()
            .all(|job| job.status == axo::JobStatus::Failed));
    }
    // Releasing an idle or unloaded chat changes nothing.
    fixture.service.release(&id).await.unwrap();
    fixture.service.release("unloaded").await.unwrap();

    let archive = fixture.dir.join("chat.tar");
    let elsewhere = fixture.dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    fixture
        .service
        .pack(&fixture.folder, &id, &archive)
        .await
        .unwrap();
    let copy = fixture.service.unpack(&archive, &elsewhere).await.unwrap();
    let (opened, sink) = collector();
    fixture
        .service
        .attach(&elsewhere, &copy.session_id, false, "copy".into(), sink)
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let opened = opened.lock();
    let Some(ChatEvent::Snapshot { state }) = opened.first() else {
        panic!("expected a snapshot, got {:?}", opened.first());
    };
    assert!(!state.read_only && !state.live.running);
    assert!(state.live.jobs.iter().all(|job| !job.status.is_active()));
    assert_eq!(opened.len(), 1, "the copy started work: {opened:?}");
    assert_eq!(fixture.api.requests().len(), 2);
}

/// An in-process driver that answers every run with one reply and records the user text it saw.
struct RouterDriver {
    seen: Arc<Mutex<Vec<String>>>,
    can_compact: bool,
    reset_compacted_calls: Arc<std::sync::atomic::AtomicUsize>,
    yield_plan: bool,
}

fn router_model(id: &str) -> axo::DriverModel {
    axo::DriverModel {
        driver: "fake".into(),
        id: id.into(),
        name: format!("Fake {id}"),
        context_window: Some(128_000),
        thinking_levels: vec![axo_ai::ThinkingLevel::Off, axo_ai::ThinkingLevel::Medium],
    }
}

#[async_trait::async_trait]
impl axo::SessionDriverFactory for RouterDriver {
    fn id(&self) -> &str {
        "fake"
    }
    fn display_name(&self) -> &str {
        "Fake"
    }
    fn models(&self) -> Vec<axo::DriverModel> {
        vec![router_model("alpha")]
    }
    async fn create(
        &self,
        cx: axo::DriverInitContext,
    ) -> Result<Arc<dyn axo::SessionDriver>, axo::Error> {
        Ok(Arc::new(RouterSession {
            cx,
            seen: Arc::clone(&self.seen),
            can_compact: self.can_compact,
            reset_compacted_calls: Arc::clone(&self.reset_compacted_calls),
            yield_plan: self.yield_plan,
        }))
    }
    async fn resume(
        &self,
        cx: axo::DriverInitContext,
        _saved_state: Option<Value>,
    ) -> Result<Arc<dyn axo::SessionDriver>, axo::Error> {
        self.create(cx).await
    }
}

struct RouterSession {
    cx: axo::DriverInitContext,
    seen: Arc<Mutex<Vec<String>>>,
    can_compact: bool,
    reset_compacted_calls: Arc<std::sync::atomic::AtomicUsize>,
    yield_plan: bool,
}

#[async_trait::async_trait]
impl axo::SessionDriver for RouterSession {
    fn capabilities(&self) -> axo::SessionCapabilities {
        axo::SessionCapabilities {
            can_prompt: true,
            can_steer_mid_turn: false,
            can_compact: self.can_compact,
            can_shake: false,
            can_navigate: false,
            can_fork_leaf: false,
            can_fork_at_entry: false,
            can_fork_while_running: false,
            can_side: false,
            can_resume: true,
            can_switch_model: true,
            can_switch_thinking: true,
            can_switch_tier: false,
        }
    }
    fn initial_model(&self) -> Option<axo::DriverModel> {
        Some(router_model("alpha"))
    }
    fn available_models(&self) -> Vec<axo::DriverModel> {
        vec![router_model("alpha")]
    }
    async fn run(
        &self,
        run: Arc<axo::DriverRun>,
        input: Vec<axo_agent::QueuedMessage>,
        _cancel: axo::RunCancel,
    ) -> Result<axo_agent::RunOutcome, axo::Error> {
        for message in &input {
            if let axo_agent::AgentMessage::Llm(axo_ai::Message::User(user)) = &message.message {
                self.seen.lock().push(
                    user.content
                        .iter()
                        .filter_map(axo_ai::UserBlock::as_text)
                        .collect(),
                );
            }
        }
        run.commit_user_messages(input).await?;
        let (reply, results) = if self.yield_plan {
            let Value::Object(args) = json!({
                "title": "Draft",
                "file": "local://draft.md",
                "saveAs": "draft.md",
            }) else {
                unreachable!()
            };
            let outcome = run
                .execute_tool(
                    "review-1".into(),
                    "yield".into(),
                    args.clone(),
                    tokio_util::sync::CancellationToken::new(),
                )
                .await?;
            assert!(
                !outcome.output.is_error,
                "yield failed: {:?}",
                outcome.output
            );
            let reply = axo_ai::AssistantMessage {
                content: vec![axo_ai::AssistantBlock::ToolCall(axo_ai::ToolCall {
                    id: "review-1".into(),
                    name: "yield".into(),
                    arguments: args,
                    arguments_error: None,
                    thought_signature: None,
                })],
                api: axo_ai::ApiKind::ProviderEncoded,
                provider: "fake".into(),
                model: "alpha".into(),
                response_model: None,
                response_id: None,
                provider_thinking_level: None,
                thinking_level: None,
                service_tier: axo_ai::ServiceTier::Standard,
                usage: axo_ai::Usage::default(),
                stop_reason: axo_ai::StopReason::ToolUse,
                error_message: None,
                failure: None,
                raw_stop_reason: None,
                timestamp: axo_ai::now_ms(),
                duration_ms: Some(1),
            };
            let result = axo_ai::ToolResultMessage {
                tool_call_id: "review-1".into(),
                tool_name: "yield".into(),
                content: outcome.output.content,
                details: outcome.output.details,
                is_error: false,
                timestamp: axo_ai::now_ms(),
                duration_ms: Some(outcome.duration_ms),
            };
            (reply, vec![result])
        } else {
            let reply = axo_ai::AssistantMessage {
                content: vec![axo_ai::AssistantBlock::Text {
                    text: "driver ok".into(),
                    text_signature: None,
                }],
                api: axo_ai::ApiKind::ProviderEncoded,
                provider: "fake".into(),
                model: "alpha".into(),
                response_model: None,
                response_id: None,
                provider_thinking_level: None,
                thinking_level: None,
                service_tier: axo_ai::ServiceTier::Standard,
                usage: axo_ai::Usage {
                    input: 10,
                    output: 5,
                    ..Default::default()
                },
                stop_reason: axo_ai::StopReason::Stop,
                error_message: None,
                failure: None,
                raw_stop_reason: None,
                timestamp: axo_ai::now_ms(),
                duration_ms: Some(1),
            };
            (reply, Vec::new())
        };
        run.commit_round(reply, results, None).await?;
        self.cx.set_context_usage(100, 128_000);
        Ok(axo_agent::RunOutcome::Done)
    }
    async fn reset_compacted(&self) -> Result<(), axo::Error> {
        self.reset_compacted_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

impl Fixture {
    /// Registers the `fake` driver; returns the user texts its runs see.
    async fn with_router_driver(&self) -> Arc<Mutex<Vec<String>>> {
        self.with_router_driver_config(false, false).await.0
    }

    /// Registers the `fake` driver with optional compaction and plan-yield behavior.
    async fn with_router_driver_config(
        &self,
        can_compact: bool,
        yield_plan: bool,
    ) -> (Arc<Mutex<Vec<String>>>, Arc<std::sync::atomic::AtomicUsize>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reset_compacted_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.service
            .engine()
            .await
            .unwrap()
            .axo
            .drivers()
            .register(Arc::new(RouterDriver {
                seen: Arc::clone(&seen),
                can_compact,
                reset_compacted_calls: Arc::clone(&reset_compacted_calls),
                yield_plan,
            }))
            .unwrap();
        (seen, reset_compacted_calls)
    }
}

/// The last `BackendChanged` event received on `events`.
fn backend_changed(events: &Events) -> Option<(ChatBackend, ChatCapabilities)> {
    events.lock().iter().rev().find_map(|event| match event {
        ChatEvent::BackendChanged {
            backend,
            capabilities,
        } => Some((backend.clone(), *capabilities)),
        _ => None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_chat_picking_a_driver_model_switches_in_place_and_adopts_the_default() {
    let fixture = Fixture::new(vec![]).await;
    fixture.with_router_driver().await;
    let id = fixture.create().await;
    // `create` adopted `test/m`; start over as a first-run host with no default.
    std::fs::write(
        fixture.service.dirs.settings_path(),
        json!({"axo": {"generateTitles": false, "pi": {"enabled": false}}}).to_string(),
    )
    .unwrap();
    let events = fixture.attach(&id, "a").await;
    let second = fixture.attach(&id, "b").await;
    fixture
        .service
        .run_command(
            &fixture.folder,
            &id,
            "model".into(),
            json!({"model": "fake/alpha"}),
        )
        .await
        .unwrap();
    wait_until(|| backend_changed(&events).is_some() && backend_changed(&second).is_some()).await;
    // Both attachments hear the in-place backend switch without closing the session or cluttering
    // the empty transcript with a pre-conversation BackendChange entry.
    for events in [&events, &second] {
        let (backend, caps) = backend_changed(events).expect("backend changed");
        assert_eq!(
            backend,
            ChatBackend::Driver {
                driver: "fake".into()
            }
        );
        assert!(!caps.can_fork_while_running);
        let events = events.lock();
        assert!(!events.iter().any(|e| matches!(e, ChatEvent::Closed { .. })));
        assert!(!events.iter().any(|e| matches!(
            e,
            ChatEvent::Entry {
                entry: ChatEntry {
                    body: ChatEntryBody::BackendChange { .. },
                    ..
                }
            }
        )));
    }
    assert_eq!(fixture.global()["defaultModel"], "fake/alpha");
}

#[tokio::test(flavor = "multi_thread")]
async fn keyword_on_another_backend_switches_in_place_and_delivers_the_prompt_once() {
    let fixture =
        Fixture::with_settings(vec![], json!({"modelRoles": {"conduct": "fake/alpha"}})).await;
    let seen = fixture.with_router_driver().await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture
        .service
        .prompt(
            &fixture.folder,
            &id,
            "request-keyword".into(),
            text_parts("orchestrate the release"),
        )
        .await
        .unwrap();
    wait_settled(&events, 1).await;
    let (backend, caps) = backend_changed(&events).expect("the keyword switched backends");
    assert_eq!(
        backend,
        ChatBackend::Driver {
            driver: "fake".into()
        }
    );
    assert!(!caps.can_fork_while_running);
    {
        let seen = seen.lock();
        assert_eq!(
            seen.iter()
                .filter(|text| text.contains("orchestrate the release"))
                .count(),
            1,
            "{seen:?}"
        );
    }

    // Switching back to native after a conversational turn records a visible BackendChange entry
    // and exposes native capabilities + Native fork outcome.
    fixture
        .service
        .run_command(
            &fixture.folder,
            &id,
            "model".into(),
            json!({"model": "test/m"}),
        )
        .await
        .unwrap();
    wait_until(|| matches!(backend_changed(&events), Some((ChatBackend::Native, _)))).await;
    let (backend, caps) = backend_changed(&events).unwrap();
    assert_eq!(backend, ChatBackend::Native);
    assert!(caps.can_fork_while_running);
    wait_until(|| {
        events.lock().iter().any(|e| {
            matches!(
                e,
                ChatEvent::Entry {
                    entry: ChatEntry {
                        body: ChatEntryBody::BackendChange {
                            from: ChatBackend::Driver { driver },
                            to: ChatBackend::Native,
                            seeded: false,
                        },
                        ..
                    }
                } if driver == "fake"
            )
        })
    })
    .await;

    let user_entry_id = events
        .lock()
        .iter()
        .find_map(|e| match e {
            ChatEvent::Entry {
                entry:
                    ChatEntry {
                        id,
                        body: ChatEntryBody::User { .. },
                        ..
                    },
            } => Some(id.clone()),
            _ => None,
        })
        .expect("user entry recorded");
    let forked = fixture
        .service
        .fork(&fixture.folder, &id, user_entry_id)
        .await
        .unwrap();
    assert_eq!(forked.outcome, ChatForkOutcome::Native);
}

#[tokio::test(flavor = "multi_thread")]
async fn accepting_a_plan_works_back_on_the_original_backend() {
    let reply = reply_tool_calls(&[(
        "review-1",
        "yield",
        json!({"title": "Draft", "file": "local://draft.md", "saveAs": "draft.md"}),
    )]);
    let fixture = Fixture::with_settings(
        vec![ScriptedTurn::Reply(reply)],
        json!({"modelRoles": {"reason": "test/m"}}),
    )
    .await;
    let seen = fixture.with_router_driver().await;
    let id = fixture
        .service
        .create(
            &fixture.folder,
            "fake/alpha".into(),
            ChatThinking::Off,
            ChatServiceTier::Standard,
        )
        .await
        .unwrap();
    let events = fixture.attach(&id, "a").await;
    // Plan mode's model is native: entering it switches the chat to Native in place.
    fixture
        .service
        .set_mode(&fixture.folder, &id, Some("plan".into()), vec![])
        .await
        .unwrap();
    wait_until(|| matches!(backend_changed(&events), Some((ChatBackend::Native, _)))).await;
    fixture.prompt(&id, "plan it", &events, 1).await;
    {
        let held = fixture.service.live(&fixture.folder, &id).await.unwrap();
        let schemes = held.session.schemes();
        let url = schemes.exact("local://draft.md").unwrap();
        let axo::schemes::Target::File { path, .. } = schemes.resolve(&url).await.unwrap() else {
            panic!("local:// is a file scheme");
        };
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "# Draft\n").unwrap();
    }
    // CompactWork on a native plan returning to a seeded/non-compacting driver must skip redundant
    // compaction and run the work turn on the same session.
    let path = fixture
        .service
        .accept_plan(
            &fixture.folder,
            &id,
            "review-1".into(),
            "draft.md".into(),
            axome_protocol::chat::ChatPlanThen::CompactWork,
        )
        .await
        .unwrap();
    wait_until(|| {
        matches!(
            backend_changed(&events),
            Some((ChatBackend::Driver { ref driver }, _)) if driver == "fake"
        )
    })
    .await;
    wait_until(|| seen.lock().iter().any(|text| text.contains(&path))).await;
    wait_settled(&events, 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn readonly_attach_after_backend_switch_uses_projection() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("done"))]).await;
    fixture.with_router_driver().await;
    let host = indexed_host(&fixture);
    let (id, events) = indexed_chat(&fixture, &host).await;
    fixture
        .service
        .run_command(
            &fixture.folder,
            &id,
            "model".into(),
            json!({"model": "fake/alpha"}),
        )
        .await
        .unwrap();
    wait_until(|| {
        matches!(
            backend_changed(&events),
            Some((ChatBackend::Driver { ref driver }, _)) if driver == "fake"
        )
    })
    .await;
    wait_settled(&events, 1).await;
    fixture.service.finish(&id).await.unwrap();
    let readonly = fixture.attach(&id, "ro").await;
    {
        let readonly = readonly.lock();
        let Some(ChatEvent::Snapshot { state }) = readonly.first() else {
            panic!("expected a snapshot, got {:?}", readonly.first());
        };
        assert!(state.read_only);
        assert_eq!(
            state.backend,
            ChatBackend::Driver {
                driver: "fake".into()
            }
        );
        assert_eq!(state.live.stats.context_window, 128_000);
    }
    host.session_index.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn live_backend_switch_syncs_context_usage_and_resets_tokens() {
    let live_after_backend_change = |events: &Events, expected: &ChatBackend| {
        let events = events.lock();
        let changed_at = events.iter().rposition(|event| {
            matches!(event, ChatEvent::BackendChanged { backend, .. } if backend == expected)
        })?;
        events[changed_at + 1..]
            .iter()
            .rev()
            .find_map(|event| match event {
                ChatEvent::Live { live } => Some(live.clone()),
                _ => None,
            })
    };
    let mut native_reply = reply_text("native ok");
    native_reply.usage = axo_ai::Usage {
        input: 400,
        output: 20,
        total_tokens: 420,
        ..Default::default()
    };
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(native_reply)]).await;
    fixture.with_router_driver().await;
    let id = fixture.create().await;
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "first native", &events, 1).await;
    let native_tokens = events
        .lock()
        .iter()
        .rev()
        .find_map(|event| match event {
            ChatEvent::Live { live } => Some(live.stats.context_tokens),
            ChatEvent::Snapshot { state } => Some(state.live.stats.context_tokens),
            _ => None,
        })
        .unwrap_or(0);
    assert!(native_tokens > 0, "expected non-zero native context tokens");

    let driver_backend = ChatBackend::Driver {
        driver: "fake".into(),
    };
    fixture
        .service
        .run_command(
            &fixture.folder,
            &id,
            "model".into(),
            json!({"model": "fake/alpha"}),
        )
        .await
        .unwrap();
    wait_until(|| live_after_backend_change(&events, &driver_backend).is_some()).await;
    let switched = live_after_backend_change(&events, &driver_backend).unwrap();
    assert_eq!(switched.stats.context_tokens, 0);
    assert_eq!(switched.stats.context_window, 128_000);

    fixture.prompt(&id, "driver turn", &events, 2).await;
    wait_until(|| {
        events.lock().iter().rev().find_map(|event| match event {
            ChatEvent::Live { live } => Some(live.stats.context_tokens),
            ChatEvent::Snapshot { state } => Some(state.live.stats.context_tokens),
            _ => None,
        }) == Some(100)
    })
    .await;

    fixture
        .service
        .run_command(
            &fixture.folder,
            &id,
            "model".into(),
            json!({"model": "test/m"}),
        )
        .await
        .unwrap();
    wait_until(|| live_after_backend_change(&events, &ChatBackend::Native).is_some()).await;
    let back_native = live_after_backend_change(&events, &ChatBackend::Native).unwrap();
    assert!(back_native.stats.context_trigger.is_some());
    assert!(back_native.stats.context_reserve.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn accept_plan_compact_work_defers_capability_check_and_skips_when_seeded() {
    let write_draft = async |fixture: &Fixture, id: &str| {
        let held = fixture.service.live(&fixture.folder, id).await.unwrap();
        let schemes = held.session.schemes();
        let url = schemes.exact("local://draft.md").unwrap();
        let axo::schemes::Target::File { path, .. } = schemes.resolve(&url).await.unwrap() else {
            panic!("local:// is a file scheme");
        };
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "# Draft\n").unwrap();
    };

    // Case A: Native chat enters plan mode on non-compacting fake/alpha, yields a plan, and
    // CompactWork defers the capability check until Native is restored, then compacts.
    {
        let settings = json!({
            "modelRoles": {"reason": "fake/alpha"},
            "compaction": {"enabled": true, "keepRecentTokens": 0}
        });
        let fixture = Fixture::with_settings(
            vec![
                ScriptedTurn::Reply(reply_text(&"history ".repeat(1000))),
                ScriptedTurn::Reply(reply_text("seed")),
                ScriptedTurn::Reply(reply_text("short history")),
                ScriptedTurn::Reply(reply_text("short turn")),
                ScriptedTurn::Reply(reply_text("work done")),
            ],
            settings,
        )
        .await;
        let (seen, reset_calls) = fixture.with_router_driver_config(false, true).await;
        let id = fixture.create().await;
        let events = fixture.attach(&id, "a").await;
        fixture.prompt(&id, "remember history", &events, 1).await;
        fixture
            .service
            .set_mode(&fixture.folder, &id, Some("plan".into()), vec![])
            .await
            .unwrap();
        wait_until(|| {
            matches!(
                backend_changed(&events),
                Some((ChatBackend::Driver { ref driver }, _)) if driver == "fake"
            )
        })
        .await;
        fixture
            .prompt(&id, &"plan it ".repeat(500), &events, 2)
            .await;
        assert!(seen.lock().iter().any(|text| text.contains("plan it")));
        write_draft(&fixture, &id).await;
        fixture
            .service
            .accept_plan(
                &fixture.folder,
                &id,
                "review-1".into(),
                "draft.md".into(),
                axome_protocol::chat::ChatPlanThen::CompactWork,
            )
            .await
            .unwrap();
        wait_until(|| matches!(backend_changed(&events), Some((ChatBackend::Native, _)))).await;
        wait_settled(&events, 3).await;
        let log = entries(&events.lock());
        let restore_at = log
            .iter()
            .position(|entry| {
                matches!(
                    &entry.body,
                    ChatEntryBody::BackendChange {
                        from: ChatBackend::Driver { driver },
                        to: ChatBackend::Native,
                        seeded: false,
                    } if driver == "fake"
                )
            })
            .expect("restore BackendChange to Native");
        assert!(
            log[restore_at + 1..].iter().any(|entry| matches!(
                entry.body,
                ChatEntryBody::Compaction {
                    reason: Some(axome_protocol::chat::ChatCompactionReason::Manual),
                    ..
                }
            )),
            "expected Manual Compaction after restoring Native: {log:?}"
        );
        assert_eq!(reset_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    // Case B: Compacting driver enters plan mode on Native, yields a plan, and CompactWork
    // restores the driver seeded and skips redundant compaction.
    {
        let reply = reply_tool_calls(&[(
            "review-1",
            "yield",
            json!({"title": "Draft", "file": "local://draft.md", "saveAs": "draft.md"}),
        )]);
        let fixture = Fixture::with_settings(
            vec![ScriptedTurn::Reply(reply)],
            json!({"modelRoles": {"reason": "test/m"}}),
        )
        .await;
        let (seen, reset_calls) = fixture.with_router_driver_config(true, false).await;
        let id = fixture
            .service
            .create(
                &fixture.folder,
                "fake/alpha".into(),
                ChatThinking::Off,
                ChatServiceTier::Standard,
            )
            .await
            .unwrap();
        let events = fixture.attach(&id, "a").await;
        fixture
            .service
            .set_mode(&fixture.folder, &id, Some("plan".into()), vec![])
            .await
            .unwrap();
        wait_until(|| matches!(backend_changed(&events), Some((ChatBackend::Native, _)))).await;
        fixture.prompt(&id, "plan it", &events, 1).await;
        write_draft(&fixture, &id).await;
        let path = fixture
            .service
            .accept_plan(
                &fixture.folder,
                &id,
                "review-1".into(),
                "draft.md".into(),
                axome_protocol::chat::ChatPlanThen::CompactWork,
            )
            .await
            .unwrap();
        wait_until(|| {
            matches!(
                backend_changed(&events),
                Some((ChatBackend::Driver { ref driver }, _)) if driver == "fake"
            )
        })
        .await;
        wait_until(|| seen.lock().iter().any(|text| text.contains(&path))).await;
        wait_settled(&events, 2).await;
        let log = entries(&events.lock());
        assert!(
            log.iter().any(|entry| matches!(
                &entry.body,
                ChatEntryBody::BackendChange {
                    from: ChatBackend::Native,
                    to: ChatBackend::Driver { driver },
                    seeded: true,
                } if driver == "fake"
            )),
            "expected seeded BackendChange back to fake: {log:?}"
        );
        assert!(
            !log.iter().any(|entry| matches!(
                entry.body,
                ChatEntryBody::Compaction {
                    reason: Some(axome_protocol::chat::ChatCompactionReason::Manual),
                    ..
                }
            )),
            "expected no Manual Compaction when seeded: {log:?}"
        );
        assert_eq!(reset_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bundled_ui_mockup_skill_resolves_on_closed_session() {
    let fixture = Fixture::new(vec![ScriptedTurn::Reply(reply_text("done"))]).await;
    let id = fixture
        .service
        .create(
            &fixture.folder,
            "test/m".into(),
            ChatThinking::Off,
            ChatServiceTier::Standard,
        )
        .await
        .unwrap();
    let events = fixture.attach(&id, "a").await;
    fixture.prompt(&id, "hi", &events, 1).await;
    // Close the live session so `resolve_link` takes the `SessionTarget::Closed` path.
    let live = fixture.service.sessions.lock().remove(&id);
    if let Some(live) = live {
        live.abort_relay();
        live.release().await;
    }

    let target = fixture
        .service
        .resolve_link(&fixture.folder, &id, "skill://ui-mockup".into())
        .await
        .expect("bundled skill link should resolve on a closed session");
    match target {
        ChatLinkTarget::File {
            path,
            is_dir,
            read_only,
        } => {
            assert!(!is_dir);
            assert!(read_only);
            assert!(path.ends_with("skills/ui-mockup/SKILL.md"), "{path}");
        }
        other => panic!("expected File target for skill://ui-mockup, got {other:?}"),
    }
}

#[test]
fn chat_artifact_approve_and_decline_reject_closed_session_without_reopening() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = std::env::temp_dir().join(format!("axome-artifact-closed-{}", uuid::Uuid::new_v4()));
    let folder = dir.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let dirs = crate::HostDirs::under(&dir);
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(
        dirs.models_path(),
        json!({"providers": {"test": {
            "api": "openai-completions",
            "baseUrl": "http://127.0.0.1:9/v1",
            "models": [{"id": "m", "input": ["text"]}]
        }}})
        .to_string(),
    )
    .unwrap();
    let host = crate::Host::new(
        crate::HostOptions::new(dirs, "test.db"),
        Arc::new(|_| Ok(())),
    )
    .unwrap();
    {
        let _entered = runtime.enter();
        host.axo.bind_runtime();
    }
    let folder_str = folder.to_string_lossy().into_owned();
    let session_id = host
        .chat_create(
            folder_str.clone(),
            "test/m".into(),
            ChatThinking::Off,
            ChatServiceTier::Standard,
        )
        .unwrap();
    assert_eq!(host.axo.loaded(), 1);
    host.chat_close(folder_str.clone(), session_id.clone())
        .unwrap();
    assert_eq!(host.axo.loaded(), 0);

    let approve_err = host
        .chat_artifact_approve(
            folder_str.clone(),
            session_id.clone(),
            "c1".into(),
            axome_protocol::share::ArtifactApproveInput {
                custom_slug: None,
                expiry: axome_protocol::share::ArtifactExpiry::Days30,
                password: None,
                auto_approve: false,
            },
        )
        .unwrap_err();
    assert!(
        matches!(approve_err, crate::errors::ApiError::NotFound(_)),
        "got {approve_err:?}"
    );
    assert_eq!(host.axo.loaded(), 0);

    let decline_err = host
        .chat_artifact_decline(folder_str, session_id, "c1".into(), None)
        .unwrap_err();
    assert!(
        matches!(decline_err, crate::errors::ApiError::NotFound(_)),
        "got {decline_err:?}"
    );
    assert_eq!(host.axo.loaded(), 0);

    host.axo.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
