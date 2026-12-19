use axome_client::RemoteError;
use axome_protocol::{errors::ApiError, paths::split_remote_path};
use std::path::PathBuf;

pub(crate) const LOCAL: &str = "";

pub enum Target<'a> {
    Local(&'a str),
    Remote { server: &'a str, path: &'a str },
}

impl<'a> Target<'a> {
    /// Parse a remote workspace URI; ordinary filesystem paths stay local.
    pub fn parse(project_path: &'a str) -> Result<Self, ApiError> {
        Ok(match split_remote_path(project_path)? {
            Some((server, path)) => Self::Remote { server, path },
            None => Self::Local(project_path),
        })
    }

    pub fn server(&self) -> &'a str {
        match self {
            Self::Local(_) => LOCAL,
            Self::Remote { server, .. } => server,
        }
    }

    pub fn host_path(&self) -> &'a str {
        match self {
            Self::Local(path) | Self::Remote { path, .. } => path,
        }
    }

    pub fn remote_uri(server: &str, path: &str) -> String {
        if server == LOCAL {
            return path.to_owned();
        }
        format!("axome://{server}/{}", path.trim_start_matches('/'))
    }

    /// Remote paths cannot be canonicalized on this machine. Normalize their
    /// components without interpreting path bytes as a local filesystem path.
    pub(crate) fn normalize_remote_path(path: &str) -> Result<String, ApiError> {
        use std::path::{Component, Path};
        if !Path::new(path).is_absolute() {
            return Err(ApiError::InvalidArgument(format!(
                "Remote path must be absolute: {path}"
            )));
        }
        let mut normalized = PathBuf::from("/");
        for component in Path::new(path).components() {
            match component {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(name) => normalized.push(name),
                Component::ParentDir if normalized.parent().is_some() => {
                    normalized.pop();
                }
                _ => {
                    return Err(ApiError::InvalidArgument(format!(
                        "Remote path escapes its root: {path}"
                    )))
                }
            }
        }
        normalized
            .into_os_string()
            .into_string()
            .map_err(|_| ApiError::InvalidArgument("Remote path is not UTF-8".into()))
    }
}

/// Clipboard sources must belong to the destination host.
pub(super) fn paste_source(server: &str, source: &str) -> Result<String, ApiError> {
    match Target::parse(source)? {
        target if target.server() == server => Ok(target.host_path().to_owned()),
        Target::Remote { server: origin, .. } if server == LOCAL => Err(ApiError::Remote(format!(
            "pasting remote files from `{origin}` into a local workspace is not supported"
        ))),
        Target::Remote { server: origin, .. } => Err(ApiError::Remote(format!(
            "cannot paste files from `{origin}` into a workspace on `{server}`"
        ))),
        Target::Local(_) => Err(ApiError::Remote(format!(
            "pasting local files into a remote workspace is not supported: {source}"
        ))),
    }
}

pub(super) fn paste_sources(server: &str, sources: &[String]) -> Result<Vec<String>, ApiError> {
    sources
        .iter()
        .map(|source| paste_source(server, source))
        .collect()
}

/// Refuse a remote target for a command that can only act on this machine.
pub fn reject_remote(command: &str, path: &str) -> Result<(), ApiError> {
    match Target::parse(path)? {
        Target::Local(_) => Ok(()),
        Target::Remote { .. } => Err(ApiError::Remote(format!(
            "{command} is not supported on remote workspaces"
        ))),
    }
}

/// Nested worktree paths must stay on the same host as the repository route.
pub(super) fn worktree_host_path(route: &str, nested: &str) -> Result<String, ApiError> {
    let target = Target::parse(nested)?;
    if target.server() == Target::parse(route)?.server() {
        return Ok(target.host_path().to_owned());
    }
    Err(ApiError::InvalidArgument(format!(
        "Worktree paths must be on the same host as {route}: {nested}"
    )))
}

pub(crate) fn remote_error(server: &str, error: RemoteError) -> ApiError {
    match error {
        RemoteError::Wire(error) => {
            let mut error = ApiError::from(error);
            match &mut error {
                ApiError::BranchInWorktree { path, .. }
                | ApiError::WorktreeHasChanges { path, .. } => {
                    *path = Target::remote_uri(server, path);
                }
                _ => {}
            }
            error
        }
        RemoteError::Connection(message)
        | RemoteError::Timeout(message)
        | RemoteError::Transport(message)
        | RemoteError::Identity(message) => ApiError::Remote(if server == LOCAL {
            message
        } else {
            format!("{server}: {message}")
        }),
    }
}

/// Strip the workspace URI from a root path: LSP servers only ever see
/// daemon-absolute paths.
pub(crate) fn daemon_root_path(server: &str, root_path: &str) -> String {
    match Target::parse(root_path) {
        Ok(Target::Remote {
            server: owner,
            path,
        }) if owner == server => path.to_owned(),
        _ => root_path.to_owned(),
    }
}
