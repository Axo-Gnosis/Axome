//! Pairing links and grant transitions. A join stores its grant only in the
//! coordinator roster; a direct pairing uses authorized_keys.
use crate::{
    auth,
    context::{on_host, ServerContext},
    coordinator,
    session::{unauthorized, Session},
};
use axome_client::MachineId;
use axome_core::{errors::ApiError, Host};
use axome_protocol::{pairing::PairLink, rpc::WireError, server_config::SharedRelay};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::Arc,
};
use tokio::sync::Mutex;
use uuid::Uuid;

const PAIRING_TOKEN: &str = "pairing-token";
const TOKEN_LIFETIME_SECONDS: i64 = 10 * 60;

#[derive(Serialize, Deserialize)]
struct PendingToken {
    token: String,
    expires_at: i64,
    join: bool,
}

/// Issues a fresh pairing link for this machine, replacing any unused one.
pub(crate) async fn create(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    address: Option<String>,
    join: bool,
) -> Result<String, WireError> {
    let _edit = context.config_edit.lock().await;
    let _pairing = context.pairing.lock().await;
    let key = context.identity.id();
    let config = &context.config;
    let Some(bound) = config.bound() else {
        return Err(ApiError::InvalidArgument(
            r#"Turn on "Allow other machines to connect" first"#.into(),
        )
        .into());
    };
    let address = address.map(|host| format!("{host}:{}", bound.port()));
    if address
        .as_deref()
        .is_some_and(|a| !axome_protocol::pairing::valid_address(a))
    {
        return Err(ApiError::InvalidArgument("Invalid pairing host".into()).into());
    }
    let network = context
        .network
        .current()
        .await
        .ok_or_else(|| ApiError::InvalidArgument("Network not running".into()))?;
    let addresses = config.addresses(&network, address);
    let context = Arc::clone(context);
    on_host(host, move |engine| {
        let config = &context.config;
        let relays = if join {
            config.own_relays()?
        } else {
            Vec::new()
        };
        issue(
            &engine.dirs.config,
            key,
            addresses,
            relays,
            config.coordinator(),
            join,
        )
        .map_err(|error| error.downcast::<ApiError>().unwrap_or_else(ApiError::from))
    })
    .await
}

fn issue(
    config_dir: &Path,
    id: MachineId,
    addresses: Vec<String>,
    relays: Vec<SharedRelay>,
    coordinator: bool,
    join: bool,
) -> anyhow::Result<String> {
    if join && !coordinator {
        return Err(
            ApiError::InvalidArgument("Only a coordinator can create a join link".into()).into(),
        );
    }
    let token = write_token(config_dir, join)?;
    Ok(PairLink {
        id: id.to_string(),
        token,
        join,
        addresses,
        relays,
    }
    .to_string())
}

/// Accepts the machine behind `session` if it presents the pending token,
/// committing the grant before upgrading the session.
pub(crate) async fn accept(
    context: &Arc<ServerContext>,
    session: &Arc<Mutex<Session>>,
    token: String,
    name: String,
    join: bool,
) -> Result<(), WireError> {
    // Rejected before the token is consumed: a local client's key means
    // "this computer" and must never become a network grant.
    let guard = session.lock().await;
    let id = guard
        .machine_id()
        .ok_or_else(|| WireError::InvalidArgument {
            message: if guard.is_local() {
                "clients on this computer do not pair"
            } else {
                "pairing is unavailable over web"
            }
            .to_owned(),
        })?;
    drop(guard);
    let _pairing = context.pairing.lock().await;
    if join && !context.config.coordinator() {
        return Err(ApiError::InvalidArgument("Not a coordinator".into()).into());
    }
    let extra = context.config.authorized_keys_file.clone();
    let dirs = context.dirs.clone();
    let persisted = tokio::task::spawn_blocking(move || -> Result<bool, WireError> {
        // A shared key can become a direct pairing; only a direct grant
        // survives leaving the list. A join always needs its own token.
        if !join && auth::directly_authorized(&dirs.config, id, extra.as_deref()) {
            return Ok(true);
        }
        let valid = consume_token(&dirs.config, &token, join).map_err(|error| WireError::Io {
            message: format!("consume pairing token: {error}"),
        })?;
        if !valid {
            return Ok(false);
        }
        if join {
            coordinator::join(&dirs.data, id, name).map_err(ApiError::from)?;
        } else {
            auth::append_authorized(&dirs.config, id, &name).map_err(|error| WireError::Io {
                message: format!("persist authorized client: {error}"),
            })?;
        }
        Ok(true)
    })
    .await
    .map_err(|error| WireError::Internal {
        message: format!("pairing task: {error}"),
    })??;
    if !persisted {
        return Err(unauthorized("invalid or expired pairing token"));
    }
    session.lock().await.set_paired();
    context.machines_changed();
    Ok(())
}

/// Keep the grant on voluntary leave. If either write fails, the member
/// remains on the list and can retry without losing access or duplicating keys.
pub(crate) async fn leave(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    key: MachineId,
) -> Result<(), WireError> {
    let _pairing = context.pairing.lock().await;
    if !context.config.coordinator() {
        return Err(unauthorized("not a coordinator"));
    }
    let extra = context.config.authorized_keys_file.clone();
    let left = on_host(host, move |host| {
        let dirs = &host.dirs;
        let members = coordinator::list(&dirs.data)?;
        let id = key.to_string();
        let Some(member) = members.iter().find(|m| m.id == id) else {
            return Ok(false);
        };
        auth::retain_direct_grant(&dirs.config, key, &member.name, extra.as_deref())?;
        Ok(coordinator::remove(&dirs.data, members, &id)?)
    })
    .await?;
    if !left {
        return Err(unauthorized("not a member"));
    }
    context.machines_changed();
    Ok(())
}

/// Administrative removal attempts both writable grants. Reconcile live
/// connections and publish any committed edit before reporting a partial failure.
pub(crate) async fn revoke(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    key: MachineId,
    member: bool,
) -> Result<(), WireError> {
    let _pairing = context.pairing.lock().await;
    let context = Arc::clone(context);
    on_host(host, move |host| {
        let dirs = &host.dirs;
        if context
            .config
            .authorized_keys_file
            .as_deref()
            .is_some_and(|path| auth::file_contains_id(path, key))
        {
            return Err(ApiError::InvalidArgument(
                "declared in configuration".into(),
            ));
        }
        let id = key.to_string();
        let members = coordinator::list(&dirs.data);
        let members = if member {
            let members = members?;
            if !members.iter().any(|m| m.id == id) {
                return Err(ApiError::NotFound(format!("Unknown member {id}")));
            }
            Ok(members)
        } else {
            members
        };
        let direct = auth::remove(&dirs.config, key);
        let roster = members.and_then(|members| coordinator::remove(&dirs.data, members, &id));
        if matches!(direct, Ok(true)) || matches!(roster, Ok(true)) {
            auth::disconnect_if_unpaired(&context, key);
            context.machines_changed();
        }
        let (direct, roster) = (direct?, roster?);
        if !direct && !roster {
            return Err(ApiError::NotFound(format!("Unknown device {key}")));
        }
        Ok(())
    })
    .await
}

pub fn write_token(config_dir: &Path, join: bool) -> io::Result<String> {
    fs::create_dir_all(config_dir)?;
    let token = Uuid::new_v4().simple().to_string();
    let pending = PendingToken {
        token: token.clone(),
        join,
        expires_at: Utc::now().timestamp() + TOKEN_LIFETIME_SECONDS,
    };
    let contents = serde_json::to_vec(&pending).map_err(io::Error::other)?;
    let path = config_dir.join(PAIRING_TOKEN);
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    file.write_all(&contents)?;
    file.sync_all()?;
    Ok(token)
}

fn consume_token(config_dir: &Path, presented: &str, join: bool) -> io::Result<bool> {
    let path = config_dir.join(PAIRING_TOKEN);
    let contents = match fs::read(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let pending: PendingToken = match serde_json::from_slice(&contents) {
        Ok(pending) => pending,
        Err(_) => return Ok(false),
    };
    if Utc::now().timestamp() >= pending.expires_at
        || presented != pending.token
        || join != pending.join
    {
        return Ok(false);
    }
    fs::remove_file(path)?;
    // No grant has committed yet. Refuse to grant access if a power loss
    // could restore the invitation after it has been used.
    coordinator::sync_dir(config_dir)?;
    Ok(true)
}
