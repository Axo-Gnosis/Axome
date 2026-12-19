//! Host operations run in scratch HOME child processes before constructing a runtime.
use crate::support;

use anyhow::{Context, Result};
use axome_client::{RemoteClient, RemoteError};
use axome_core::services::{app_state_kv::AppStateKvService, db::DatabaseService};
use axome_protocol::{
    folder::{PathRootKind, SavedProject},
    rpc::{HostEventWire, Open, Reply, Request, WireError},
    settings::{
        EffectiveSettings, ExternalFileOpenMode, ExternalFolderOpenMode, NixSettings,
        SettingsLayerKind, TypographySettings, WindowSettings,
    },
};
use std::{fs, path::Path, time::Duration};
use support::{next_host_event, Daemon};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);
const KEY: &str = "test:opaque";

fn path_string(path: &Path) -> String {
    path.to_str().expect("scratch path is UTF-8").to_owned()
}

fn assert_wire_error<T: std::fmt::Debug>(result: Result<T, RemoteError>, expected: &str) {
    let error = result.expect_err("request must fail");
    assert!(
        matches!(
            (&error, expected),
            (
                RemoteError::Wire(WireError::Unauthorized { .. }),
                "unauthorized"
            ) | (RemoteError::Wire(WireError::Database { .. }), "database")
                | (
                    RemoteError::Wire(WireError::InvalidArgument { .. }),
                    "invalid_argument"
                )
                | (RemoteError::Wire(WireError::NotFound { .. }), "not_found")
        ),
        "unexpected {expected} error: {error:?}"
    );
}

async fn assert_projects_event(
    recv: &mut quinn::RecvStream,
    expected: &[SavedProject],
) -> Result<()> {
    timeout(WAIT, async {
        loop {
            if let HostEventWire::ProjectsChanged { projects } = next_host_event(recv).await? {
                assert_eq!(projects, expected, "event must carry the committed catalog");
                return Ok::<(), anyhow::Error>(());
            }
        }
    })
    .await
    .context("missing projects-changed event")??;
    Ok(())
}

async fn kv_and_projects(daemon: Daemon) -> Result<Daemon> {
    let unpaired = daemon.client().await?;
    assert_wire_error(
        unpaired
            .call_as(
                None,
                &Request::AppStateGet {
                    key: (KEY).to_owned(),
                },
                Reply::app_state_get,
            )
            .await,
        "unauthorized",
    );
    unpaired.close();

    let client = daemon.paired_client().await?;
    assert_eq!(
        client
            .call_as(
                None,
                &Request::AppStateGet {
                    key: KEY.to_owned()
                },
                Reply::app_state_get
            )
            .await?,
        None
    );
    client
        .call_as(
            None,
            &Request::AppStatePut {
                key: (KEY).to_owned(),
                value_json: ("{  \"values\": [1]  }").to_owned(),
            },
            Reply::app_state_put,
        )
        .await?;
    assert_eq!(
        client
            .call_as(
                None,
                &Request::AppStateGet {
                    key: KEY.to_owned()
                },
                Reply::app_state_get
            )
            .await?
            .as_deref(),
        Some("{  \"values\": [1]  }")
    );
    let latest = "{\n  \"values\": [2],\n  \"mark\": \"latest\"\n}";
    client
        .call_as(
            None,
            &Request::AppStatePut {
                key: (KEY).to_owned(),
                value_json: (latest).to_owned(),
            },
            Reply::app_state_put,
        )
        .await?;
    client.close();
    let client = daemon.paired_client().await?;
    assert_eq!(
        client
            .call_as(
                None,
                &Request::AppStateGet {
                    key: KEY.to_owned()
                },
                Reply::app_state_get
            )
            .await?
            .as_deref(),
        Some(latest)
    );
    client.close();
    let daemon = daemon.restart().await?;
    let client = daemon.paired_client().await?;
    assert_eq!(
        client
            .call_as(
                None,
                &Request::AppStateGet {
                    key: KEY.to_owned()
                },
                Reply::app_state_get
            )
            .await?
            .as_deref(),
        Some(latest)
    );
    let other = Daemon::start(None).await?;
    let other_client = other.paired_client().await?;
    assert_eq!(
        other_client
            .call_as(
                None,
                &Request::AppStateGet {
                    key: KEY.to_owned()
                },
                Reply::app_state_get
            )
            .await?,
        None
    );
    other_client.close();
    other.handle.shutdown().await;
    client
        .call_as(
            None,
            &Request::AppStateDelete {
                key: (KEY).to_owned(),
            },
            Reply::app_state_delete,
        )
        .await?;
    client
        .call_as(
            None,
            &Request::AppStateDelete {
                key: (KEY).to_owned(),
            },
            Reply::app_state_delete,
        )
        .await?;
    assert_eq!(
        client
            .call_as(
                None,
                &Request::AppStateGet {
                    key: KEY.to_owned()
                },
                Reply::app_state_get
            )
            .await?,
        None
    );

    let get_catalog_state = Request::AppStateGet {
        key: "saved_projects".into(),
    };
    assert!(client
        .call_as(None, &Request::ProjectsList {}, Reply::projects_list)
        .await?
        .is_empty());
    assert_eq!(
        client
            .call_as(None, &get_catalog_state, Reply::app_state_get)
            .await?,
        None
    );

    let local = daemon.data.path().join("catalog-project");
    fs::create_dir(&local)?;
    let added = client
        .call_as(
            None,
            &Request::ProjectAdd {
                path: path_string(&local.join(".")),
            },
            Reply::project_add,
        )
        .await?;
    assert_eq!(added[0].path, path_string(&local.canonicalize()?));
    assert_eq!(added[0].added_at, added[0].last_opened_at);
    let path = added[0].path.clone();
    let original_state = client
        .call_as(None, &get_catalog_state, Reply::app_state_get)
        .await?;
    for request in [
        Request::AppStatePut {
            key: "saved_projects".into(),
            value_json: "[]".into(),
        },
        Request::AppStateDelete {
            key: "saved_projects".into(),
        },
    ] {
        assert_wire_error(client.call(None, &request).await, "invalid_argument");
        assert_eq!(
            client
                .call_as(None, &Request::ProjectsList {}, Reply::projects_list)
                .await?,
            added,
        );
        assert_eq!(
            client
                .call_as(None, &get_catalog_state, Reply::app_state_get)
                .await?,
            original_state
        );
    }
    assert_eq!(
        client
            .call_as(
                None,
                &Request::ProjectAdd { path: path.clone() },
                Reply::project_add
            )
            .await?,
        added
    );
    let touched = client
        .call_as(
            None,
            &Request::ProjectTouch { path: path.clone() },
            Reply::project_touch,
        )
        .await?;
    assert_eq!(touched.len(), 1);
    assert_eq!(touched[0].added_at, added[0].added_at);
    assert!(touched[0].last_opened_at >= added[0].last_opened_at);
    assert_wire_error(
        client
            .call(
                None,
                &Request::ProjectTouch {
                    path: "axome:///bad".into(),
                },
            )
            .await,
        "invalid_argument",
    );

    for n in 0..13 {
        let entry = format!("scratch-{n}"); // Retained verbatim even if the local folder does not exist.
        let touched = client
            .call_as(
                None,
                &Request::ProjectTouch {
                    path: entry.clone(),
                },
                Reply::project_touch,
            )
            .await?;
        assert_eq!(touched.last().unwrap().path, entry);
        assert_eq!(
            touched.last().unwrap().added_at,
            touched.last().unwrap().last_opened_at
        );
    }
    let listed = client
        .call_as(None, &Request::ProjectsList {}, Reply::projects_list)
        .await?;
    assert_eq!(
        listed.len(),
        14,
        "Recent display limits must not truncate storage"
    );

    let second = daemon.paired_client().await?;
    let (_first_send, mut first_events) = client.open_stream(None, Open::Events).await?;
    let (_second_send, mut second_events) = second.open_stream(None, Open::Events).await?;
    settings_barrier(&client, &mut first_events, Some(&mut second_events)).await?;
    let entry = "axome://remote//opaque/%2F";
    let touched = client
        .call_as(
            None,
            &Request::ProjectTouch { path: entry.into() },
            Reply::project_touch,
        )
        .await?;
    assert_eq!(touched.last().unwrap().path, entry);
    assert_eq!(touched[..listed.len()], listed);
    assert_projects_event(&mut first_events, &touched).await?;
    assert_projects_event(&mut second_events, &touched).await?;
    let removed = client
        .call_as(
            None,
            &Request::ProjectRemove { path: entry.into() },
            Reply::project_remove,
        )
        .await?;
    assert_eq!(removed, listed);
    assert_projects_event(&mut first_events, &removed).await?;
    assert_projects_event(&mut second_events, &removed).await?;

    // Bypass the public API to simulate corrupt storage in the scratch database.
    let db = DatabaseService::new(daemon.data.path().join("server.db"))?;
    let malformed = "not json [";
    AppStateKvService::put(db.write().conn(), "saved_projects", malformed)
        .map_err(anyhow::Error::msg)?;
    for request in [
        Request::ProjectsList {},
        Request::ProjectAdd { path: path.clone() },
        Request::ProjectTouch { path: path.clone() },
        Request::ProjectRemove { path },
    ] {
        assert_wire_error(client.call(None, &request).await, "database");
    }
    assert_eq!(
        client
            .call_as(None, &get_catalog_state, Reply::app_state_get)
            .await?
            .as_deref(),
        Some(malformed)
    );
    second.close();
    client.close();
    Ok(daemon)
}

async fn shortcuts(client: &RemoteClient, daemon: &Daemon) -> Result<()> {
    let missing = client
        .call_as(
            None,
            &Request::ShortcutsGetGlobal {},
            Reply::shortcuts_get_global,
        )
        .await?;
    let path = daemon.config.path().join("shortcuts.jsonc");
    assert_eq!(missing.path, path_string(&path));
    assert!(!missing.loaded);
    assert_eq!(missing.value, serde_json::json!({}));
    assert!(!path.exists());

    let created = client.shortcuts_create_global_file().await?;
    assert_eq!(created.path, path_string(&path));
    let template = fs::read_to_string(&path)?;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&template)?,
        serde_json::json!({"version":1,"bindings":[],"unboundCommands":[]})
    );
    let loaded = client
        .call_as(
            None,
            &Request::ShortcutsGetGlobal {},
            Reply::shortcuts_get_global,
        )
        .await?;
    assert!(loaded.loaded);
    assert_eq!(
        loaded.value,
        serde_json::from_str::<serde_json::Value>(&template)?
    );
    assert_eq!(
        client.shortcuts_create_global_file().await?.path,
        path_string(&path)
    );
    assert_eq!(fs::read_to_string(&path)?, template);

    let value = serde_json::json!({"version":1,"bindings":[{"command":"toggle-command-palette","key":"Ctrl+P"}],"unboundCommands":[]});
    let set = client
        .call_as(
            None,
            &Request::ShortcutsSetGlobal {
                value: value.clone(),
            },
            Reply::shortcuts_set_global,
        )
        .await?;
    assert_eq!(set.path, path_string(&path));
    assert!(set.loaded);
    assert_eq!(set.value, value);
    let on_disk = fs::read_to_string(&path)?;
    assert_eq!(
        on_disk,
        format!("{}\n", serde_json::to_string_pretty(&value)?)
    );
    assert_eq!(
        client.shortcuts_create_global_file().await?.path,
        path_string(&path)
    );
    assert_eq!(
        fs::read_to_string(&path)?,
        on_disk,
        "create must preserve custom bindings"
    );
    assert_eq!(
        client
            .call_as(
                None,
                &Request::ShortcutsGetGlobal {},
                Reply::shortcuts_get_global
            )
            .await?
            .value,
        value
    );
    assert!(matches!(
        client
            .call_as(
                None,
                &Request::ShortcutsSetGlobal {
                    value: serde_json::json!([])
                },
                Reply::shortcuts_set_global
            )
            .await,
        Err(RemoteError::Wire(WireError::InvalidArgument { .. }))
    ));
    assert_eq!(fs::read_to_string(&path)?, on_disk);
    assert_eq!(
        client
            .call_as(
                None,
                &Request::ShortcutsGetGlobal {},
                Reply::shortcuts_get_global
            )
            .await?
            .value,
        value
    );
    Ok(())
}

async fn integration_catalog(client: &RemoteClient) -> Result<()> {
    let catalog = client
        .call_as(
            None,
            &Request::IntegrationsGetCatalog {},
            Reply::integrations_get_catalog,
        )
        .await?;
    assert!(catalog
        .runtime
        .languages
        .iter()
        .any(|language| language.id == "nix"));
    assert!(catalog.settings.pages.iter().any(|page| page
        .server_definition_ids
        .iter()
        .any(|id| id == "dev.axome.nix::nil")));
    Ok(())
}

async fn activity_and_root(client: &RemoteClient, home: &Path) -> Result<()> {
    let project = home.join("project");
    fs::create_dir(&project)?;
    assert!(client
        .call_as(None, &Request::ActivityMapGet {}, Reply::activity_map_get)
        .await?
        .is_empty());

    let root = client
        .call_as(
            None,
            &Request::FolderPathRoot {
                path: path_string(home),
            },
            Reply::folder_path_root,
        )
        .await?;
    assert!(matches!(root.kind, PathRootKind::Home));
    assert_eq!(root.path, path_string(&fs::canonicalize(home)?));
    assert_wire_error(
        client
            .call_as(
                None,
                &Request::FolderPathRoot {
                    path: path_string(&home.join("missing-folder")),
                },
                Reply::folder_path_root,
            )
            .await,
        "not_found",
    );
    Ok(())
}

#[test]
fn host_operations_over_paired_quic() -> Result<()> {
    if !support::test_support::isolated("host_ops::host_operations_over_paired_quic") {
        return Ok(());
    }
    let home = std::path::PathBuf::from(std::env::var_os("HOME").context("missing HOME")?);
    let working_directory = home.join("host-working-directory");
    fs::create_dir(&working_directory)?;
    std::env::set_current_dir(&working_directory)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let daemon = kv_and_projects(Daemon::start(None).await?).await?;
        let client = daemon.paired_client().await?;
        let actual_home = client
            .call_as(None, &Request::FolderHome {}, Reply::folder_home)
            .await?;
        let actual_working_directory = client
            .call_as(
                None,
                &Request::FolderWorkingDirectory {},
                Reply::folder_working_directory,
            )
            .await?;
        assert_eq!(actual_home, path_string(&fs::canonicalize(&home)?));
        assert_eq!(
            actual_working_directory,
            path_string(&fs::canonicalize(&working_directory)?)
        );
        assert_ne!(actual_working_directory, actual_home);
        shortcuts(&client, &daemon).await?;
        integration_catalog(&client).await?;
        activity_and_root(&client, home.as_path()).await?;
        client.close();
        daemon.handle.shutdown().await;
        Ok(())
    })
}

#[test]
fn session_index_over_quic() -> Result<()> {
    if !support::test_support::isolated("host_ops::session_index_over_quic") {
        return Ok(());
    }
    let home = std::path::PathBuf::from(std::env::var_os("HOME").context("missing HOME")?);
    let project = home.join("project");
    support::init_repo(&project)?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let daemon = Daemon::start(None).await?;
            let client = daemon.paired_client().await?;
            let folder = client
                .call_as(
                    None,
                    &Request::FolderResolve {
                        path: path_string(&project),
                    },
                    Reply::folder_resolve,
                )
                .await?;
            client
                .call_as(
                    None,
                    &Request::FolderClaim {
                        folder_path: folder.path.clone(),
                    },
                    Reply::folder_claim,
                )
                .await?;
            let (_events_send, mut events) = client.open_stream(None, Open::Events).await?;
            settings_barrier(&client, &mut events, None).await?;
            client
                .call_as(
                    None,
                    &Request::SessionIndexRefresh {
                        folder_path: folder.path.clone(),
                    },
                    Reply::session_index_refresh,
                )
                .await?;
            let snapshot = timeout(WAIT, async {
                loop {
                    if let HostEventWire::SessionsChanged(path) =
                        next_host_event(&mut events).await?
                    {
                        if path != folder.path {
                            continue;
                        }
                        let snapshot = client
                            .call_as(
                                None,
                                &Request::SessionIndexGet {
                                    folder_path: folder.path.clone(),
                                },
                                Reply::session_index_get,
                            )
                            .await?;
                        if !snapshot.refreshing {
                            return Ok::<_, anyhow::Error>(snapshot);
                        }
                    }
                }
            })
            .await
            .context("missing session index refresh completion after sessions-changed event")??;
            assert!(snapshot.last_refreshed_at.is_some(), "{snapshot:?}");
            assert_eq!(snapshot.error, None);
            assert!(snapshot.sessions.is_empty());
            client.close();
            daemon.handle.shutdown().await;
            Ok(())
        })
}

#[test]
fn daemon_persists_presentation_sections() -> Result<()> {
    if !support::test_support::isolated("host_ops::daemon_persists_presentation_sections") {
        return Ok(());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(settings_scenarios())
}

async fn settings_scenarios() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let client = daemon.paired_client().await?;
    let path = daemon.config.path().join("settings.jsonc");
    assert!(!path.exists(), "scratch global file must start absent");

    let missing = client
        .call_as(
            None,
            &Request::SettingsGetEffective { folder_path: None },
            Reply::settings_get_effective,
        )
        .await?;
    assert!(missing.settings.window.show_subscriptions_applet);
    assert!(missing.diagnostics.is_empty());
    assert!(!path.exists(), "reading a missing layer must not create it");

    let created = client.settings_create_global_file().await?;
    assert_eq!(Path::new(&created.path), path);
    assert_eq!(fs::read_to_string(&path)?, "{\n}\n");
    let existing = "{\n  \"explorer\": { \"compactFolders\": false }\n}\n";
    fs::write(&path, existing)?;
    assert_eq!(
        client.settings_create_global_file().await?.path,
        created.path
    );
    assert_eq!(fs::read_to_string(&path)?, existing);
    assert!(!daemon_effective(&client).await?.explorer.compact_folders);

    let (_events_send, mut events) = client.open_stream(None, Open::Events).await?;
    let generation = settings_barrier(&client, &mut events, None).await?;

    let window = WindowSettings {
        theme: "test-theme".to_owned(),
        external_folder_open_mode: ExternalFolderOpenMode::FocusedWindow,
        external_file_open_mode: ExternalFileOpenMode::NewWindow,
        home_folder: Some("/tmp/home-folder".to_owned()),
        show_subscriptions_applet: false,
        subscriptions_warn_at: Some(90),
    };
    let set_window = client
        .call_as(
            None,
            &Request::SettingsSetWindow {
                settings: window.clone(),
            },
            Reply::settings_set_window,
        )
        .await?;
    assert_eq!(set_window, window);
    let generation = next_global_settings_event(&mut events, generation).await?;
    assert_eq!(daemon_effective(&client).await?.window, window);
    assert_eq!(
        disk_settings(&path)?["window"],
        serde_json::to_value(&window)?
    );

    let typography = TypographySettings {
        ui_font_family: "Atkinson Hyperlegible".to_owned(),
        code_font_family: "Iosevka".to_owned(),
        code_font_size: 17,
        terminal_font_family: Some("JetBrains Mono".to_owned()),
        terminal_font_size: None,
    };
    let set_typography = client
        .call_as(
            None,
            &Request::SettingsSetTypography {
                settings: typography.clone(),
            },
            Reply::settings_set_typography,
        )
        .await?;
    assert_eq!(set_typography, typography);
    next_global_settings_event(&mut events, generation).await?;
    assert_eq!(daemon_effective(&client).await?.typography, typography);
    assert_eq!(
        disk_settings(&path)?["typography"],
        serde_json::to_value(&typography)?
    );

    let effective = daemon_effective(&client).await?;
    assert_eq!(effective.window, window);
    assert_eq!(effective.nix.eval_timeout_secs, 41);
    assert!(!effective.explorer.compact_folders);
    let disk = disk_settings(&path)?;
    assert_eq!(disk["window"], serde_json::to_value(&window)?);
    assert_eq!(disk["nix"]["evalTimeoutSecs"], 41);

    client.close();
    daemon.handle.shutdown().await;
    Ok(())
}

fn disk_settings(path: &Path) -> Result<serde_json::Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

async fn next_global_settings_event(recv: &mut quinn::RecvStream, after: u64) -> Result<u64> {
    timeout(Duration::from_secs(5), async {
        loop {
            if let HostEventWire::SettingsChanged(event) = next_host_event(recv).await? {
                if event.layer == SettingsLayerKind::Global && event.generation > after {
                    assert_eq!(event.folder_path, None);
                    assert!(event.diagnostics.is_empty());
                    return Ok::<u64, anyhow::Error>(event.generation);
                }
            }
        }
    })
    .await
    .context("no global settings event after update")?
}

async fn daemon_effective(client: &RemoteClient) -> Result<EffectiveSettings> {
    Ok(client
        .call_as(
            None,
            &Request::SettingsGetEffective { folder_path: None },
            Reply::settings_get_effective,
        )
        .await?
        .settings)
}

pub(crate) async fn settings_barrier(
    client: &RemoteClient,
    first: &mut quinn::RecvStream,
    second: Option<&mut quinn::RecvStream>,
) -> Result<u64> {
    timeout(WAIT, async {
        // Never cancel a partial frame read between readiness updates.
        let first = next_global_settings_event(first, 0);
        let second = async {
            match second {
                Some(recv) => next_global_settings_event(recv, 0).await,
                None => Ok(0),
            }
        };
        tokio::pin!(first, second);
        let mut observed = [false, false];
        let mut generation = 0;
        let mut attempts = tokio::time::interval(Duration::from_millis(100));
        while !observed.iter().all(|ready| *ready) {
            tokio::select! {
                result = &mut first, if !observed[0] => {
                    generation = generation.max(result?);
                    observed[0] = true;
                }
                result = &mut second, if !observed[1] => {
                    generation = generation.max(result?);
                    observed[1] = true;
                }
                _ = attempts.tick() => {
                    let settings = NixSettings { eval_timeout_secs: 41 };
                    let ready = client.call_as(None, &Request::SettingsSetNix {
                        settings: settings.clone(),
                    }, Reply::settings_set_nix).await?;
                    assert_eq!(ready, settings);
                }
            }
        }
        Ok::<u64, anyhow::Error>(generation)
    })
    .await
    .context("event streams did not become ready")?
}
