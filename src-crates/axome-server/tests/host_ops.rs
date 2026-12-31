//! Host operations run in scratch HOME child processes before constructing a runtime.
use crate::support;

use anyhow::Result;
use axome_client::{Client, ClientError};
use axome_protocol::{
    folder::PathRootKind,
    rpc::WireError,
    settings::{
        EffectiveSettings, NixSettings, ThemeFile, ThemeMode, ThemePalette, TypographySettings,
        WindowSettings,
    },
};
use std::{fs, path::Path};
use support::{next_global_settings_event, next_host_event, open_events, Daemon};

const KEY: &str = "test:opaque";

fn path_string(path: &Path) -> String {
    path.to_str().expect("scratch path is UTF-8").to_owned()
}

fn assert_wire_error<T: std::fmt::Debug>(result: Result<T, ClientError>, expected: &str) {
    let error = result.expect_err("request must fail");
    assert!(
        matches!(
            (&error, expected),
            (
                ClientError::Wire(WireError::Unauthorized { .. }),
                "unauthorized"
            ) | (ClientError::Wire(WireError::Database { .. }), "database")
                | (
                    ClientError::Wire(WireError::InvalidArgument { .. }),
                    "invalid_argument"
                )
                | (ClientError::Wire(WireError::NotFound { .. }), "not_found")
                | (
                    ClientError::Wire(WireError::FolderMissing { .. }),
                    "folder_missing"
                )
        ),
        "unexpected {expected} error: {error:?}"
    );
}

async fn kv(daemon: Daemon) -> Result<Daemon> {
    let unpaired = daemon.client().await?;
    assert_wire_error(unpaired.app_state_get(KEY.to_owned()).await, "unauthorized");
    unpaired.close();

    let client = daemon.paired_client().await?;
    assert_eq!(client.app_state_get(KEY.to_owned()).await?, None);
    client
        .app_state_put(KEY.to_owned(), "{  \"values\": [1]  }".to_owned())
        .await?;
    assert_eq!(
        client.app_state_get(KEY.to_owned()).await?.as_deref(),
        Some("{  \"values\": [1]  }")
    );
    let latest = "{\n  \"values\": [2],\n  \"mark\": \"latest\"\n}";
    client
        .app_state_put(KEY.to_owned(), latest.to_owned())
        .await?;
    client.close();
    let client = daemon.paired_client().await?;
    assert_eq!(
        client.app_state_get(KEY.to_owned()).await?.as_deref(),
        Some(latest)
    );
    client.close();
    let daemon = daemon.restart().await?;
    let client = daemon.paired_client().await?;
    assert_eq!(
        client.app_state_get(KEY.to_owned()).await?.as_deref(),
        Some(latest)
    );
    let other = Daemon::start(None).await?;
    let other_client = other.paired_client().await?;
    assert_eq!(other_client.app_state_get(KEY.to_owned()).await?, None);
    other_client.close();
    other.handle.shutdown().await;
    client.close();
    Ok(daemon)
}

async fn shortcuts(client: &Client, daemon: &Daemon) -> Result<()> {
    let missing = client.shortcuts_get_global().await?;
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
    let loaded = client.shortcuts_get_global().await?;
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
    let set = client.shortcuts_set_global(value.clone()).await?;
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
    assert_eq!(client.shortcuts_get_global().await?.value, value);
    assert!(matches!(
        client.shortcuts_set_global(serde_json::json!([])).await,
        Err(ClientError::Wire(WireError::InvalidArgument { .. }))
    ));
    assert_eq!(fs::read_to_string(&path)?, on_disk);
    assert_eq!(client.shortcuts_get_global().await?.value, value);
    Ok(())
}

async fn integration_catalog(client: &Client) -> Result<()> {
    let catalog = client.integrations_get_catalog().await?;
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

async fn folder_root(client: &Client, home: &Path) -> Result<()> {
    let root = client.folder_path_root(path_string(home)).await?;
    assert!(matches!(root.kind, PathRootKind::Home));
    assert_eq!(root.path, path_string(&fs::canonicalize(home)?));
    assert_wire_error(
        client
            .folder_path_root(path_string(&home.join("missing-folder")))
            .await,
        "folder_missing",
    );
    Ok(())
}

#[test]
fn host_operations_over_paired_quic() -> Result<()> {
    let Some(home) = support::test_support::isolated("host_ops::host_operations_over_paired_quic")
    else {
        return Ok(());
    };
    let working_directory = home.join("host-working-directory");
    fs::create_dir(&working_directory)?;
    std::env::set_current_dir(&working_directory)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let daemon = kv(Daemon::start(None).await?).await?;
        let client = daemon.paired_client().await?;
        let actual_home = client.folder_home().await?;
        let actual_working_directory = client.folder_working_directory().await?;
        assert_eq!(actual_home, path_string(&fs::canonicalize(&home)?));
        assert_eq!(
            actual_working_directory,
            path_string(&fs::canonicalize(&working_directory)?)
        );
        assert_ne!(actual_working_directory, actual_home);
        shortcuts(&client, &daemon).await?;
        integration_catalog(&client).await?;
        folder_root(&client, home.as_path()).await?;
        client.close();
        daemon.handle.shutdown().await;
        Ok(())
    })
}

#[test]
fn daemon_persists_presentation_sections() -> Result<()> {
    if support::test_support::isolated("host_ops::daemon_persists_presentation_sections").is_none()
    {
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

    let missing = client.settings_get_effective(None).await?;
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

    let mut events = open_events(&client).await?;
    client
        .settings_set_nix(NixSettings {
            eval_timeout_secs: 41,
        })
        .await?;
    let generation = next_global_settings_event(&mut events, 0).await?;

    let window = WindowSettings {
        theme: ThemeMode::Dark,
        background: "rain-ripples.html".to_owned(),
        background_opacity: 75,
        show_subscriptions_applet: false,
        subscriptions_warn_at: Some(90),
        subscriptions_pinned_limits: std::collections::BTreeMap::from([(
            String::new(),
            axome_protocol::settings::PinnedUsageLimit {
                provider_id: "anthropic-auth".to_owned(),
                limit_id: "5h".to_owned(),
            },
        )]),
    };
    let set_window = client.settings_set_window(window.clone()).await?;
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
    let set_typography = client.settings_set_typography(typography.clone()).await?;
    assert_eq!(set_typography, typography);
    let generation = next_global_settings_event(&mut events, generation).await?;
    assert_eq!(daemon_effective(&client).await?.typography, typography);
    assert_eq!(
        disk_settings(&path)?["typography"],
        serde_json::to_value(&typography)?
    );

    let nix = NixSettings {
        eval_timeout_secs: 57,
    };
    assert_eq!(client.settings_set_nix(nix.clone()).await?, nix);
    next_global_settings_event(&mut events, generation).await?;

    let effective = daemon_effective(&client).await?;
    assert_eq!(effective.window, window);
    assert_eq!(effective.nix.eval_timeout_secs, 57);
    assert!(!effective.explorer.compact_folders);
    let disk = disk_settings(&path)?;
    assert_eq!(disk["window"], serde_json::to_value(&window)?);
    assert_eq!(disk["nix"]["evalTimeoutSecs"], 57);

    client.close();
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn theme_file_round_trips_and_respects_read_only() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let client = daemon.paired_client().await?;
    let path = daemon.config.path().join("theme.jsonc");

    let initial = client.theme_get_global().await?;
    assert!(!initial.loaded);
    assert!(!initial.read_only);
    assert_eq!(initial.theme, ThemeFile::default());

    let mut events = open_events(&client).await?;
    let updated = ThemeFile {
        light: ThemePalette {
            background: "#EBE4E1".to_owned(),
            foreground: "#170C04".to_owned(),
            accent: "#784000".to_owned(),
        },
        dark: ThemePalette {
            background: "#0E0501".to_owned(),
            foreground: "#E2CABA".to_owned(),
            accent: "#EBA563".to_owned(),
        },
    };
    let saved = client.theme_set_global(updated).await?;
    assert!(saved.loaded);
    assert!(!saved.read_only);
    assert_eq!(saved.theme.light.background, "#ebe4e1");
    assert_eq!(saved.theme.dark.accent, "#eba563");

    // Wait for ThemeChanged event with bounded timeout.
    let event_payload = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let axome_protocol::rpc::HostEventWire::ThemeChanged(payload) =
                next_host_event(&mut events).await?
            {
                return Ok::<_, anyhow::Error>(payload);
            }
        }
    })
    .await??;
    assert_eq!(event_payload, saved);

    // Drain any debounced filesystem event from our write, then confirm reading
    // a writable theme.jsonc does NOT emit a spurious ThemeChanged loop.
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    while tokio::time::timeout(
        std::time::Duration::from_millis(40),
        next_host_event(&mut events),
    )
    .await
    .is_ok()
    {}
    let reread = client.theme_get_global().await?;
    assert!(!reread.read_only);
    let spurious = tokio::time::timeout(
        std::time::Duration::from_millis(180),
        next_host_event(&mut events),
    )
    .await;
    assert!(
        spurious.is_err(),
        "theme_get_global must not trigger ThemeChanged: {spurious:?}"
    );

    // External read-only file (simulating a Nix store symlink target) surfaces read_only
    // and rejects writes cleanly.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&path)?.permissions();
        perms.set_mode(0o444);
        fs::set_permissions(&path, perms)?;

        let ro = client.theme_get_global().await?;
        assert!(ro.loaded);
        assert!(ro.read_only);
        assert!(client.theme_set_global(ThemeFile::default()).await.is_err());

        let mut perms = fs::metadata(&path)?.permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&path, perms)?;
    }

    client.close();
    daemon.handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn backgrounds_list_read_and_watch_events() -> Result<()> {
    let daemon = Daemon::start(None).await?;
    let client = daemon.paired_client().await?;

    let initial = client.backgrounds_list().await?;
    assert!(initial.is_empty());

    let ensured = client.backgrounds_ensure_dir().await?;
    let bg_dir = std::path::PathBuf::from(&ensured.path);
    assert!(bg_dir.is_dir());

    let mut events = open_events(&client).await?;
    let html = "<!doctype html><html><head><title>Rain Ripples</title></head><body></body></html>";
    fs::write(bg_dir.join("rain-ripples.html"), html)?;
    fs::write(bg_dir.join(".hidden.html"), "<html></html>")?;
    fs::write(bg_dir.join("notes.txt"), "ignore me")?;

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let axome_protocol::rpc::HostEventWire::BackgroundsChanged(()) =
                next_host_event(&mut events).await?
            {
                return Ok::<_, anyhow::Error>(());
            }
        }
    })
    .await??;

    let listed = client.backgrounds_list().await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "rain-ripples.html");
    assert_eq!(listed[0].name, "Rain Ripples");
    assert!(!listed[0].version.is_empty());

    let content = client
        .backgrounds_read("rain-ripples.html".to_owned())
        .await?;
    assert_eq!(content.id, "rain-ripples.html");
    assert_eq!(content.html, html);

    assert!(client
        .backgrounds_read("../settings.jsonc".to_owned())
        .await
        .is_err());

    client.close();
    daemon.handle.shutdown().await;
    Ok(())
}

fn disk_settings(path: &Path) -> Result<serde_json::Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

async fn daemon_effective(client: &Client) -> Result<EffectiveSettings> {
    Ok(client.settings_get_effective(None).await?.settings)
}
