// Per-folder task loading, variable substitution, and file watching.
//
// Tasks live in `<folder>/.axome/tasks.jsonc` (or legacy `.axome/tasks.json`).
// This service reads them, resolves `${workspaceFolder}`, `${file}`, and
// `${env:NAME}` variables against the current folder context, and watches
// the file so the frontend can refresh its palette/menu listings when it changes.
//
// PTY spawn itself is driven by Host task operations; this service is purely
// config loading and bookkeeping.

use crate::events::{deliver, EventSink, HostEvent};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use tracing::warn;

use axome_protocol::task::{TaskDefinition, TasksFile};

pub const TASKS_FILE_REL: &str = ".axome/tasks.jsonc";
pub const TASKS_FILE_REL_LEGACY: &str = ".axome/tasks.json";

/// A task with its command, cwd, and env fully resolved for spawn.
pub struct ResolvedTask {
    pub command: String,
    pub cwd: PathBuf,
    pub env: HashMap<String, String>,
}

struct FolderWatcher {
    watcher: RecommendedWatcher,
    watching_axome_dir: bool,
}

#[derive(Clone)]
pub struct TaskService {
    /// One filesystem watcher per folder. Repeated `watch` calls are
    /// idempotent and may upgrade an existing folder-root watcher to
    /// also watch `.axome/` once that directory exists.
    watchers: Arc<Mutex<HashMap<String, FolderWatcher>>>,
    /// Active singleton task runs, keyed by canonical folder and task id.
    singletons: Arc<Mutex<HashMap<(PathBuf, String), (String, Arc<()>)>>>,
}

impl TaskService {
    pub fn new() -> Self {
        Self {
            watchers: Arc::new(Mutex::new(HashMap::new())),
            singletons: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn stop(&self, folder: &Path) {
        let key = folder.to_string_lossy();
        self.watchers.lock().remove(key.as_ref());
    }

    pub fn register_singleton(
        &self,
        folder: PathBuf,
        task_id: String,
        run_id: String,
    ) -> Result<Arc<()>, String> {
        match self.singletons.lock().entry((folder, task_id)) {
            std::collections::hash_map::Entry::Occupied(_) => {
                Err("Singleton task already running".to_string())
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                let lease = Arc::new(());
                entry.insert((run_id, Arc::clone(&lease)));
                Ok(lease)
            }
        }
    }

    pub fn release_singleton(&self, folder: &Path, task_id: &str, lease: &Arc<()>) {
        let mut singletons = self.singletons.lock();
        let key = (folder.to_path_buf(), task_id.to_owned());
        if singletons
            .get(&key)
            .is_some_and(|(_, active)| Arc::ptr_eq(active, lease))
        {
            singletons.remove(&key);
        }
    }

    pub fn release_singleton_by_run_id(&self, run_id: &str) {
        self.singletons
            .lock()
            .retain(|_, (active_run_id, _)| active_run_id != run_id);
    }

    /// Parse `.axome/tasks.jsonc` (or fallback `.axome/tasks.json`) from
    /// the given folder path. Returns an empty list when the file is absent
    /// so callers don't need to distinguish "no config" from "empty config".
    pub fn load(&self, folder_path: &Path) -> Result<Vec<TaskDefinition>, String> {
        let path_jsonc = folder_path.join(TASKS_FILE_REL);
        let path_json = folder_path.join(TASKS_FILE_REL_LEGACY);
        let path = if path_jsonc.exists() {
            path_jsonc
        } else if path_json.exists() {
            path_json
        } else {
            return Ok(Vec::new());
        };
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        let value: serde_json::Value =
            jsonc_parser::parse_to_serde_value::<serde_json::Value>(&content, &Default::default())
                .map_err(|e| {
                    let file_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("tasks file");
                    format!("Invalid {file_name}: {e}")
                })?;
        let parsed: TasksFile = serde_json::from_value(value).map_err(|e| {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("tasks file");
            format!("Invalid {file_name}: {e}")
        })?;
        Ok(parsed.tasks)
    }

    /// Find one task by id.
    pub fn find(
        &self,
        folder_path: &Path,
        task_id: &str,
    ) -> Result<Option<TaskDefinition>, String> {
        Ok(self
            .load(folder_path)?
            .into_iter()
            .find(|t| t.id == task_id))
    }

    /// Resolve a task's command / cwd / env for PTY spawn.
    ///
    /// Variables substituted:
    /// <> `${workspaceFolder}` = project root
    /// <> `${file}` = active editor file (blank if none)
    /// <> `${env:NAME}` = value from `base_env` or process env
    pub fn resolve(
        &self,
        task: &TaskDefinition,
        folder_path: &Path,
        active_file: Option<&str>,
        base_env: &HashMap<String, String>,
    ) -> ResolvedTask {
        let command = substitute_vars(&task.command, folder_path, active_file, base_env);

        let cwd = match &task.cwd {
            Some(rel) => {
                let expanded = substitute_vars(rel, folder_path, active_file, base_env);
                let p = Path::new(&expanded);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    folder_path.join(expanded)
                }
            }
            None => folder_path.to_path_buf(),
        };

        let mut env: HashMap<String, String> = base_env.clone();
        if let Some(extras) = &task.env {
            for (k, v) in extras {
                env.insert(
                    k.clone(),
                    substitute_vars(v, folder_path, active_file, base_env),
                );
            }
        }

        ResolvedTask { command, cwd, env }
    }

    /// Start watching task config paths for this folder. Always
    /// watches the folder root for `.axome/` creation and upgrades to
    /// also watch `.axome/` directly once it exists. Safe to call on
    /// every `tasks_list`. The emitted `tasks-changed` payload is the
    /// canonical folder path.
    pub fn watch(&self, events: EventSink<HostEvent>, folder: &Path) -> Result<(), String> {
        let folder_path = folder.to_string_lossy();
        let mut watchers = self.watchers.lock();
        let axome_dir = folder.join(".axome");
        if let Some(folder_watcher) = watchers.get_mut(folder_path.as_ref()) {
            if !axome_dir.exists() {
                folder_watcher.watching_axome_dir = false;
            }
            ensure_axome_watch(folder_watcher, &axome_dir)?;
            return Ok(());
        }

        let tasks_file = folder.join(TASKS_FILE_REL);
        let events = Arc::clone(&events);
        let payload = folder_path.to_string();
        let axome_dir_for_events = axome_dir.clone();
        let tasks_file_for_events = tasks_file.clone();

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if event.paths.iter().any(|path| {
                is_tasks_event_path(path, &axome_dir_for_events, &tasks_file_for_events)
            }) {
                deliver(&events, HostEvent::TasksChanged(payload.clone()));
            }
        })
        .map_err(|e| format!("Failed to create watcher: {}", e))?;

        watcher
            .watch(folder, RecursiveMode::NonRecursive)
            .map_err(|e| format!("Failed to watch folder root: {}", e))?;

        let mut folder_watcher = FolderWatcher {
            watcher,
            watching_axome_dir: false,
        };
        ensure_axome_watch(&mut folder_watcher, &axome_dir)?;

        watchers.insert(folder_path.into_owned(), folder_watcher);
        Ok(())
    }
}

fn ensure_axome_watch(watcher: &mut FolderWatcher, axome_dir: &Path) -> Result<(), String> {
    if watcher.watching_axome_dir || !axome_dir.exists() {
        return Ok(());
    }

    watcher
        .watcher
        .watch(axome_dir, RecursiveMode::NonRecursive)
        .map_err(|e| format!("Failed to watch .axome/: {}", e))?;
    watcher.watching_axome_dir = true;
    Ok(())
}

fn is_tasks_event_path(path: &Path, axome_dir: &Path, tasks_file: &Path) -> bool {
    path == axome_dir
        || path == tasks_file
        || (path.parent() == Some(axome_dir)
            && path
                .file_name()
                .is_some_and(|name| name == "tasks.jsonc" || name == "tasks.json"))
}

fn substitute_vars(
    input: &str,
    folder_path: &Path,
    active_file: Option<&str>,
    base_env: &HashMap<String, String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    let bytes = input.as_bytes();

    while cursor < bytes.len() {
        // Look for `${`
        if cursor + 1 < bytes.len() && bytes[cursor] == b'$' && bytes[cursor + 1] == b'{' {
            if let Some(end_rel) = input[cursor + 2..].find('}') {
                let key_start = cursor + 2;
                let key_end = cursor + 2 + end_rel;
                let key = &input[key_start..key_end];
                match resolve_var(key, folder_path, active_file, base_env) {
                    Some(value) => out.push_str(&value),
                    None => {
                        // Unknown variable: leave the literal in place so
                        // a missed typo is visible rather than silently
                        // expanding to an empty string.
                        out.push_str(&input[cursor..=key_end]);
                    }
                }
                cursor = key_end + 1;
                continue;
            }
        }
        // Regular char. Use str slicing to stay UTF-8 safe.
        let ch = input[cursor..].chars().next().unwrap();
        out.push(ch);
        cursor += ch.len_utf8();
    }

    out
}

fn resolve_var(
    key: &str,
    folder_path: &Path,
    active_file: Option<&str>,
    base_env: &HashMap<String, String>,
) -> Option<String> {
    match key {
        "workspaceFolder" => Some(folder_path.to_string_lossy().into_owned()),
        "file" => Some(active_file.unwrap_or("").to_string()),
        _ => {
            if let Some(name) = key.strip_prefix("env:") {
                if let Some(val) = base_env.get(name) {
                    return Some(val.clone());
                }
                // Missing env var: expand to empty rather than leave
                // the literal, matching typical shell behavior.
                return Some(String::new());
            }
            warn!("Unknown task variable: ${{{}}}", key);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    fn temp_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("axome-tasks-{name}-{}", Uuid::new_v4()))
    }

    use super::*;

    fn empty_env() -> HashMap<String, String> {
        HashMap::new()
    }

    #[test]
    fn substitutes_workspace_folder() {
        let out = substitute_vars(
            "cd ${workspaceFolder}",
            Path::new("/repo"),
            None,
            &empty_env(),
        );
        assert_eq!(out, "cd /repo");
    }

    #[test]
    fn substitutes_file_with_fallback_to_empty() {
        let out = substitute_vars("bun test ${file}", Path::new("/repo"), None, &empty_env());
        assert_eq!(out, "bun test ");
    }

    #[test]
    fn substitutes_env_from_base() {
        let mut env = empty_env();
        env.insert("FOO".into(), "bar".into());
        let out = substitute_vars("echo ${env:FOO}", Path::new("/repo"), None, &env);
        assert_eq!(out, "echo bar");
    }

    #[test]
    fn leaves_unknown_vars_literal() {
        let out = substitute_vars("${mystery}", Path::new("/repo"), None, &empty_env());
        assert_eq!(out, "${mystery}");
    }

    #[test]
    fn handles_multiple_vars() {
        let out = substitute_vars(
            "${workspaceFolder}/src ${file}",
            Path::new("/repo"),
            Some("a.ts"),
            &empty_env(),
        );
        assert_eq!(out, "/repo/src a.ts");
    }

    #[test]
    fn matches_axome_directory_events() {
        assert!(is_tasks_event_path(
            Path::new("/repo/.axome"),
            Path::new("/repo/.axome"),
            Path::new("/repo/.axome/tasks.jsonc"),
        ));
    }

    #[test]
    fn matches_tasks_file_events() {
        assert!(is_tasks_event_path(
            Path::new("/repo/.axome/tasks.jsonc"),
            Path::new("/repo/.axome"),
            Path::new("/repo/.axome/tasks.jsonc"),
        ));
        assert!(is_tasks_event_path(
            Path::new("/repo/.axome/tasks.json"),
            Path::new("/repo/.axome"),
            Path::new("/repo/.axome/tasks.jsonc"),
        ));
    }

    #[test]
    fn ignores_unrelated_paths() {
        assert!(!is_tasks_event_path(
            Path::new("/repo/src/main.rs"),
            Path::new("/repo/.axome"),
            Path::new("/repo/.axome/tasks.jsonc"),
        ));
    }

    #[test]
    fn singleton_late_exit_cannot_release_new_registration() {
        let service = TaskService::new();
        let folder = PathBuf::from("/repo");
        let first = service
            .register_singleton(folder.clone(), "build".into(), "run-1".into())
            .unwrap();
        assert!(service
            .register_singleton(folder.clone(), "build".into(), "run-2".into())
            .is_err());
        service.release_singleton_by_run_id("run-1");
        let second = service
            .register_singleton(folder.clone(), "build".into(), "run-1".into())
            .unwrap();
        service.release_singleton(&folder, "build", &first);
        assert!(service
            .register_singleton(folder.clone(), "build".into(), "run-3".into())
            .is_err());
        service.release_singleton(&folder, "build", &second);
        service
            .register_singleton(folder, "build".into(), "run-3".into())
            .unwrap();
    }

    #[test]
    fn loads_tasks_jsonc_with_comments_and_trailing_commas() {
        let root = temp_root("jsonc");
        let axome_dir = root.join(".axome");
        fs::create_dir_all(&axome_dir).expect("axome dir created");
        let file_path = axome_dir.join("tasks.jsonc");
        fs::write(
            &file_path,
            r#"{
                // Comments are allowed
                "version": 1,
                "tasks": [
                    {
                        "id": "test",
                        "label": "Run Tests",
                        "command": "cargo test",
                    },
                ],
            }"#,
        )
        .expect("write tasks.jsonc");

        let service = TaskService::new();
        let tasks = service.load(&root).expect("loads tasks.jsonc");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, "test");
        assert_eq!(tasks[0].command, "cargo test");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn loads_legacy_tasks_json_fallback() {
        let root = temp_root("legacy");
        let axome_dir = root.join(".axome");
        fs::create_dir_all(&axome_dir).expect("axome dir created");
        let file_path = axome_dir.join("tasks.json");
        fs::write(
            &file_path,
            r#"{
                "version": 1,
                "tasks": [
                    {
                        "id": "legacy",
                        "label": "Legacy Task",
                        "command": "echo legacy"
                    }
                ]
            }"#,
        )
        .expect("write tasks.json");

        let service = TaskService::new();
        let tasks = service.load(&root).expect("loads tasks.json");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, "legacy");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn prefers_tasks_jsonc_over_tasks_json() {
        let root = temp_root("precedence");
        let axome_dir = root.join(".axome");
        fs::create_dir_all(&axome_dir).expect("axome dir created");
        fs::write(
            axome_dir.join("tasks.jsonc"),
            r#"{
                "version": 1,
                "tasks": [{ "id": "jsonc", "label": "JSONC", "command": "echo jsonc" }]
            }"#,
        )
        .expect("write tasks.jsonc");
        fs::write(
            axome_dir.join("tasks.json"),
            r#"{
                "version": 1,
                "tasks": [{ "id": "json", "label": "JSON", "command": "echo json" }]
            }"#,
        )
        .expect("write tasks.json");

        let service = TaskService::new();
        let tasks = service.load(&root).expect("loads tasks");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, "jsonc");
        let _ = fs::remove_dir_all(root);
    }
}
