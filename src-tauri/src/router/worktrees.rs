use super::{
    target::{remote_error, worktree_host_path},
    Target, WorkspaceRouter,
};
use crate::windows::WindowCoordinatorService;
use axome_protocol::errors::ApiError;
use axome_protocol::{
    branch::BranchSummary,
    git::{GitWorktreeCheckout, GitWorktreeList, GitWorktreeOp, GitWorktreeResult},
    rpc::Request,
};
use std::sync::Arc;

fn qualify_inventory(server: &str, inventory: &mut GitWorktreeList) {
    inventory.common_dir = Target::remote_uri(server, &inventory.common_dir);
    if let Some(path) = &mut inventory.main_path {
        *path = Target::remote_uri(server, path);
    }
    for worktree in &mut inventory.worktrees {
        worktree.path = Target::remote_uri(server, &worktree.path);
    }
}

fn inventory_roots(
    inventory: &GitWorktreeList,
    op: &GitWorktreeOp,
) -> Result<Vec<String>, ApiError> {
    let path = match op {
        GitWorktreeOp::Remove { worktree_path, .. } | GitWorktreeOp::Migrate { worktree_path } => {
            worktree_path
        }
        _ => return Ok(Vec::new()),
    };
    let member = inventory
        .worktrees
        .iter()
        .find(|row| &row.path == path)
        .ok_or_else(|| ApiError::InvalidArgument(format!("Not a registered worktree: {path}")))?;
    if member.is_main
        || member.bare
        || member.prunable.is_some()
        || (member.locked.is_some() && matches!(op, GitWorktreeOp::Remove { .. }))
    {
        return Err(ApiError::InvalidArgument(format!(
            "Cannot remove or migrate this worktree: {path}"
        )));
    }
    let mut roots = vec![member.path.clone()];
    if matches!(op, GitWorktreeOp::Migrate { .. }) {
        roots.push(inventory.main_path.clone().ok_or_else(|| {
            ApiError::InvalidArgument("This repository has no primary checkout".into())
        })?);
    }
    Ok(roots)
}

impl WorkspaceRouter {
    pub async fn git_worktree_list(&self, path: String) -> Result<GitWorktreeList, ApiError> {
        let target = Target::parse(&path)?;
        let server = target.server();
        let mut inventory = self
            .call_reply(
                server,
                Request::GitWorktreeList {
                    path: target.host_path().to_owned(),
                },
            )
            .await?
            .git_worktree_list()
            .map_err(ApiError::from)?;
        qualify_inventory(server, &mut inventory);
        Ok(inventory)
    }

    pub async fn git_worktree_default_path(
        &self,
        path: String,
        checkout: GitWorktreeCheckout,
        root: Option<String>,
    ) -> Result<String, ApiError> {
        let root = root
            .as_deref()
            .map(|root| worktree_host_path(&path, root))
            .transpose()?;
        let target = Target::parse(&path)?;
        let server = target.server();
        let destination = self
            .call_reply(
                server,
                Request::GitWorktreeDefaultPath {
                    path: target.host_path().to_owned(),
                    checkout,
                    root,
                },
            )
            .await?
            .git_worktree_default_path()
            .map_err(ApiError::from)?;
        Ok(Target::remote_uri(server, &destination))
    }

    pub async fn git_list_branches(&self, path: String) -> Result<Vec<BranchSummary>, ApiError> {
        let target = Target::parse(&path)?;
        let server = target.server();
        let mut branches = self
            .call_reply(
                server,
                Request::GitListBranches {
                    path: target.host_path().to_owned(),
                },
            )
            .await?
            .git_list_branches()
            .map_err(ApiError::from)?;
        for branch in &mut branches {
            if let Some(path) = &mut branch.worktree_path {
                *path = Target::remote_uri(server, path);
            }
        }
        Ok(branches)
    }

    /// This command owns its reservation and task through completion, even if
    /// its IPC waiter disappears. Destructive operations never reclaim `path`.
    pub async fn git_worktree(
        &self,
        owner: String,
        windows: Arc<WindowCoordinatorService>,
        path: String,
        op: GitWorktreeOp,
    ) -> Result<GitWorktreeResult, ApiError> {
        if windows.owner_closed(&owner) {
            return Err(ApiError::InvalidArgument(
                "The initiating window is closed".into(),
            ));
        }
        let destructive = matches!(
            &op,
            GitWorktreeOp::Remove { .. } | GitWorktreeOp::Migrate { .. }
        );
        let native_op = match &op {
            GitWorktreeOp::Add {
                destination,
                checkout,
            } => GitWorktreeOp::Add {
                destination: worktree_host_path(&path, destination)?,
                checkout: checkout.clone(),
            },
            GitWorktreeOp::Remove {
                worktree_path,
                force,
            } => GitWorktreeOp::Remove {
                worktree_path: worktree_host_path(&path, worktree_path)?,
                force: *force,
            },
            GitWorktreeOp::Migrate { worktree_path } => GitWorktreeOp::Migrate {
                worktree_path: worktree_host_path(&path, worktree_path)?,
            },
            GitWorktreeOp::Prune => GitWorktreeOp::Prune,
        };
        let target = Target::parse(&path)?;
        let server = target.server().to_owned();
        let native_path = target.host_path().to_owned();
        let reservation = if destructive {
            let inventory = self.git_worktree_list(path.clone()).await?;
            Some(
                windows
                    .reserve_worktree_roots(&inventory_roots(&inventory, &op)?)
                    .map_err(ApiError::InvalidArgument)?,
            )
        } else {
            None
        };
        let router = self.clone();
        tokio::spawn(async move {
            let _reservation = reservation;
            // Never replay a mutation after a transport failure: Git may
            // already have completed it without delivering its response.
            let client = router.inner.client(&server).await?;
            let mut result = client
                .git_worktree(native_path, native_op)
                .await
                .map_err(|error| remote_error(&server, error))?;
            match &mut result {
                GitWorktreeResult::Added { path, .. } => *path = Target::remote_uri(&server, path),
                GitWorktreeResult::Migrated { main_path, .. } => {
                    *main_path = Target::remote_uri(&server, main_path)
                }
                _ => {}
            }
            Ok(result)
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::rpc::WireError;
    use axome_remote::RemoteError;

    #[test]
    fn nested_worktree_paths_never_cross_hosts() {
        assert_eq!(
            worktree_host_path("axome://one/repo", "axome://one/new").unwrap(),
            "/new"
        );
        for path in ["/new", "axome://two/new"] {
            assert!(worktree_host_path("axome://one/repo", path).is_err());
        }
        assert!(worktree_host_path("/repo", "axome://one/new").is_err());
    }

    #[test]
    fn destructive_git_errors_keep_remote_host_identity() {
        let error = remote_error(
            "one",
            RemoteError::Wire(WireError::BranchInWorktree {
                branch: "topic".into(),
                path: "/worktrees/topic".into(),
            }),
        );
        assert!(
            matches!(error, ApiError::BranchInWorktree { path, .. } if path == "axome://one/worktrees/topic")
        );
        let error = remote_error(
            "one",
            RemoteError::Wire(WireError::WorktreeHasChanges {
                path: "/worktrees/topic".into(),
                message: "dirty".into(),
            }),
        );
        assert!(
            matches!(error, ApiError::WorktreeHasChanges { path, .. } if path == "axome://one/worktrees/topic")
        );
    }
}
