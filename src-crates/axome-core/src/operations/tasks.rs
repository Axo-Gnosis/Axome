use crate::errors::ApiError;
use crate::host::Host;
use crate::services::completed_runs::RunIdentity;
use crate::services::env::EnvironmentService;
use crate::services::folders::resolve_folder;
use crate::services::pty::{validate_dimensions, CompletedRunSink, PtyViewSubscriber};
use crate::services::runs::RunKind;
use crate::services::settings_resolution::resolve_effective_settings_for_folder_path;
use crate::services::shells;
use axome_protocol::task::TaskDefinition;
use std::sync::Arc;

impl Host {
    /// Return the parsed task list for a folder. Idempotently wires up
    /// the file watcher so callers receive task-change events when the
    /// folder's `.axome/tasks.jsonc` is modified externally.
    pub fn tasks_list(&self, folder_path: String) -> Result<Vec<TaskDefinition>, ApiError> {
        let folder = resolve_folder(&folder_path)?;

        // Watcher setup is best-effort; a failure must not block task listing.
        if let Err(error) = self.tasks.watch(Arc::clone(&self.events), &folder) {
            tracing::warn!(
                "tasks watcher for {} failed to start: {}",
                folder.display(),
                error
            );
        }

        self.tasks.load(&folder).map_err(ApiError::Internal)
    }

    pub fn tasks_start(
        &self,
        run_id: String,
        folder_path: String,
        task_id: String,
        active_file_path: Option<String>,
        cols: u16,
        rows: u16,
        subscriber: Option<PtyViewSubscriber>,
    ) -> Result<Option<u64>, ApiError> {
        validate_dimensions(cols, rows).map_err(ApiError::InvalidArgument)?;
        let folder = resolve_folder(&folder_path)?;
        let kind = RunKind::Task {
            task_id: task_id.clone(),
        };
        let expected = RunIdentity {
            folder: folder.clone(),
            kind: kind.clone(),
        };
        self.runs.with_start(&run_id, |runs| {
            if let Some(token) = runs.reuse(
                &run_id,
                &expected,
                &self.pty,
                subscriber.as_ref(),
                cols,
                rows,
            )? {
                return Ok(token);
            }
            let completed = runs.reserve(&run_id, folder.clone(), kind);
            let result = self.spawn_task(
                run_id.clone(),
                folder,
                task_id,
                active_file_path,
                cols,
                rows,
                subscriber,
                completed,
            );
            // A PTY error after spawn retains the run and singleton so a
            // routed stop can reap a child whose startup cleanup did not finish.
            if matches!(
                &result,
                Err(ApiError::RunLaunchRejected(_) | ApiError::InvalidArgument(_))
            ) {
                runs.abort(&run_id);
            }
            result
        })
    }

    fn spawn_task(
        &self,
        run_id: String,
        folder: std::path::PathBuf,
        task_id: String,
        active_file_path: Option<String>,
        cols: u16,
        rows: u16,
        subscriber: Option<PtyViewSubscriber>,
        completed: Option<CompletedRunSink>,
    ) -> Result<Option<u64>, ApiError> {
        let task = self
            .tasks
            .find(&folder, &task_id)
            .map_err(ApiError::RunLaunchRejected)?
            .ok_or_else(|| ApiError::RunLaunchRejected(format!("Task not found: {task_id}")))?;

        let base_env = self.folder_env(&folder);
        let resolved = self
            .tasks
            .resolve(&task, &folder, active_file_path.as_deref(), &base_env);

        // Always shell-wrap so pipes, globs, `&&`, and quoted args work
        // exactly as a user would type them in their own terminal.
        let environment = EnvironmentService::current();
        let (shell, args, env) = if let Some(name) = task.shell.as_deref() {
            let effective = resolve_effective_settings_for_folder_path(&self.dirs, Some(&folder));
            // Keep the task resolver's expanded values above the preset layer.
            let task_env: Vec<_> = task
                .env
                .iter()
                .flat_map(|env| env.keys())
                .filter_map(|key| {
                    resolved
                        .env
                        .get(key)
                        .map(|value| (key.clone(), value.clone()))
                })
                .collect();
            let mut launch = shells::resolve(
                &effective.settings.shell,
                Some(name),
                resolved.env,
                &environment.detected_shell,
            )
            .map_err(ApiError::RunLaunchRejected)?;
            let script = match launch.startup {
                Some(startup) => format!("{startup}\n{}", resolved.command),
                None => resolved.command,
            };
            launch.args.extend(["-c".into(), script]);
            launch.env.extend(task_env);
            (launch.cmd, launch.args, launch.env)
        } else {
            (
                environment.detected_shell.clone(),
                vec!["-c".into(), resolved.command],
                resolved.env,
            )
        };
        let shell_args: Vec<&str> = args.iter().map(String::as_str).collect();
        let cwd = resolved.cwd.to_string_lossy().into_owned();

        let on_exit = if task.singleton {
            let lease = self
                .tasks
                .register_singleton(folder.clone(), task_id.clone(), run_id.clone())
                .map_err(ApiError::RunLaunchRejected)?;
            let tasks = self.tasks.clone();
            let singleton_folder = folder.clone();
            let singleton_task_id = task_id.clone();
            Some(Box::new(move |_: &str, _: Option<i32>| {
                tasks.release_singleton(&singleton_folder, &singleton_task_id, &lease);
            }) as Box<dyn FnOnce(&str, Option<i32>) + Send>)
        } else {
            None
        };

        let result = self.pty.spawn(
            run_id.clone(),
            &folder,
            &shell,
            &shell_args,
            Some(&cwd),
            Some(&env),
            cols,
            rows,
            subscriber,
            on_exit,
            completed,
        );
        if matches!(
            &result,
            Err(ApiError::RunLaunchRejected(_) | ApiError::InvalidArgument(_))
        ) {
            self.tasks.release_singleton_by_run_id(&run_id);
        }
        result
    }

    pub fn tasks_stop(&self, run_id: String, folder_path: String) -> Result<(), ApiError> {
        let folder = resolve_folder(&folder_path)?;
        self.runs.with_run(&run_id, |runs| {
            runs.stop(&run_id, &folder, false, &self.pty)?;
            self.forget_run(&run_id);
            Ok(())
        })
    }
}
