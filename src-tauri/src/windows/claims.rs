use super::{OpenTarget, WindowCoordinatorService, WindowRecords};
use axome_core::errors::ApiError;
use axome_core::services::folders::normalize_absolute_path;
use parking_lot::Mutex;
use std::collections::{hash_map::Entry, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) struct ClaimTarget {
    server: Option<String>,
    path: PathBuf,
    folder: bool,
}

impl ClaimTarget {
    fn parse(value: &str, folder: bool) -> Result<Self, String> {
        Self::parse_target(value, folder).map_err(|error| error.to_string())
    }

    fn parse_target(value: &str, folder: bool) -> Result<Self, ApiError> {
        Self::lexical(value, folder)?.canonicalize()
    }

    fn lexical(value: &str, folder: bool) -> Result<Self, ApiError> {
        use crate::router::Target;
        let (server, path) = match Target::parse(value)? {
            Target::Local => {
                let absolute = std::path::absolute(value)?;
                // File opens resolve `..` lexically before any symlink lookup.
                (
                    None,
                    if folder {
                        absolute
                    } else {
                        normalize_absolute_path(&absolute)
                    },
                )
            }
            Target::Remote { server, path } => (
                Some(server.to_owned()),
                PathBuf::from(Target::normalize_remote_path(path)?),
            ),
        };
        Ok(Self {
            server,
            path,
            folder,
        })
    }

    fn canonicalize(mut self) -> Result<Self, ApiError> {
        if self.server.is_none() {
            self.path = canonical_claim_path(&self.path).map_err(ApiError::InvalidArgument)?;
        }
        self.key_string().map_err(ApiError::InvalidArgument)?;
        Ok(self)
    }

    fn entry_path(path: &Path) -> Result<PathBuf, String> {
        let mut target = Self::lexical(path.to_str().ok_or("claim path is not UTF-8")?, false)
            .map_err(|error| error.to_string())?;
        // Rename/unlink operate on the entry, not on its final symlink target.
        if target.server.is_none() {
            if let (Some(parent), Some(name)) = (target.path.parent(), target.path.file_name()) {
                target.path = canonical_claim_path(parent)?.join(name);
            }
        }
        target.key()
    }

    fn from_path(path: &Path, folder: bool) -> Result<Self, String> {
        Self::parse(path.to_str().ok_or("claim path is not UTF-8")?, folder)
    }

    fn key(&self) -> Result<PathBuf, String> {
        self.key_string().map(PathBuf::from)
    }

    fn key_string(&self) -> Result<String, String> {
        let path = self.path.to_str().ok_or("claim path is not UTF-8")?;
        Ok(match &self.server {
            Some(server) => crate::router::Target::remote_uri(server, path),
            None => path.to_owned(),
        })
    }

    fn overlaps(&self, root: &Self) -> bool {
        self.server == root.server
            && (self.path.starts_with(&root.path)
                || (self.folder && root.path.starts_with(&self.path)))
    }
}

fn canonical_claim_path(absolute: &Path) -> Result<PathBuf, String> {
    let mut ancestor = absolute;
    loop {
        match ancestor.canonicalize() {
            Ok(canonical) => {
                return Ok(normalize_absolute_path(
                    &canonical.join(
                        absolute
                            .strip_prefix(ancestor)
                            .map_err(|error| error.to_string())?,
                    ),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor.parent().ok_or_else(|| error.to_string())?;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

impl OpenTarget {
    pub(super) fn claim_target(&self) -> Result<ClaimTarget, String> {
        match self {
            Self::Folder { folder_path } => ClaimTarget::parse(folder_path, true),
            Self::File {
                folder_path,
                file_path,
            } => {
                let folder = ClaimTarget::parse(folder_path, true)?;
                let relative = Path::new(file_path);
                if relative.is_absolute()
                    || relative
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
                {
                    return Err("open file target must be project-relative".into());
                }
                let path = folder.path.join(relative);
                let path = if folder.server.is_none() {
                    canonical_claim_path(&path)?
                } else {
                    path
                };
                Ok(ClaimTarget {
                    path,
                    folder: false,
                    ..folder
                })
            }
        }
    }
}

pub struct RenamedFileClaims {
    pub moved: HashMap<String, String>,
    pub replaced: HashSet<String>,
}

impl WindowRecords {
    fn release_file_claims(&mut self, root: &Path, entry: &Path) -> HashSet<String> {
        let mut removed = HashSet::new();
        for record in self.values_mut() {
            record.file_claims.retain(|file, aliases| {
                let target_removed = Path::new(file).starts_with(entry);
                aliases.retain(|alias, _| {
                    let keep = !target_removed
                        && !Path::new(alias).starts_with(root)
                        && !Path::new(alias).starts_with(entry);
                    if !keep {
                        removed.insert(alias.clone());
                    }
                    keep
                });
                !aliases.is_empty()
            });
        }
        removed
    }

    pub(super) fn admit(&self, target: &ClaimTarget) -> Result<(), String> {
        if self
            .reservations
            .values()
            .flatten()
            .any(|root| target.overlaps(root))
        {
            return Err(format!(
                "Worktree operation in progress for {}; wait before opening it",
                target.path.display()
            ));
        }
        Ok(())
    }
}

/// Own this guard inside the task performing the mutation, not its cancellable waiter.
pub struct WorktreeReservation {
    records: Arc<Mutex<WindowRecords>>,
    id: uuid::Uuid,
}

impl Drop for WorktreeReservation {
    fn drop(&mut self) {
        self.records.lock().reservations.remove(&self.id);
    }
}

impl WindowCoordinatorService {
    pub fn reserve_worktree_roots(&self, roots: &[String]) -> Result<WorktreeReservation, String> {
        let roots: Vec<_> = roots
            .iter()
            .map(|root| ClaimTarget::parse(root, true))
            .collect::<Result<_, _>>()?;
        let mut records = self.records.lock();
        for root in &roots {
            records.admit(root)?;
        }
        for record in records.values() {
            for folder in &record.folder_claims {
                let target = ClaimTarget::from_path(folder, true)?;
                if roots.iter().any(|root| target.overlaps(root)) {
                    return Err(occupied_worktree(folder));
                }
            }
            for file in record.file_claims.keys() {
                let target =
                    ClaimTarget::lexical(file, false).map_err(|error| error.to_string())?;
                if roots.iter().any(|root| target.overlaps(root)) {
                    return Err(occupied_worktree(Path::new(file)));
                }
            }
            for pending in &record.pending_open_targets {
                let target = pending.claim_target()?;
                if roots.iter().any(|root| target.overlaps(root)) {
                    return Err(format!(
                        "Worktree {} has a pending open; close it in the other window first",
                        target.key()?.display()
                    ));
                }
            }
        }
        let id = uuid::Uuid::new_v4();
        records.reservations.insert(id, roots);
        Ok(WorktreeReservation {
            records: self.records.clone(),
            id,
        })
    }

    pub fn claim_folder(&self, label: &str, folder: PathBuf) -> Result<(), String> {
        let target = ClaimTarget::from_path(&folder, true)?;
        let folder = target.key()?;
        let mut records = self.records.lock();
        records.admit(&target)?;
        let record = records
            .get_mut(label)
            .ok_or_else(|| format!("unknown window label: {label}"))?;
        record.folder_claims.insert(folder);
        Ok(())
    }

    pub fn release_folder(&self, label: &str, folder: &Path) -> Result<bool, String> {
        let folder = ClaimTarget::from_path(folder, true)?.key()?;
        let mut records = self.records.lock();
        if let Some(record) = records.get_mut(label) {
            record.folder_claims.remove(&folder);
        }
        Ok(!records
            .values()
            .any(|record| record.folder_claims.contains(&folder)))
    }

    pub fn folder_claimed(&self, folder: &Path) -> bool {
        let folder = ClaimTarget::from_path(folder, true)
            .and_then(|target| target.key())
            .unwrap_or_else(|_| folder.to_path_buf());
        self.records
            .lock()
            .values()
            .any(|record| record.folder_claims.contains(&folder))
    }

    pub fn claim_file(&self, label: &str, file_path: &str) -> Result<(), ApiError> {
        let requested = ClaimTarget::lexical(file_path, false)?;
        let alias = requested.key_string().map_err(ApiError::InvalidArgument)?;
        let mut records = self.records.lock();
        let target = requested.canonicalize()?;
        Self::claim_file_record(&mut records, label, &target, alias)
            .map_err(ApiError::InvalidArgument)
    }

    fn claim_file_record(
        records: &mut WindowRecords,
        label: &str,
        target: &ClaimTarget,
        alias: String,
    ) -> Result<(), String> {
        let file = target.key_string()?;
        records.admit(target)?;
        if records.destroyed.contains(label) {
            return Err(format!("window is closing: {label}"));
        }
        let record = records
            .get_mut(label)
            .ok_or_else(|| format!("unknown window label: {label}"))?;
        *record
            .file_claims
            .entry(file)
            .or_default()
            .entry(alias)
            .or_default() += 1;
        Ok(())
    }

    pub fn release_file(&self, label: &str, file: &str) -> Result<(), ApiError> {
        let requested = ClaimTarget::lexical(file, false)?;
        let alias = requested.key_string().map_err(ApiError::InvalidArgument)?;
        let mut records = self.records.lock();
        let Some(record) = records.get_mut(label) else {
            return Ok(());
        };
        // Use the original alias even if a symlink no longer resolves to
        // the file it named when the editor opened it.
        let key = record
            .file_claims
            .iter()
            .find_map(|(key, aliases)| aliases.contains_key(&alias).then(|| key.clone()));
        let (key, alias) = if let Some(key) = key {
            (key, alias)
        } else {
            let key = requested
                .canonicalize()?
                .key_string()
                .map_err(ApiError::InvalidArgument)?;
            let Some(alias) = record
                .file_claims
                .get(&key)
                .and_then(|aliases| aliases.keys().next())
            else {
                return Ok(());
            };
            (key, alias.clone())
        };
        if let Entry::Occupied(mut claim) = record.file_claims.entry(key) {
            if let Entry::Occupied(mut reference) = claim.get_mut().entry(alias) {
                if *reference.get() == 1 {
                    reference.remove();
                } else {
                    *reference.get_mut() -= 1;
                }
            }
            if claim.get().is_empty() {
                claim.remove();
            }
        }
        Ok(())
    }

    pub fn release_claims_under(&self, root: &Path) -> Result<HashSet<String>, String> {
        let mut records = self.records.lock();
        let entry = ClaimTarget::entry_path(root)?;
        Ok(records.release_file_claims(root, &entry))
    }

    pub fn rename_claims_under(
        &self,
        old_root: &Path,
        new_root: &Path,
        replace_destination: bool,
    ) -> Result<RenamedFileClaims, String> {
        let mut records = self.records.lock();
        let old_entry = ClaimTarget::entry_path(old_root)?;
        let mut destinations = HashMap::new();
        for (file, aliases) in records.values().flat_map(|record| &record.file_claims) {
            for alias in aliases.keys() {
                if destinations.contains_key(alias) {
                    continue;
                }
                let relative = Path::new(alias)
                    .strip_prefix(old_root)
                    .or_else(|_| Path::new(alias).strip_prefix(&old_entry))
                    .or_else(|_| Path::new(file).strip_prefix(&old_entry));
                if let Ok(relative) = relative {
                    let next = ClaimTarget::lexical(
                        new_root
                            .join(relative)
                            .to_str()
                            .ok_or("claim path is not UTF-8")?,
                        false,
                    )
                    .map_err(|error| error.to_string())?;
                    let next_alias = next.key_string()?;
                    let target = next.canonicalize().map_err(|error| error.to_string())?;
                    records.admit(&target)?;
                    destinations.insert(alias.clone(), (target.key_string()?, next_alias));
                }
            }
        }
        let replaced = if replace_destination && old_root != new_root {
            records.release_file_claims(new_root, &ClaimTarget::entry_path(new_root)?)
        } else {
            HashSet::new()
        };
        for record in records.values_mut() {
            // Remove all sources before adding destinations so aliases that
            // converge on the same file retain all their references.
            let mut references = Vec::new();
            record.file_claims.retain(|_, aliases| {
                aliases.retain(|alias, count| {
                    if let Some((file, next_alias)) = destinations.get(alias) {
                        references.push((file.clone(), next_alias.clone(), *count));
                        false
                    } else {
                        true
                    }
                });
                !aliases.is_empty()
            });
            for (file, alias, count) in references {
                *record
                    .file_claims
                    .entry(file)
                    .or_default()
                    .entry(alias)
                    .or_default() += count;
            }
        }
        let moved = destinations
            .into_iter()
            .map(|(old, (_, new))| (old, new))
            .collect();
        Ok(RenamedFileClaims { moved, replaced })
    }

    pub fn remote_claimed(&self, server: &str) -> bool {
        let records = self.records.lock();
        records.values().any(|record| {
            record
                .folder_claims
                .iter()
                .map(PathBuf::as_path)
                .chain(record.file_claims.keys().map(Path::new))
                .any(|path| {
                    path.to_str().is_some_and(|path| matches!(
                    crate::router::Target::parse(path),
                    Ok(crate::router::Target::Remote { server: owner, .. }) if owner == server
                ))
                })
                || record.pending_open_targets.iter().any(|target| {
                    target
                        .claim_target()
                        .is_ok_and(|target| target.server.as_deref() == Some(server))
                })
        }) || records
            .reservations
            .values()
            .flatten()
            .any(|target| target.server.as_deref() == Some(server))
    }
}

fn occupied_worktree(path: &Path) -> String {
    format!(
        "Worktree is still open at {}; close its tabs in every other window first",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::tests::add_window;

    #[test]
    fn test_folder_claim_final_owner_teardown() {
        let service = WindowCoordinatorService::new();
        add_window(&service, "workbench-a", 1);
        add_window(&service, "workbench-b", 2);
        let folder = Path::new("/repo");
        service
            .claim_folder("workbench-a", folder.to_path_buf())
            .unwrap();
        service
            .claim_folder("workbench-b", folder.to_path_buf())
            .unwrap();

        assert!(!service.release_folder("workbench-a", folder).unwrap());
        assert!(service.release_folder("workbench-b", folder).unwrap());
    }

    #[test]
    fn reservation_matches_host_and_components_and_refuses_descendant_owners() {
        let service = WindowCoordinatorService::new();
        add_window(&service, "caller", 1);
        add_window(&service, "other", 2);
        let root = "axome://shared/repo/a".to_owned();
        service
            .claim_folder("other", PathBuf::from("axome://shared/repo/a/./child"))
            .unwrap();
        assert!(service
            .reserve_worktree_roots(std::slice::from_ref(&root))
            .is_err());
        service
            .release_folder("other", Path::new("axome://shared/repo/a/./child"))
            .unwrap();
        for unrelated in ["/repo/a", "axome://other/repo/a", "axome://shared/repo/a2"] {
            service
                .claim_folder("other", PathBuf::from(unrelated))
                .unwrap();
        }
        let held = service
            .reserve_worktree_roots(std::slice::from_ref(&root))
            .unwrap();
        for overlap in [
            "axome://shared/repo/a",
            "axome://shared/repo/a/child",
            "axome://shared/repo",
        ] {
            assert!(service
                .claim_folder("caller", PathBuf::from(overlap))
                .is_err());
        }
        assert!(service
            .claim_file("caller", "axome://shared/repo/a/file")
            .is_err());
        assert!(service
            .claim_file("caller", "axome://shared/repo/a2/file")
            .is_ok());
        assert!(service
            .reserve_worktree_roots(&["axome://shared/../../repo".into()])
            .is_err());
        drop(held);
        service
            .claim_folder("caller", PathBuf::from(&root))
            .unwrap();
    }

    #[test]
    fn reservation_and_new_claim_choose_one_atomic_winner() {
        let service = Arc::new(WindowCoordinatorService::new());
        add_window(&service, "entrant", 1);
        let start = Arc::new(std::sync::Barrier::new(3));
        let finish = Arc::new(std::sync::Barrier::new(3));
        let reserver = {
            let (service, start, finish) = (service.clone(), start.clone(), finish.clone());
            std::thread::spawn(move || {
                start.wait();
                let held = service.reserve_worktree_roots(&["axome://shared/repo/a".into()]);
                let won = held.is_ok();
                finish.wait();
                won
            })
        };
        let entrant = {
            let (service, start, finish) = (service.clone(), start.clone(), finish.clone());
            std::thread::spawn(move || {
                start.wait();
                let won = service
                    .claim_file("entrant", "axome://shared/repo/a/file")
                    .is_ok();
                finish.wait();
                won
            })
        };
        start.wait();
        finish.wait();
        assert_ne!(reserver.join().unwrap(), entrant.join().unwrap());
    }

    #[test]
    fn local_symlinks_and_missing_descendants_use_canonical_ancestors() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("worktree");
        std::fs::create_dir(&root).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let service = WindowCoordinatorService::new();
        add_window(&service, "entrant", 1);
        let held = service
            .reserve_worktree_roots(&[root.to_str().unwrap().into()])
            .unwrap();
        assert!(service
            .claim_folder("entrant", alias.join("missing/deeper"))
            .is_err());
        assert!(service
            .claim_file("entrant", alias.join("missing/file").to_str().unwrap())
            .is_err());
        let records = Arc::downgrade(&service.records);
        drop(service);
        assert!(
            records.upgrade().is_some(),
            "owned reservation retains its mutex independently"
        );
        std::thread::spawn(move || drop(held)).join().unwrap();
        assert!(records.upgrade().is_none());
    }

    #[test]
    fn file_claims_normalize_parents_before_resolving_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let nested = root.join("real/nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::os::unix::fs::symlink(nested, root.join("alias")).unwrap();
        let service = WindowCoordinatorService::new();
        add_window(&service, "editor", 1);

        let requested = root.join("alias/../missing.txt");
        service
            .claim_file("editor", requested.to_str().unwrap())
            .unwrap();
        assert!(service
            .reserve_worktree_roots(&[root.join("real").to_str().unwrap().into()])
            .is_ok());
        assert_eq!(
            service
                .most_recent_file_window(&root.join("missing.txt"))
                .as_deref(),
            Some("editor"),
        );
        assert!(matches!(
            service.claim_file("editor", "axome://shared/../file"),
            Err(ApiError::InvalidArgument(_))
        ));
        service
            .release_file("editor", requested.to_str().unwrap())
            .unwrap();
        assert!(service
            .reserve_worktree_roots(&[root.to_str().unwrap().into()])
            .is_ok());
    }

    #[test]
    fn file_moves_and_removals_update_aliases_without_dropping_other_references() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let old = root.join("old.txt");
        let new = root.join("new.txt");
        let alias = root.join("alias.txt");
        let alias_again = root.join("alias-again.txt");
        std::fs::write(&old, "source").unwrap();
        std::fs::write(&new, "destination").unwrap();
        std::os::unix::fs::symlink(&old, &alias).unwrap();
        std::os::unix::fs::symlink(&old, &alias_again).unwrap();
        let service = WindowCoordinatorService::new();
        add_window(&service, "editor", 1);
        add_window(&service, "other", 2);
        for file in [&old, &alias, &alias_again] {
            service
                .claim_file("editor", file.to_str().unwrap())
                .unwrap();
        }
        service.claim_file("other", new.to_str().unwrap()).unwrap();

        // Removing the alias must not drop the claims on the target.
        std::fs::remove_file(&alias_again).unwrap();
        assert_eq!(
            service.release_claims_under(&alias_again).unwrap(),
            HashSet::from([alias_again.to_str().unwrap().to_owned()]),
        );
        std::fs::rename(&old, &new).unwrap();
        let changes = service.rename_claims_under(&old, &new, true).unwrap();
        let new_path = new.to_str().unwrap();
        assert_eq!(
            changes.moved.get(old.to_str().unwrap()).map(String::as_str),
            Some(new_path)
        );
        assert_eq!(
            changes
                .moved
                .get(alias.to_str().unwrap())
                .map(String::as_str),
            Some(new_path)
        );
        assert_eq!(changes.replaced, HashSet::from([new_path.to_owned()]));
        assert_eq!(
            service.most_recent_file_window(&new).as_deref(),
            Some("editor")
        );
        assert_eq!(service.most_recent_file_window(&old), None);
        service.release_file("editor", new_path).unwrap();
        assert!(service
            .reserve_worktree_roots(&[root.to_str().unwrap().into()])
            .is_err());
        service.release_file("editor", new_path).unwrap();
        assert!(service
            .reserve_worktree_roots(&[root.to_str().unwrap().into()])
            .is_ok());
    }

    #[test]
    fn canonical_remote_file_claims_block_and_release_across_path_aliases() {
        let service = WindowCoordinatorService::new();
        add_window(&service, "source", 1);
        add_window(&service, "other", 2);
        let file = "axome://shared/repo/a/file";
        let root = ["axome://shared/repo/a".into()];
        service
            .claim_file("source", "axome://shared/repo/a/src/../file")
            .unwrap();
        service
            .claim_file("source", "axome://shared/repo/a/./file")
            .unwrap();
        service.claim_file("other", file).unwrap();
        assert!(service.remote_claimed("shared"));
        assert!(!service.remote_claimed("other"));
        assert!(service.reserve_worktree_roots(&root).is_err());
        service.release_file("source", file).unwrap();
        service.release_file("other", file).unwrap();
        assert!(service.reserve_worktree_roots(&root).is_err());
        assert!(service.remote_claimed("shared"));
        service.release_file("source", file).unwrap();
        assert!(!service.remote_claimed("shared"));
        service
            .claim_folder("source", PathBuf::from("axome://shared/repo/a/./"))
            .unwrap();
        service
            .claim_folder("other", PathBuf::from("axome://shared/repo/a/src/.."))
            .unwrap();
        assert!(!service
            .release_folder("source", Path::new("axome://shared/repo/a"))
            .unwrap());
        assert!(service
            .release_folder("other", Path::new("axome://shared/repo/a/"))
            .unwrap());
        assert!(
            service
                .release_folder("other", Path::new("axome://shared/repo/a"))
                .unwrap(),
            "strict release retries must still release the host's last owner"
        );
        assert!(service
            .reserve_worktree_roots(&["axome://shared/repo/a".into()])
            .is_ok());
    }
}
