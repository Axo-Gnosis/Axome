//! What a session tree changed on disk: net per file, for the whole chat and per group of
//! root entries.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

use axo::{AttributedChange, ChangeScope, ChangeSource, CommandExit, SquashedTreeChange};
use axome_protocol::{
    chat::{ChatBlob, ChatChangeGroup, ChatChanges, ChatFileChange},
    file_diff::GitStatus,
    git::DiffFileContent,
};
use futures_util::future::join_all;

use super::{axo_error, AxoService, SessionTarget};
use crate::errors::ApiError;

impl AxoService {
    /// The session tree's file changes: net per file overall, and per requested group of
    /// root entries (a change belongs to the group holding its anchor entry).
    pub(crate) async fn changes(
        &self,
        folder: &Path,
        id: &str,
        groups: Vec<ChatChangeGroup>,
    ) -> Result<ChatChanges, ApiError> {
        let axo = self.axo().await?;
        let collected = match self.target(folder, id).await? {
            SessionTarget::Live(live) => live.session.collect_changes(ChangeScope::Session).await,
            SessionTarget::Closed(closed, path) => {
                closed.collect_changes(&path, ChangeScope::Session).await
            }
        }
        .map_err(axo_error)?;

        let sessions: HashMap<&Path, &str> = collected
            .changes
            .iter()
            .map(|change| (change.session_path.as_path(), change.session_id.as_str()))
            .collect();
        let group_of: HashMap<&str, usize> = groups
            .iter()
            .enumerate()
            .flat_map(|(at, group)| group.entries.iter().map(move |entry| (entry.as_str(), at)))
            .collect();
        // Write order is kept within each subset, as `squash_tree_changes` requires.
        let mut subsets: Vec<Vec<AttributedChange>> = vec![Vec::new(); groups.len()];
        for change in &collected.changes {
            let group = change
                .anchor
                .as_ref()
                .and_then(|anchor| group_of.get(anchor.entry_id.0.as_str()));
            if let Some(&at) = group {
                subsets[at].push(change.clone());
            }
        }

        // ponytail: every refresh re-squashes every group; cache per group by its change
        // identities if a long chat refreshes slowly
        let squashed = join_all(subsets.iter().map(|subset| async {
            if subset.is_empty() {
                Vec::new()
            } else {
                axo.squash_tree_changes(subset).await
            }
        }))
        .await;
        let groups = groups
            .into_iter()
            .zip(&subsets)
            .zip(squashed)
            .map(|((group, subset), squashed)| (group.id, files(squashed, subset, &sessions)))
            .filter(|(_, files)| !files.is_empty())
            .collect::<BTreeMap<_, _>>();
        Ok(ChatChanges {
            session: files(collected.squashed, &collected.changes, &sessions),
            groups,
        })
    }

    /// Both sides of one net change, each read from the session that stores it.
    pub(crate) async fn change_diff(
        &self,
        folder: &Path,
        before: Option<ChatBlob>,
        after: Option<ChatBlob>,
    ) -> Result<DiffFileContent, ApiError> {
        let axo = self.axo().await?;
        // The caller names a session, never a path: `target` rejects sessions outside `folder`.
        let mut paths: HashMap<&str, PathBuf> = HashMap::new();
        for blob in before.iter().chain(&after) {
            if !paths.contains_key(blob.session_id.as_str()) {
                let path = match self.target(folder, &blob.session_id).await? {
                    SessionTarget::Live(live) => live.session.path().to_owned(),
                    SessionTarget::Closed(_, path) => path,
                };
                paths.insert(&blob.session_id, path);
            }
        }
        let read = async |blob: Option<&ChatBlob>| match blob {
            Some(blob) => axo
                .read_snapshot(&paths[blob.session_id.as_str()], &blob.sha)
                .await
                .map(Some),
            None => Ok(None),
        };
        let (before, after) = tokio::join!(read(before.as_ref()), read(after.as_ref()));
        Ok(diff_content(
            before.map_err(axo_error)?,
            after.map_err(axo_error)?,
        ))
    }
}

/// Text contents for a snapshot diff; binary when a present side has a NUL byte or is not UTF-8.
pub(super) fn diff_content(before: Option<Vec<u8>>, after: Option<Vec<u8>>) -> DiffFileContent {
    let text = |bytes: Vec<u8>| {
        (!bytes.contains(&0))
            .then(|| String::from_utf8(bytes).ok())
            .flatten()
    };
    match (before.map(text), after.map(text)) {
        (Some(None), _) | (_, Some(None)) => DiffFileContent {
            old_content: None,
            new_content: None,
            binary: true,
        },
        (old, new) => DiffFileContent {
            old_content: old.flatten(),
            new_content: new.flatten(),
            binary: false,
        },
    }
}

/// The producing call was cut short: a file tool that errored, or a command that did not exit
/// on its own.
fn unfinished(change: &AttributedChange) -> bool {
    change
        .outcome
        .as_ref()
        .is_some_and(|outcome| match &outcome.exit {
            Some(exit) => !matches!(exit, CommandExit::Exited { .. }),
            None => outcome.is_error,
        })
}

/// `squashed` as protocol rows, each marked with what any of its `changes` says about how it
/// was made.
fn files(
    squashed: Vec<SquashedTreeChange>,
    changes: &[AttributedChange],
    sessions: &HashMap<&Path, &str>,
) -> Vec<ChatFileChange> {
    // File key -> (observed, unfinished).
    let mut flags: HashMap<&str, (bool, bool)> = HashMap::new();
    for change in changes {
        let (observed, cut_short) = flags.entry(change.change.key.as_str()).or_default();
        *observed |= change.change.source == ChangeSource::Observed;
        *cut_short |= unfinished(change);
    }
    squashed
        .into_iter()
        // Created and deleted within these changes: nothing on disk to show. axo nets such a file
        // out itself unless its history has a gap, which every command-deleted file it has no
        // earlier bytes for has.
        .filter(|file| !(file.created && file.deleted))
        .filter_map(|file| {
            let blob = |stored: Option<axo::StoredBlob>| match stored {
                None => Some(None),
                Some(stored) => match sessions.get(stored.session_path.as_path()) {
                    Some(session_id) => Some(Some(ChatBlob {
                        session_id: (*session_id).to_owned(),
                        sha: stored.blob.sha256,
                    })),
                    None => {
                        tracing::warn!(
                            path = %stored.session_path.display(),
                            "file change blob is stored in a session outside the collected tree"
                        );
                        None
                    }
                },
            };
            let sides = [&file.before, &file.after];
            let binary = sides
                .iter()
                .any(|side| side.as_ref().is_some_and(|s| s.blob.binary));
            let omitted = sides
                .iter()
                .any(|side| side.as_ref().is_some_and(|s| s.blob.omitted.is_some()));
            let (observed, unfinished) = flags.get(file.key.as_str()).copied().unwrap_or_default();
            Some(ChatFileChange {
                status: if file.deleted {
                    GitStatus::Deleted
                } else if file.created {
                    GitStatus::Added
                } else {
                    GitStatus::Modified
                },
                before: blob(file.before)?,
                after: blob(file.after)?,
                binary,
                omitted,
                discontinuous: file.discontinuous,
                additions: file.diff.as_ref().map(|diff| diff.additions),
                deletions: file.diff.as_ref().map(|diff| diff.deletions),
                observed,
                unfinished,
                path: file.path,
                key: file.key,
                url: file.url,
            })
        })
        .collect()
}
