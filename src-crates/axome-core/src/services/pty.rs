use crate::errors::ApiError;
use crate::events::EventSink;
use crate::services::completed_runs::CompletedRun;
use crate::services::env::EnvironmentService;
use axome_protocol::pty::{PtyEvent, PtyReplay};
use axome_protocol::rpc::PtyCursor;
use parking_lot::{Condvar, Mutex};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{error, info, warn};

const PTY_READ_BUF_SIZE: usize = 64 * 1024;
const OUTPUT_FLUSH_INTERVAL: Duration = Duration::from_millis(16);
const RETAINED_OUTPUT_CAP: usize = 8 * 1024 * 1024;
/// Coalescing ceiling for one retained output chunk. Trimming then drops whole
/// chunks off the front instead of memmoving the entire window every flush.
const RETAINED_CHUNK_CAP: usize = 256 * 1024;
static NEXT_ATTACHMENT: AtomicU64 = AtomicU64::new(1);
static NEXT_CHILD: AtomicU64 = AtomicU64::new(1);
pub(crate) const PROCESS_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Variables naming the emulator Axome was launched from; every Axome PTY renders in xterm.js instead.
const HOST_TERMINAL_VARS: &[&str] = &[
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "LC_TERMINAL",
    "LC_TERMINAL_VERSION",
    "KITTY_WINDOW_ID",
    "KITTY_PID",
    "GHOSTTY_RESOURCES_DIR",
    "GHOSTTY_BIN_DIR",
    "GHOSTTY_SHELL_FEATURES",
    "WEZTERM_PANE",
    "WEZTERM_EXECUTABLE",
    "WEZTERM_UNIX_SOCKET",
    "ITERM_SESSION_ID",
    "VSCODE_PID",
    "ALACRITTY_WINDOW_ID",
    "ALACRITTY_SOCKET",
    "WT_SESSION",
    "KONSOLE_VERSION",
    "VTE_VERSION",
    "WINDOWID",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ZELLIJ",
    "ZELLIJ_SESSION_NAME",
];

/// OS wait acknowledgement, independent of transcript/event finalization.
#[derive(Default)]
pub(crate) struct ChildExit {
    pub(crate) result: Mutex<Option<Result<Option<i32>, String>>>,
    pub(crate) changed: Condvar,
}

impl ChildExit {
    pub(crate) fn result(&self) -> Option<Result<Option<i32>, String>> {
        self.result.lock().clone()
    }

    fn wait(&self) -> Result<Option<i32>, String> {
        let mut result = self.result.lock();
        while result.is_none() {
            self.changed.wait(&mut result);
        }
        result.as_ref().expect("wait completed").clone()
    }

    fn pause_until(&self, deadline: Instant) {
        let mut result = self.result.lock();
        if result.is_none() {
            self.changed.wait_until(&mut result, deadline);
        } else {
            drop(result);
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
    }
}

#[cfg(unix)]
pub(crate) fn signal_process(target: libc::pid_t, signal: libc::c_int) -> Result<(), String> {
    if target == 0 || target == -1 || (target < 0 && -target == unsafe { libc::getpgrp() }) {
        return Err("Refusing to signal Axome's own process group".to_string());
    }
    if unsafe { libc::kill(target, signal) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(format!("Failed to signal process {target}: {error}"))
    }
}

#[cfg(unix)]
pub(crate) fn groups_terminated(groups: &[libc::pid_t]) -> Result<bool, String> {
    for &group in groups {
        if group <= 1 || group == unsafe { libc::getpgrp() } {
            return Err("Refusing to inspect Axome's own process group".to_string());
        }
        if unsafe { libc::kill(-group, 0) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                continue;
            }
            return Err(format!("Failed to inspect process group {group}: {error}"));
        }
        #[cfg(target_os = "linux")]
        {
            // An orphan zombie cannot access the checkout. The recorded leader
            // still requires its separate successful OS wait acknowledgement.
            for entry in std::fs::read_dir("/proc").map_err(|error| error.to_string())? {
                let entry = entry.map_err(|error| error.to_string())?;
                if entry
                    .file_name()
                    .to_str()
                    .is_none_or(|name| name.parse::<u32>().is_err())
                {
                    continue;
                }
                let stat = match std::fs::read_to_string(entry.path().join("stat")) {
                    Ok(stat) => stat,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(format!("Failed to inspect process group: {error}")),
                };
                let (_, fields) = stat.rsplit_once(')').ok_or("Invalid /proc process stat")?;
                let mut fields = fields.split_whitespace();
                let state = fields.next().ok_or("Missing /proc process state")?;
                let process_group = fields
                    .nth(1)
                    .ok_or("Missing /proc process group")?
                    .parse::<libc::pid_t>()
                    .map_err(|error| error.to_string())?;
                if process_group == group && state != "Z" && state != "X" {
                    return Ok(false);
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        return Ok(false);
    }
    Ok(true)
}

/// Signal only the recorded leader and known child groups, then prove reaping
/// and group termination. A wait error is never an exit acknowledgement.
#[cfg(unix)]
pub(crate) fn stop_process(
    pid: Option<u32>,
    groups: &[libc::pid_t],
    exit: &ChildExit,
    deadline: Instant,
    mut poll_exit: impl FnMut(),
) -> Result<(), String> {
    let pid = pid
        .and_then(|pid| libc::pid_t::try_from(pid).ok())
        .filter(|pid| *pid > 1)
        .ok_or("Missing PTY/LSP child identity")?;
    let deadline = deadline.min(Instant::now() + PROCESS_STOP_TIMEOUT);
    poll_exit();
    match exit.result() {
        Some(Err(error)) => return Err(error),
        Some(Ok(_)) if groups_terminated(groups)? => return Ok(()),
        _ => {}
    }
    if Instant::now() >= deadline {
        return Err(format!("Timed out waiting for child {pid} to exit"));
    }
    const TERM_GRACE: Duration = if cfg!(test) {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(1)
    };
    let graceful = deadline.min(Instant::now() + TERM_GRACE);
    for signal in [libc::SIGTERM, libc::SIGKILL] {
        poll_exit();
        {
            // The reaper also takes this latch before try_wait/wait. Once it
            // acknowledges exit, the numeric PID must never be signalled again.
            let result = exit.result.lock();
            if let Some(Err(error)) = result.as_ref() {
                return Err(error.clone());
            }
            for &group in groups {
                if group <= 1 {
                    return Err(format!("Invalid child process group: {group}"));
                }
                signal_process(-group, signal)?;
            }
            if result.is_none() {
                signal_process(pid, signal)?;
            }
        }
        let phase_deadline = if signal == libc::SIGTERM {
            graceful
        } else {
            deadline
        };
        loop {
            poll_exit();
            match exit.result() {
                Some(Err(error)) => return Err(error),
                Some(Ok(_)) if groups_terminated(groups)? => return Ok(()),
                _ => {}
            }
            if Instant::now() >= phase_deadline {
                break;
            }
            exit.pause_until(phase_deadline.min(Instant::now() + Duration::from_millis(20)));
        }
    }
    Err(format!(
        "Timed out waiting for child {pid} and its process groups to exit"
    ))
}

/// Receives a finished retained transcript. Called outside PTY/stream locks.
pub type CompletedRunSink = Arc<dyn Fn(CompletedRun) + Send + Sync>;

fn next_attachment() -> u64 {
    NEXT_ATTACHMENT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
            next.checked_add(1)
        })
        .expect("PTY attachment sequence overflow")
}

pub fn validate_dimensions(cols: u16, rows: u16) -> Result<(), String> {
    if cols == 0 || rows == 0 {
        return Err("PTY dimensions must be positive".into());
    }
    Ok(())
}

#[derive(Clone)]
enum Payload {
    Output(Vec<u8>),
    Event(PtyEvent),
}

impl Payload {
    fn send_replay(
        self,
        sink: &EventSink<PtyReplay>,
        start_offset: u64,
        event_sequence: u64,
    ) -> Result<(), String> {
        match self {
            Self::Output(bytes) => sink(PtyReplay::Output {
                start_offset,
                bytes,
            })
            .map_err(|_| "PTY replay channel closed while sending output".to_string()),
            Self::Event(event) => sink(PtyReplay::Event {
                sequence: event_sequence,
                event,
            })
            .map_err(|_| "PTY replay channel closed while sending event".to_string()),
        }
    }
}

struct Retained {
    start_offset: u64,
    event_sequence: u64,
    payload: Payload,
}

struct PtyStreamState {
    attachments: HashMap<u64, EventSink<PtyReplay>>,
    retained: Vec<Retained>,
    retained_bytes: usize,
    overflow_warned: bool,
    output_offset: u64,
    event_sequence: u64,
    /// Epoch milliseconds, set with `exit_code`.
    finished_at: Option<i64>,
    exit_code: Option<Option<i32>>,
}

impl PtyStreamState {
    fn retain(&mut self, start_offset: u64, event_sequence: u64, payload: Payload) {
        match payload {
            Payload::Output(bytes) => {
                self.retained_bytes += bytes.len();
                match self.retained.last_mut() {
                    Some(Retained {
                        payload: Payload::Output(retained),
                        start_offset: last_offset,
                        ..
                    }) if retained.len() + bytes.len() <= RETAINED_CHUNK_CAP => {
                        debug_assert_eq!(*last_offset + retained.len() as u64, start_offset);
                        retained.extend(bytes);
                    }
                    _ => self.retained.push(Retained {
                        start_offset,
                        event_sequence: 0,
                        payload: Payload::Output(bytes),
                    }),
                }
            }
            Payload::Event(event) => self.retained.push(Retained {
                start_offset: 0,
                event_sequence,
                payload: Payload::Event(event),
            }),
        }
        if self.retained_bytes > RETAINED_OUTPUT_CAP {
            if !self.overflow_warned {
                warn!("PTY retained output exceeded cap; trimming oldest output bytes");
                self.overflow_warned = true;
            }
            let mut excess = self.retained_bytes - RETAINED_OUTPUT_CAP;
            for entry in &mut self.retained {
                if excess == 0 {
                    break;
                }
                let Payload::Output(bytes) = &mut entry.payload else {
                    continue;
                };
                let trim = excess.min(bytes.len());
                if trim == bytes.len() {
                    bytes.clear();
                } else {
                    bytes.drain(..trim);
                }
                entry.start_offset += trim as u64;
                self.retained_bytes -= trim;
                excess -= trim;
            }
            self.retained.retain(
                |entry| !matches!(&entry.payload, Payload::Output(bytes) if bytes.is_empty()),
            );
        }
    }
}

/// Delivers and retains local output and lifecycle events in one order.
struct PtyStream {
    run_id: String,
    incarnation: uuid::Uuid,
    state: Mutex<PtyStreamState>,
}

impl PtyStream {
    fn new(run_id: String) -> Self {
        Self {
            run_id,
            incarnation: uuid::Uuid::new_v4(),
            state: Mutex::new(PtyStreamState {
                attachments: HashMap::new(),
                retained: Vec::new(),
                retained_bytes: 0,
                overflow_warned: false,
                output_offset: 0,
                event_sequence: 0,
                finished_at: None,
                exit_code: None,
            }),
        }
    }

    fn emit_output(&self, bytes: Vec<u8>) {
        self.emit_payload(Payload::Output(bytes));
    }

    fn emit(&self, event: PtyEvent) {
        self.emit_payload(Payload::Event(event));
    }

    fn emit_payload(&self, payload: Payload) {
        let mut state = self.state.lock();
        self.emit_payload_locked(&mut state, payload);
    }

    fn emit_payload_locked(&self, state: &mut PtyStreamState, payload: Payload) {
        let (start_offset, event_sequence) = match &payload {
            Payload::Output(bytes) => {
                let start_offset = state.output_offset;
                state.output_offset = state
                    .output_offset
                    .checked_add(bytes.len() as u64)
                    .expect("PTY output offset overflow");
                (start_offset, 0)
            }
            Payload::Event(_) => {
                state.event_sequence = state
                    .event_sequence
                    .checked_add(1)
                    .expect("PTY event sequence overflow");
                (0, state.event_sequence)
            }
        };

        state.attachments.retain(|_, sink| {
            if let Err(error) = payload
                .clone()
                .send_replay(sink, start_offset, event_sequence)
            {
                warn!(run_id = %self.run_id, %error, "PTY subscriber channel closed");
                return false;
            }
            true
        });
        state.retain(start_offset, event_sequence, payload);
    }

    fn complete(&self, code: Option<i32>) {
        let mut state = self.state.lock();
        state.finished_at = Some(chrono::Utc::now().timestamp_millis());
        state.exit_code = Some(code);
        self.emit_payload_locked(
            &mut state,
            Payload::Event(PtyEvent::Exit {
                run_id: self.run_id.clone(),
                code,
            }),
        );
    }

    fn detach(&self, token: u64) -> bool {
        self.state.lock().attachments.remove(&token).is_some()
    }

    fn emit_synced(
        &self,
        state: &PtyStreamState,
        sink: &EventSink<PtyReplay>,
    ) -> Result<(), String> {
        sink(PtyReplay::Event {
            sequence: state.event_sequence,
            event: PtyEvent::Synced {
                run_id: self.run_id.clone(),
                exited: state.exit_code.is_some(),
            },
        })
        .map_err(|_| "PTY event channel closed while syncing".to_string())
    }

    fn replay_to(
        &self,
        state: &PtyStreamState,
        sink: &EventSink<PtyReplay>,
        mut cursor: PtyCursor,
    ) -> Result<(), String> {
        let first_offset = state
            .retained
            .iter()
            .find_map(|entry| {
                matches!(&entry.payload, Payload::Output(bytes) if !bytes.is_empty())
                    .then_some(entry.start_offset)
            })
            .unwrap_or(state.output_offset);
        let end = PtyCursor {
            incarnation: Some(self.incarnation),
            output_offset: state.output_offset,
            event_sequence: state.event_sequence,
        };
        if let Some((reset, lost_bytes)) = cursor.resync(end, first_offset) {
            sink(PtyReplay::Reset {
                cursor: reset,
                lost_bytes,
            })?;
            cursor = reset;
        }
        for entry in &state.retained {
            match &entry.payload {
                Payload::Output(bytes) => {
                    let skip = cursor.output_offset.saturating_sub(entry.start_offset);
                    let skip = usize::try_from(skip).unwrap_or(usize::MAX).min(bytes.len());
                    if skip == bytes.len() {
                        continue;
                    }
                    let start = entry.start_offset + skip as u64;
                    Payload::Output(bytes[skip..].to_vec()).send_replay(sink, start, 0)?;
                    cursor.output_offset = entry.start_offset + bytes.len() as u64;
                }
                Payload::Event(event) => {
                    if entry.event_sequence <= cursor.event_sequence {
                        continue;
                    }
                    Payload::Event(event.clone()).send_replay(sink, 0, entry.event_sequence)?;
                    cursor.event_sequence = entry.event_sequence;
                }
            }
        }
        Ok(())
    }

    fn attach_from(&self, sink: EventSink<PtyReplay>, cursor: PtyCursor) -> Result<u64, String> {
        let mut state = self.state.lock();
        self.replay_to(&state, &sink, cursor)?;
        self.emit_synced(&state, &sink)?;
        let token = next_attachment();
        state.attachments.insert(token, sink);
        Ok(token)
    }

    fn is_completed(&self) -> bool {
        self.state.lock().exit_code.is_some()
    }

    fn exit_code(&self) -> Option<Option<i32>> {
        self.state.lock().exit_code
    }

    /// Copy retained history into a transcript for durable storage.
    fn snapshot_completed(&self) -> CompletedRun {
        let state = self.state.lock();
        let mut output_start = None;
        let mut output = Vec::with_capacity(state.retained_bytes);
        let mut events = Vec::new();
        for entry in &state.retained {
            match &entry.payload {
                Payload::Output(bytes) => {
                    output_start.get_or_insert(entry.start_offset);
                    output.extend_from_slice(bytes);
                }
                Payload::Event(event) => events.push((entry.event_sequence, event.clone())),
            }
        }
        CompletedRun {
            identity: None,
            run_id: self.run_id.clone(),
            incarnation: self.incarnation,
            exit_code: state.exit_code.flatten(),
            // A run without output starts where its output cursor ended.
            output_start: output_start.unwrap_or(state.output_offset),
            output,
            events,
        }
    }
}

/// Input handle pinned to one PTY incarnation.
pub struct LocalBackend {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
    pid: Option<u32>,
    exit: ChildExit,
    stop: Mutex<()>,
    #[cfg(unix)]
    groups: Mutex<Vec<libc::pid_t>>,
}

impl LocalBackend {
    fn poll_exit(&self) {
        let mut result = self.exit.result.lock();
        if result.is_some() {
            return;
        }
        let mut child = self.child.lock();
        let waited = match child.try_wait() {
            Ok(None) => return,
            Ok(Some(_)) => child.wait().map(|status| Some(status.exit_code() as i32)),
            Err(error) => Err(error),
        };
        // Publish immediately after OS wait, never after reader finalization.
        *result = Some(waited.map_err(|error| format!("Failed waiting for PTY child: {error}")));
        self.exit.changed.notify_all();
    }

    fn stop(&self, deadline: Instant) -> Result<(), String> {
        let _stop = self
            .stop
            .try_lock_until(deadline)
            .ok_or("Timed out waiting for an already-stopping PTY child")?;
        #[cfg(unix)]
        {
            let mut groups = self.groups.lock();
            if groups.is_empty() && matches!(self.exit.result(), Some(Ok(_))) {
                return Ok(());
            }
            if let Some(group) = self.master.lock().process_group_leader() {
                if !groups.contains(&group) {
                    groups.push(group);
                }
            }
            let stopped =
                stop_process(self.pid, &groups, &self.exit, deadline, || self.poll_exit());
            if stopped.is_ok() {
                groups.clear();
            }
            stopped
        }
        #[cfg(not(unix))]
        {
            if self.exit.result().is_none() {
                self.child
                    .lock()
                    .kill()
                    .map_err(|error| error.to_string())?;
            }
            while self.exit.result().is_none() && Instant::now() < deadline {
                self.poll_exit();
                self.exit
                    .pause_until(deadline.min(Instant::now() + Duration::from_millis(20)));
            }
            self.exit
                .result()
                .ok_or("Timed out waiting for PTY child")?
                .map(|_| ())
        }
    }

    fn has_exited(&self) -> bool {
        if !matches!(self.exit.result(), Some(Ok(_))) {
            return false;
        }
        #[cfg(unix)]
        {
            let mut groups = self.groups.lock();
            if !groups.is_empty() {
                if let Some(group) = self.master.lock().process_group_leader() {
                    if !groups.contains(&group) {
                        groups.push(group);
                    }
                }
            }
            if groups_terminated(&groups).unwrap_or(false) {
                groups.clear();
                return true;
            }
            false
        }
        #[cfg(not(unix))]
        true
    }
}

struct PendingPtyExit {
    run_id: String,
    root: PathBuf,
    backend: Arc<LocalBackend>,
}

impl LocalBackend {
    pub fn write(&self, data: &[u8]) -> Result<(), String> {
        let mut writer = self.writer.lock();
        writer
            .write_all(data)
            .map_err(|error| format!("PTY write failed: {error}"))?;
        writer
            .flush()
            .map_err(|error| format!("PTY flush failed: {error}"))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        self.master
            .lock()
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| format!("PTY resize failed: {error}"))
    }
}

/// State of a known run. Absence means the run is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtyRunState {
    Live,
    Completed(Option<i32>),
}

/// Stable incarnation. Removing the map entry retires this slot; slow startup
/// cannot publish into another run with the same ID.
struct RunEntry {
    state: Mutex<RunEntryState>,
}

struct RunEntryState {
    project_root: Option<PathBuf>,
    run: RunSlot,
    listed: bool,
}

enum RunSlot {
    Reserved,
    Local(Arc<LocalRun>),
    Retired,
}

impl RunEntry {
    fn local(&self) -> Option<Arc<LocalRun>> {
        match &self.state.lock().run {
            RunSlot::Local(run) => Some(Arc::clone(run)),
            _ => None,
        }
    }

    fn stop(&self, deadline: Instant) -> Result<(), String> {
        // A pending write or stop must not hold the run entry lock.
        if let Some(run) = self.local() {
            run.stop(deadline)?;
        }
        Ok(())
    }
}

struct LocalRun {
    backend: Arc<LocalBackend>,
    shutdown: AtomicBool,
    finalized: AtomicBool,
    stream: PtyStream,
    #[cfg(test)]
    stop_hook: Mutex<Option<Box<dyn Fn() -> Result<(), String> + Send>>>,
}

impl LocalRun {
    fn fence(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.finalized.store(true, Ordering::Release);
    }

    fn stop(&self, deadline: Instant) -> Result<(), String> {
        #[cfg(test)]
        if let Some(hook) = self.stop_hook.lock().as_ref() {
            hook()?;
        }
        self.backend.stop(deadline)?;
        self.fence();
        Ok(())
    }

    fn available_for_input(&self) -> bool {
        !self.stream.is_completed() && !self.shutdown.load(Ordering::Acquire)
    }
}

/// PTY service managing live runs and completed retained transcripts.
pub struct PtyService {
    runs: Arc<PtyRuns>,
    pending_exits: Arc<Mutex<HashMap<u64, Arc<PendingPtyExit>>>>,
    #[cfg(test)]
    pub(crate) startup_hook: Mutex<Option<Arc<dyn Fn(&str, Option<u32>) + Send + Sync>>>,
}

struct PtyRuns {
    entries: Mutex<HashMap<String, Arc<RunEntry>>>,
    on_live_change: Box<dyn Fn() + Send + Sync>,
}

struct StartupReservation<'a> {
    runs: &'a PtyRuns,
    run_id: &'a str,
    entry: Arc<RunEntry>,
}

impl Drop for StartupReservation<'_> {
    fn drop(&mut self) {
        // Publication replaces Reserved. A failed start removes only its own
        // incarnation; a newer run with the same ID is never disturbed.
        let mut state = self.entry.state.lock();
        let mut entries = self.runs.entries.lock();
        if entries
            .get(self.run_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.entry))
            && matches!(state.run, RunSlot::Reserved)
        {
            state.run = RunSlot::Retired;
            entries.remove(self.run_id);
        }
    }
}

impl PtyRuns {
    fn reserve(&self, run_id: &str) -> Result<Arc<RunEntry>, String> {
        let mut runs = self.entries.lock();
        if runs.contains_key(run_id) {
            return Err(format!("PTY run already exists: {run_id}"));
        }
        let entry = Arc::new(RunEntry {
            state: Mutex::new(RunEntryState {
                project_root: None,
                run: RunSlot::Reserved,
                listed: false,
            }),
        });
        runs.insert(run_id.to_string(), Arc::clone(&entry));
        Ok(entry)
    }

    fn entry(&self, run_id: &str) -> Result<Arc<RunEntry>, String> {
        self.entries
            .lock()
            .get(run_id)
            .cloned()
            .ok_or_else(|| format!("No PTY run: {run_id}"))
    }

    fn snapshot(&self) -> Vec<(String, Arc<RunEntry>)> {
        self.entries
            .lock()
            .iter()
            .map(|(id, entry)| (id.clone(), Arc::clone(entry)))
            .collect()
    }

    fn publish(
        &self,
        run_id: &str,
        entry: &Arc<RunEntry>,
        run: Arc<LocalRun>,
    ) -> Result<(), String> {
        {
            let mut state = entry.state.lock();
            let runs = self.entries.lock();
            if !runs
                .get(run_id)
                .is_some_and(|current| Arc::ptr_eq(current, entry))
                || !matches!(state.run, RunSlot::Reserved)
            {
                return Err(format!("PTY startup cancelled: {run_id}"));
            }
            state.run = RunSlot::Local(run);
            state.listed = true;
        }
        (self.on_live_change)();
        Ok(())
    }

    fn unlist(&self, entry: &RunEntry) {
        let was_listed = std::mem::take(&mut entry.state.lock().listed);
        if was_listed {
            (self.on_live_change)();
        }
    }

    fn retire(&self, run_id: &str, entry: &Arc<RunEntry>) -> Option<RunSlot> {
        let (run, was_listed) = {
            let mut state = entry.state.lock();
            let mut runs = self.entries.lock();
            if !runs
                .get(run_id)
                .is_some_and(|current| Arc::ptr_eq(current, entry))
            {
                return None;
            }
            runs.remove(run_id);
            (
                std::mem::replace(&mut state.run, RunSlot::Retired),
                std::mem::take(&mut state.listed),
            )
        };
        if was_listed {
            (self.on_live_change)();
        }
        Some(run)
    }
}

impl PtyService {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_live_change(|| {})
    }

    /// The callback runs synchronously after local liveness changes, outside PTY locks.
    pub(crate) fn with_live_change(on_live_change: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            runs: Arc::new(PtyRuns {
                entries: Mutex::default(),
                on_live_change: Box::new(on_live_change),
            }),
            pending_exits: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            startup_hook: Mutex::new(None),
        }
    }

    fn local(&self, run_id: &str) -> Result<Arc<LocalRun>, String> {
        self.runs
            .entry(run_id)?
            .local()
            .ok_or_else(|| format!("No active PTY run: {run_id}"))
    }

    #[cfg(test)]
    pub(crate) fn set_stop_hook(
        &self,
        id: &str,
        hook: impl Fn() -> Result<(), String> + Send + 'static,
    ) {
        *self.local(id).unwrap().stop_hook.lock() = Some(Box::new(hook));
    }

    /// Duplicate IDs are rejected without touching the existing process.
    pub(crate) fn spawn(
        &self,
        run_id: String,
        project_root: &Path,
        cmd: &str,
        args: &[&str],
        cwd: Option<&str>,
        env: Option<&HashMap<String, String>>,
        cols: u16,
        rows: u16,
        on_exit: Option<Box<dyn FnOnce(&str, Option<i32>) + Send>>,
        completed: Option<CompletedRunSink>,
    ) -> Result<(), ApiError> {
        validate_dimensions(cols, rows).map_err(ApiError::RunLaunchRejected)?;
        let project_root = project_root.canonicalize().map_err(|error| {
            ApiError::RunLaunchRejected(format!("Failed to resolve PTY project folder: {error}"))
        })?;
        let entry = self
            .runs
            .reserve(&run_id)
            .map_err(ApiError::InvalidArgument)?;
        entry.state.lock().project_root = Some(project_root.clone());
        let reservation = StartupReservation {
            runs: &self.runs,
            run_id: &run_id,
            entry: Arc::clone(&entry),
        };
        #[cfg(test)]
        let hook = self.startup_hook.lock().clone();
        #[cfg(test)]
        if let Some(hook) = hook {
            hook(&run_id, None);
        }
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| ApiError::RunLaunchRejected(format!("Failed to open PTY: {error}")))?;
        // Resolve all fallible PTY handles before there is a child to orphan.
        let writer = pair.master.take_writer().map_err(|error| {
            ApiError::RunLaunchRejected(format!("Failed to get PTY writer: {error}"))
        })?;
        let mut reader = pair.master.try_clone_reader().map_err(|error| {
            ApiError::RunLaunchRejected(format!("Failed to clone PTY reader: {error}"))
        })?;

        let mut cmd_builder = CommandBuilder::new(cmd);
        cmd_builder.env_clear();
        for arg in args {
            cmd_builder.arg(arg);
        }
        if let Some(cwd) = cwd {
            cmd_builder.cwd(cwd);
        }
        if let Some(env_map) = env {
            for (key, value) in env_map {
                cmd_builder.env(key, value);
            }
        } else {
            for (key, value) in &EnvironmentService::current().base {
                cmd_builder.env(key, value);
            }
        }
        for key in HOST_TERMINAL_VARS {
            cmd_builder.env_remove(key);
        }
        cmd_builder.env("TERM", "xterm-256color");
        cmd_builder.env("COLORTERM", "truecolor");

        let child = pair.slave.spawn_command(cmd_builder).map_err(|error| {
            ApiError::RunLaunchRejected(format!("Failed to spawn process: {error}"))
        })?;
        let pid = child.process_id();
        #[cfg(unix)]
        let leader_group = pid.and_then(|pid| {
            let group = unsafe { libc::getpgid(pid as libc::pid_t) };
            (group > 1).then_some(group)
        });
        let backend = Arc::new(LocalBackend {
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            child: Mutex::new(child),
            pid,
            exit: ChildExit::default(),
            stop: Mutex::new(()),
            #[cfg(unix)]
            groups: Mutex::new(leader_group.into_iter().collect()),
        });
        let child_id = NEXT_CHILD.fetch_add(1, Ordering::Relaxed);
        self.pending_exits.lock().insert(
            child_id,
            Arc::new(PendingPtyExit {
                run_id: run_id.clone(),
                root: project_root,
                backend: Arc::clone(&backend),
            }),
        );
        #[cfg(test)]
        let hook = self.startup_hook.lock().clone();
        #[cfg(test)]
        if let Some(hook) = hook {
            hook(&run_id, pid);
        }
        let reaper = Arc::clone(&backend);
        let pending_exits = Arc::clone(&self.pending_exits);
        if let Err(error) = std::thread::Builder::new()
            .name(format!("pty-wait-{run_id}"))
            .spawn(move || loop {
                reaper.poll_exit();
                match reaper.exit.result() {
                    Some(Err(_)) => break,
                    Some(Ok(_)) if reaper.has_exited() => {
                        pending_exits.lock().remove(&child_id);
                        break;
                    }
                    _ => {}
                }
                std::thread::sleep(Duration::from_millis(20));
            })
        {
            let stopped = backend.stop(Instant::now() + PROCESS_STOP_TIMEOUT);
            if stopped.is_ok() {
                self.pending_exits.lock().remove(&child_id);
            }
            return Err(ApiError::Pty(format!(
                "Failed to spawn PTY wait thread: {error}; cleanup: {stopped:?}"
            )));
        }

        let local = Arc::new(LocalRun {
            backend: Arc::clone(&backend),
            shutdown: AtomicBool::new(false),
            finalized: AtomicBool::new(false),
            stream: PtyStream::new(run_id.clone()),
            #[cfg(test)]
            stop_hook: Mutex::default(),
        });
        // The reader waits for publication; OS reaping is independent of reads.
        let (start_tx, start_rx) = std::sync::mpsc::sync_channel::<()>(0);

        let run_id_for_thread = run_id.clone();
        let runs_for_thread = Arc::clone(&self.runs);
        let entry_for_thread = Arc::clone(&entry);
        let local_for_thread = Arc::clone(&local);

        let started = std::thread::Builder::new()
            .name(format!("pty-reader-{run_id}"))
            .spawn(move || {
                if start_rx.recv().is_err() {
                    return;
                }
                let mut buf = [0u8; PTY_READ_BUF_SIZE];
                let pending: Arc<Mutex<Vec<u8>>> =
                    Arc::new(Mutex::new(Vec::with_capacity(64 * 1024)));
                let flusher_stop = Arc::new(AtomicBool::new(false));

                let pending_for_flusher = Arc::clone(&pending);
                let flusher_stop_inner = Arc::clone(&flusher_stop);
                let local_for_flusher = Arc::clone(&local_for_thread);
                let flusher_handle = std::thread::Builder::new()
                    .name(format!("pty-flusher-{run_id_for_thread}"))
                    .spawn(move || loop {
                        std::thread::sleep(OUTPUT_FLUSH_INTERVAL);
                        let bytes = {
                            let mut pending = pending_for_flusher.lock();
                            (!pending.is_empty()).then(|| std::mem::take(&mut *pending))
                        };
                        if let Some(bytes) = bytes {
                            local_for_flusher.stream.emit_output(bytes);
                        }
                        if flusher_stop_inner.load(Ordering::Relaxed) {
                            break;
                        }
                    })
                    .map(Some)
                    .unwrap_or_else(|error| {
                        error!("Failed to spawn PTY flusher thread: {error}");
                        None
                    });

                loop {
                    if local_for_thread.shutdown.load(Ordering::Relaxed) {
                        info!("PTY shutdown requested for {run_id_for_thread}");
                        break;
                    }
                    match reader.read(&mut buf) {
                        Ok(0) => {
                            info!("PTY reader EOF for {run_id_for_thread}");
                            break;
                        }
                        Ok(n) => pending.lock().extend_from_slice(&buf[..n]),
                        Err(error) => {
                            if local_for_thread.shutdown.load(Ordering::Relaxed) {
                                info!(
                                    "PTY read loop stopped during shutdown for {run_id_for_thread}"
                                );
                            } else {
                                error!("PTY read error for {run_id_for_thread}: {error}");
                                local_for_thread.stream.emit(PtyEvent::Error {
                                    run_id: run_id_for_thread.clone(),
                                    message: error.to_string(),
                                });
                            }
                            break;
                        }
                    }
                }

                // Flush the output tail before assigning the Exit event sequence.
                flusher_stop.store(true, Ordering::Release);
                if let Some(handle) = flusher_handle {
                    if let Err(error) = handle.join() {
                        warn!("PTY flusher thread panicked: {error:?}");
                    }
                }

                let exit_code = match local_for_thread.backend.exit.wait() {
                    Ok(code) => code,
                    Err(error) => {
                        warn!("Failed waiting for PTY child {run_id_for_thread}: {error}");
                        None
                    }
                };

                if local_for_thread.finalized.swap(true, Ordering::AcqRel) {
                    info!("Skipping duplicate PTY finalization for {run_id_for_thread}");
                    return;
                }
                if let Some(callback) = on_exit {
                    callback(&run_id_for_thread, exit_code);
                }

                local_for_thread.stream.complete(exit_code);
                // Unlist only after the archive exists, so a client refetching on
                // the liveness change already sees the finished run.
                if let Some(archive) = completed {
                    archive(local_for_thread.stream.snapshot_completed());
                    info!("PTY {run_id_for_thread} exited; transcript stored");
                    runs_for_thread.retire(&run_id_for_thread, &entry_for_thread);
                } else {
                    runs_for_thread.unlist(&entry_for_thread);
                    info!("PTY {run_id_for_thread} exited; retaining transcript");
                }
            });
        if let Err(error) = started {
            let stopped = backend.stop(Instant::now() + PROCESS_STOP_TIMEOUT);
            if stopped.is_ok() {
                self.pending_exits.lock().remove(&child_id);
            }
            return Err(ApiError::Pty(format!(
                "Failed to spawn reader thread: {error}; cleanup: {stopped:?}"
            )));
        }
        if let Err(error) = self.runs.publish(&run_id, &entry, Arc::clone(&local)) {
            local.fence();
            let stopped = backend.stop(Instant::now() + PROCESS_STOP_TIMEOUT);
            if stopped.is_ok() {
                self.pending_exits.lock().remove(&child_id);
            }
            return Err(ApiError::Pty(format!("{error}; cleanup: {stopped:?}")));
        }
        drop(reservation);
        local.stream.emit(PtyEvent::Started { run_id, pid });
        let _ = start_tx.send(());

        Ok(())
    }

    /// Detach a single cursor-aware attachment without affecting other subscribers.
    pub fn detach_attachment(&self, run_id: &str, token: u64) -> Result<bool, String> {
        Ok(self.local(run_id)?.stream.detach(token))
    }

    /// Attach a cursor-aware subscriber to a retained run.
    ///
    /// Reset, replay, Synced, and live deliveries all use one ordered sink while
    /// stream state is locked. The sink may therefore update its cursor from
    /// each delivery without sampling mutable PTY state after the send.
    pub(crate) fn attach_from(
        &self,
        run_id: &str,
        sink: EventSink<PtyReplay>,
        cursor: PtyCursor,
    ) -> Result<u64, String> {
        let local = self.local(run_id)?;
        if local.shutdown.load(Ordering::Acquire) {
            return Err(format!("PTY run was retired: {run_id}"));
        }
        local.stream.attach_from(sink, cursor)
    }

    #[cfg(test)]
    pub(crate) fn cursor(&self, run_id: &str) -> Option<PtyCursor> {
        self.local(run_id).ok().map(|local| {
            let state = local.stream.state.lock();
            PtyCursor {
                incarnation: Some(local.stream.incarnation),
                output_offset: state.output_offset,
                event_sequence: state.event_sequence,
            }
        })
    }

    pub fn run_state(&self, run_id: &str) -> Option<PtyRunState> {
        let local = self.local(run_id).ok()?;
        Some(
            local
                .stream
                .exit_code()
                .map_or(PtyRunState::Live, PtyRunState::Completed),
        )
    }

    /// Finish time and exit code of a retained local run that already exited.
    pub(crate) fn finished(&self, run_id: &str) -> Option<(i64, Option<i32>)> {
        let local = self.local(run_id).ok()?;
        let state = local.stream.state.lock();
        Some((state.finished_at?, state.exit_code?))
    }

    /// End a live local process without retiring its run: the reader then
    /// publishes the exit and output tail as for a natural exit.
    pub(crate) fn finish(&self, run_id: &str) -> Result<(), String> {
        match self.local(run_id) {
            Ok(local) => local.backend.stop(Instant::now() + PROCESS_STOP_TIMEOUT),
            Err(_) => Ok(()),
        }
    }

    /// Write shell startup input before any stream has attached.
    pub(crate) fn write(&self, run_id: &str, data: &[u8]) -> Result<(), String> {
        let local = self.local(run_id)?;
        if !local.available_for_input() {
            return Err(format!("No active PTY run: {run_id}"));
        }
        local.backend.write(data)
    }

    /// Validate the token and capture its backend together. An already admitted
    /// operation can only reach that incarnation, never a replacement.
    pub fn attachment_backend(
        &self,
        run_id: &str,
        token: u64,
    ) -> Result<Arc<LocalBackend>, String> {
        let local = self.local(run_id)?;
        let state = local.stream.state.lock();
        if !state.attachments.contains_key(&token)
            || state.exit_code.is_some()
            || local.shutdown.load(Ordering::Acquire)
        {
            return Err(format!("No active PTY attachment: {run_id}"));
        }
        Ok(local.backend.clone())
    }

    /// Stop and retire a run explicitly.
    pub(crate) fn kill(&self, run_id: &str) -> Result<(), String> {
        self.kill_until(run_id, Instant::now() + PROCESS_STOP_TIMEOUT)
    }

    fn kill_until(&self, run_id: &str, deadline: Instant) -> Result<(), String> {
        if let Ok(entry) = self.runs.entry(run_id) {
            entry.stop(deadline)?;
            self.runs.retire(run_id, &entry);
        }
        // An earlier stop/discard may have retired the active entry already.
        let pending: Vec<_> = self
            .pending_exits
            .lock()
            .iter()
            .filter(|(_, pending)| pending.run_id == run_id)
            .map(|(id, pending)| (*id, Arc::clone(pending)))
            .collect();
        for (id, pending) in pending {
            pending.backend.stop(deadline)?;
            self.pending_exits.lock().remove(&id);
        }
        info!("PTY run {run_id} stopped and reaped");
        Ok(())
    }

    /// Called under Host's exclusive admission. Project association, not task
    /// cwd or current subscriber ownership, selects all retained incarnations.
    /// Report only entries removed by this drain, even if it cannot finish.
    pub(crate) fn drain_roots(
        &self,
        roots: &[PathBuf],
        deadline: Instant,
    ) -> (Vec<String>, Result<(), String>) {
        let deadline = deadline.min(Instant::now() + PROCESS_STOP_TIMEOUT);
        let mut removed = Vec::new();
        let outcome = (|| {
            let pending: Vec<_> = self
                .pending_exits
                .lock()
                .iter()
                .filter(|(_, pending)| roots.iter().any(|root| pending.root.starts_with(root)))
                .map(|(id, pending)| (*id, Arc::clone(pending)))
                .collect();
            for (id, pending) in pending {
                // Reap this incarnation, not a reused ID in another project.
                // Reaping an already-retired child doesn't remove a run ID.
                pending.backend.stop(deadline)?;
                self.pending_exits.lock().remove(&id);
            }
            for (run_id, entry) in self.runs.snapshot() {
                let affected = entry
                    .state
                    .lock()
                    .project_root
                    .as_ref()
                    .is_some_and(|folder| roots.iter().any(|root| folder.starts_with(root)));
                if affected {
                    entry.stop(deadline)?;
                    if self.runs.retire(&run_id, &entry).is_some() {
                        removed.push(run_id);
                    }
                }
            }
            Ok(())
        })();
        (removed, outcome)
    }

    /// Sorted IDs of this host's published local children, excluding completed runs.
    pub(crate) fn live_run_ids(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .runs
            .snapshot()
            .into_iter()
            .filter_map(|(id, entry)| entry.state.lock().listed.then_some(id))
            .collect();
        ids.sort();
        ids
    }

    /// Stop all service-owned processes.
    pub(crate) fn kill_all(&self) -> usize {
        let mut killed = 0;
        for (id, entry) in self.runs.snapshot() {
            let Some(run) = self.runs.retire(&id, &entry) else {
                continue;
            };
            match run {
                RunSlot::Local(local) => {
                    killed += 1;
                    if let Err(error) = local.stop(Instant::now() + PROCESS_STOP_TIMEOUT) {
                        warn!("Failed to kill PTY {id} during shutdown: {error}");
                    }
                }
                RunSlot::Reserved => killed += 1,
                RunSlot::Retired => {}
            }
        }
        killed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn_sh(service: &PtyService, id: &str, script: &str) -> Result<(), ApiError> {
        service.spawn(
            id.to_string(),
            &std::env::current_dir().unwrap(),
            "sh",
            &["-c", script],
            None,
            None,
            80,
            24,
            None,
            None,
        )
    }

    struct LocalFixture {
        service: PtyService,
        root: PathBuf,
    }

    impl LocalFixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("axome-pty-drain-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            Self {
                service: PtyService::new(),
                root: root.canonicalize().unwrap(),
            }
        }

        fn spawn(&self, id: &str, script: &str) {
            self.service
                .spawn(
                    id.into(),
                    &self.root,
                    "sh",
                    &["-c", script],
                    Some(self.root.to_str().unwrap()),
                    None,
                    80,
                    24,
                    None,
                    None,
                )
                .unwrap();
        }
    }

    impl Drop for LocalFixture {
        fn drop(&mut self) {
            self.service.kill_all();
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn wait_for(mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + PROCESS_STOP_TIMEOUT;
        while !ready() {
            assert!(
                Instant::now() < deadline,
                "child never reached expected state"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn pty_children_get_xterm_identity_not_host_terminal() {
        let fixture = LocalFixture::new();
        let env: HashMap<String, String> = [
            (
                "PATH".to_string(),
                std::env::var("PATH").unwrap_or_default(),
            ),
            ("TERM".to_string(), "ghostty".to_string()),
            ("COLORTERM".to_string(), "24bit".to_string()),
            ("TERM_PROGRAM".to_string(), "ghostty".to_string()),
            ("GHOSTTY_RESOURCES_DIR".to_string(), "/x".to_string()),
        ]
        .into_iter()
        .collect();
        fixture
            .service
            .spawn(
                "identity".into(),
                &fixture.root,
                "sh",
                &[
                    "-c",
                    "printf '%s|%s|%s|%s' \"$TERM\" \"$COLORTERM\" \"${TERM_PROGRAM-unset}\" \"${GHOSTTY_RESOURCES_DIR-unset}\" > identity.out",
                ],
                Some(fixture.root.to_str().unwrap()),
                Some(&env),
                80,
                24,
                None,
                None,
            )
            .unwrap();
        wait_for(|| {
            std::fs::read_to_string(fixture.root.join("identity.out"))
                .is_ok_and(|s| s.ends_with("unset|unset"))
        });
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("identity.out")).unwrap(),
            "xterm-256color|truecolor|unset|unset"
        );
    }

    #[cfg(unix)]
    #[test]
    fn explicit_stop_reaps_leader_and_kills_term_ignoring_foreground_group() {
        let fixture = LocalFixture::new();
        fixture.spawn(
            "foreground",
            "set -m; sh -c 'trap \"\" TERM; echo $$ > foreground.pid; exec sleep 60'",
        );
        wait_for(|| {
            std::fs::read_to_string(fixture.root.join("foreground.pid"))
                .is_ok_and(|pid| pid.trim().parse::<i32>().is_ok())
        });
        let foreground: libc::pid_t = std::fs::read_to_string(fixture.root.join("foreground.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let local = fixture.service.local("foreground").unwrap();
        let backend = &local.backend;
        let leader = backend.pid.unwrap() as libc::pid_t;
        let foreground_group = unsafe { libc::getpgid(foreground) };
        assert_ne!(foreground_group, unsafe { libc::getpgid(leader) });
        assert_ne!(foreground_group, unsafe { libc::getpgrp() });

        fixture.service.kill("foreground").unwrap();

        assert!(matches!(backend.exit.result(), Some(Ok(_))));
        assert!(groups_terminated(&[foreground_group]).unwrap());
        assert_eq!(
            unsafe { libc::kill(leader, 0) },
            -1,
            "leader was not reaped"
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
        assert!(fixture.service.pending_exits.lock().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn drain_retains_retired_children_on_timeout_and_acknowledges_fenced_wait() {
        let fixture = LocalFixture::new();
        fixture.spawn("retired", "exec sleep 60");
        let entry = fixture.service.runs.entry("retired").unwrap();
        let local = entry.local().unwrap();
        let backend = &local.backend;
        local.fence();
        fixture.service.runs.retire("retired", &entry);
        assert!(fixture.service.run_state("retired").is_none());

        let (removed, outcome) = fixture
            .service
            .drain_roots(std::slice::from_ref(&fixture.root), Instant::now());
        assert!(outcome.is_err());
        assert!(removed.is_empty());
        assert!(!fixture.service.pending_exits.lock().is_empty());
        assert!(backend.exit.result().is_none());
        assert!(fixture.root.is_dir());

        let (removed, outcome) = fixture.service.drain_roots(
            std::slice::from_ref(&fixture.root),
            Instant::now() + PROCESS_STOP_TIMEOUT,
        );
        outcome.unwrap();
        assert!(removed.is_empty());
        assert!(matches!(backend.exit.result(), Some(Ok(_))));
        // Completion before the waiter subscribes must not lose a wakeup.
        assert!(backend.exit.wait().is_ok());
        assert!(
            !local.stream.is_completed(),
            "fenced finalization was not skipped"
        );
        assert!(fixture.service.pending_exits.lock().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn draining_a_retired_incarnation_does_not_stop_reused_id_in_another_project() {
        let unrelated = LocalFixture::new();
        let fixture = LocalFixture::new();
        fixture.spawn("reused", "exec sleep 60");
        let old_entry = fixture.service.runs.entry("reused").unwrap();
        let old = old_entry.local().unwrap();
        old.fence();
        fixture.service.runs.retire("reused", &old_entry);
        fixture
            .service
            .spawn(
                "reused".into(),
                &unrelated.root,
                "sh",
                &["-c", "exec sleep 60"],
                Some(unrelated.root.to_str().unwrap()),
                None,
                80,
                24,
                None,
                None,
            )
            .unwrap();
        let new = fixture.service.local("reused").unwrap();
        let new_backend = &new.backend;

        let (removed, outcome) = fixture.service.drain_roots(
            std::slice::from_ref(&fixture.root),
            Instant::now() + PROCESS_STOP_TIMEOUT,
        );
        outcome.unwrap();
        assert!(removed.is_empty());

        assert!(matches!(old.backend.exit.result(), Some(Ok(_))));
        assert!(new_backend.exit.result().is_none());
        assert_eq!(fixture.service.run_state("reused"), Some(PtyRunState::Live));
        assert_eq!(unsafe { libc::kill(new_backend.pid.unwrap() as i32, 0) }, 0);
        fixture.service.kill("reused").unwrap();
    }

    #[test]
    fn drain_reports_removal_before_a_later_stop_fails() {
        let fixture = LocalFixture::new();
        let stopped = Arc::new(AtomicU64::new(0));
        for id in ["one", "two"] {
            fixture.spawn(id, "exec sleep 60");
            let stopped = Arc::clone(&stopped);
            fixture.service.set_stop_hook(id, move || {
                if stopped.fetch_add(1, Ordering::Relaxed) == 1 {
                    Err("second stop failed".into())
                } else {
                    Ok(())
                }
            });
        }

        let (removed, outcome) = fixture.service.drain_roots(
            std::slice::from_ref(&fixture.root),
            Instant::now() + PROCESS_STOP_TIMEOUT,
        );
        assert_eq!(outcome.unwrap_err(), "second stop failed");
        assert_eq!(removed.len(), 1);
        for id in ["one", "two"] {
            assert_eq!(fixture.service.run_state(id).is_none(), removed[0] == id);
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_external_reap_is_a_wait_failure_not_a_successful_drain() {
        let fixture = LocalFixture::new();
        *fixture.service.startup_hook.lock() = Some(Arc::new(|_, pid| {
            if let Some(pid) = pid {
                assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) }, 0);
                let mut status = 0;
                assert_eq!(
                    unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) },
                    pid as i32
                );
            }
        }));
        fixture.spawn("externally-reaped", "exec sleep 60");
        wait_for(|| {
            fixture
                .service
                .pending_exits
                .lock()
                .values()
                .any(|pending| matches!(pending.backend.exit.result(), Some(Err(_))))
        });
        let (removed, outcome) = fixture.service.drain_roots(
            std::slice::from_ref(&fixture.root),
            Instant::now() + PROCESS_STOP_TIMEOUT,
        );
        assert!(outcome
            .unwrap_err()
            .contains("Failed waiting for PTY child"));
        assert!(removed.is_empty());
        assert_eq!(fixture.service.pending_exits.lock().len(), 1);
        assert!(fixture.root.is_dir());
    }

    #[derive(Debug, PartialEq)]
    enum Delivery {
        Output(Vec<u8>),
        Event(&'static str),
    }

    fn event_kind(event: &PtyEvent) -> &'static str {
        match event {
            PtyEvent::Started { .. } => "started",
            PtyEvent::Exit { .. } => "exit",
            PtyEvent::Error { .. } => "error",
            PtyEvent::Synced { .. } => "synced",
        }
    }

    fn channels(deliveries: Arc<Mutex<Vec<Delivery>>>) -> EventSink<PtyReplay> {
        Arc::new(move |frame| {
            match frame {
                PtyReplay::Output { bytes, .. } => deliveries.lock().push(Delivery::Output(bytes)),
                PtyReplay::Event { event, .. } => {
                    deliveries.lock().push(Delivery::Event(event_kind(&event)))
                }
                _ => {}
            }
            Ok(())
        })
    }

    #[derive(Debug, PartialEq)]
    enum ReplayDelivery {
        Reset(PtyCursor, u64),
        Output(u64, Vec<u8>),
        Event(u64, &'static str),
    }

    fn replay_sink(deliveries: Arc<Mutex<Vec<ReplayDelivery>>>) -> EventSink<PtyReplay> {
        Arc::new(move |delivery| {
            deliveries.lock().push(match delivery {
                PtyReplay::Reset { cursor, lost_bytes } => {
                    ReplayDelivery::Reset(cursor, lost_bytes)
                }
                PtyReplay::Output {
                    start_offset,
                    bytes,
                } => ReplayDelivery::Output(start_offset, bytes),
                PtyReplay::Event { sequence, event } => {
                    ReplayDelivery::Event(sequence, event_kind(&event))
                }
                PtyReplay::Closed { message } => panic!("unexpected PTY close: {message}"),
            });
            Ok(())
        })
    }
    fn error_event() -> PtyEvent {
        PtyEvent::Error {
            run_id: "run".to_string(),
            message: "failed".to_string(),
        }
    }

    #[test]
    fn test_output_before_exit_draining() {
        let deliveries = Arc::new(Mutex::new(Vec::new()));
        let sink = PtyStream::new("run".into());
        sink.attach_from(channels(Arc::clone(&deliveries)), PtyCursor::default())
            .unwrap();

        sink.emit_output(b"tail".to_vec());
        sink.complete(Some(0));

        assert_eq!(
            *deliveries.lock(),
            vec![
                Delivery::Event("synced"),
                Delivery::Output(b"tail".to_vec()),
                Delivery::Event("exit"),
            ]
        );
    }

    #[test]
    fn retains_history_with_an_active_stream() {
        let sink = PtyStream::new("run".into());
        sink.attach_from(channels(Arc::default()), PtyCursor::default())
            .unwrap();
        sink.emit_output(b"A".to_vec());
        sink.emit_output(b"B".to_vec());

        let replay = Arc::new(Mutex::new(Vec::new()));
        sink.attach_from(
            replay_sink(Arc::clone(&replay)),
            PtyCursor {
                incarnation: Some(sink.incarnation),
                output_offset: 1,
                event_sequence: 0,
            },
        )
        .unwrap();

        assert_eq!(
            *replay.lock(),
            vec![
                ReplayDelivery::Output(1, b"B".to_vec()),
                ReplayDelivery::Event(0, "synced"),
            ]
        );
    }

    #[test]
    fn cursor_inside_coalesced_chunk() {
        let sink = PtyStream::new("run".into());
        sink.emit_output(vec![1, 2, 3]);
        sink.emit_output(vec![4, 5]);

        let replay = Arc::new(Mutex::new(Vec::new()));
        sink.attach_from(
            replay_sink(Arc::clone(&replay)),
            PtyCursor {
                incarnation: Some(sink.incarnation),
                output_offset: 4,
                event_sequence: 0,
            },
        )
        .unwrap();

        assert_eq!(
            *replay.lock(),
            vec![
                ReplayDelivery::Output(4, vec![5]),
                ReplayDelivery::Event(0, "synced"),
            ]
        );
    }

    #[test]
    fn retained_events_replay_by_sequence() {
        let sink = PtyStream::new("run".into());
        sink.emit_output(b"A".to_vec());
        sink.emit(error_event());
        sink.emit_output(b"B".to_vec());

        let output_replay = Arc::new(Mutex::new(Vec::new()));
        sink.attach_from(
            replay_sink(Arc::clone(&output_replay)),
            PtyCursor {
                incarnation: Some(sink.incarnation),
                output_offset: 1,
                event_sequence: 1,
            },
        )
        .unwrap();
        assert_eq!(
            *output_replay.lock(),
            vec![
                ReplayDelivery::Output(1, b"B".to_vec()),
                ReplayDelivery::Event(1, "synced"),
            ]
        );

        let event_replay = Arc::new(Mutex::new(Vec::new()));
        sink.attach_from(
            replay_sink(Arc::clone(&event_replay)),
            PtyCursor {
                incarnation: Some(sink.incarnation),
                output_offset: 2,
                event_sequence: 0,
            },
        )
        .unwrap();
        assert_eq!(
            *event_replay.lock(),
            vec![
                ReplayDelivery::Event(1, "error"),
                ReplayDelivery::Event(1, "synced"),
            ]
        );
    }

    #[test]
    fn detached_retained_lifecycle_event_replays_without_subscriber() {
        let sink = PtyStream::new("run".into());
        sink.emit(PtyEvent::Error {
            run_id: "run".to_string(),
            message: "boom".to_string(),
        });
        let replay = Arc::new(Mutex::new(Vec::new()));
        sink.attach_from(replay_sink(Arc::clone(&replay)), PtyCursor::default())
            .unwrap();
        assert_eq!(
            *replay.lock(),
            vec![
                ReplayDelivery::Reset(
                    PtyCursor {
                        incarnation: Some(sink.incarnation),
                        ..PtyCursor::default()
                    },
                    0
                ),
                ReplayDelivery::Event(1, "error"),
                ReplayDelivery::Event(1, "synced"),
            ]
        );
    }

    #[test]
    fn detached_history_reports_gap_when_trimmed_past_cursor() {
        let sink = PtyStream::new("run".into());
        sink.emit_output(vec![7; RETAINED_OUTPUT_CAP + 4]);

        let replay = Arc::new(Mutex::new(Vec::new()));
        let retained = PtyCursor {
            incarnation: Some(sink.incarnation),
            output_offset: 2,
            event_sequence: 0,
        };
        sink.attach_from(replay_sink(Arc::clone(&replay)), retained)
            .unwrap();
        let deliveries = replay.lock();
        assert_eq!(
            deliveries.first(),
            Some(&ReplayDelivery::Reset(
                PtyCursor {
                    output_offset: 4,
                    ..retained
                },
                2
            ))
        );
        assert_eq!(
            deliveries.get(1),
            Some(&ReplayDelivery::Output(4, vec![7; RETAINED_OUTPUT_CAP]))
        );
        assert_eq!(deliveries.get(2), Some(&ReplayDelivery::Event(0, "synced")));
    }

    #[test]
    fn completed_retained_run_replays_tail_before_exit() {
        let sink = PtyStream::new("run".into());
        sink.emit_output(b"tail".to_vec());
        sink.complete(Some(0));

        let replay = Arc::new(Mutex::new(Vec::new()));
        sink.attach_from(replay_sink(Arc::clone(&replay)), PtyCursor::default())
            .unwrap();
        assert_eq!(
            *replay.lock(),
            vec![
                ReplayDelivery::Reset(
                    PtyCursor {
                        incarnation: Some(sink.incarnation),
                        ..PtyCursor::default()
                    },
                    0
                ),
                ReplayDelivery::Output(0, b"tail".to_vec()),
                ReplayDelivery::Event(1, "exit"),
                ReplayDelivery::Event(1, "synced"),
            ]
        );
    }

    #[test]
    fn retained_replay_does_not_block_writes_to_other_runs() {
        let service = PtyService::new();
        spawn_sh(&service, "replay", "sleep 30").unwrap();
        service
            .local("replay")
            .unwrap()
            .stream
            .emit_output(b"retained".to_vec());
        spawn_sh(&service, "other", "exec sleep 60").unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let (write, attached) = std::thread::scope(|scope| {
            let service = &service;
            let attach = scope.spawn(move || {
                service.attach_from(
                    "replay",
                    Arc::new(move |frame| {
                        if let PtyReplay::Output { bytes, .. } = frame {
                            assert_eq!(bytes, b"retained");
                            entered_tx.send(()).unwrap();
                            release_rx
                                .lock()
                                .recv_timeout(std::time::Duration::from_secs(5))
                                .unwrap();
                        }
                        Ok(())
                    }),
                    PtyCursor::default(),
                )
            });
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            let (write_tx, write_rx) = std::sync::mpsc::channel();
            scope.spawn(move || {
                let result = service
                    .write("other", b"input")
                    .and_then(|()| service.kill("other"));
                write_tx.send(result).unwrap();
            });
            let write = write_rx.recv_timeout(std::time::Duration::from_secs(2));
            release_tx.send(()).unwrap();
            (write, attach.join().unwrap())
        });
        service.kill_all();
        attached.unwrap();
        write
            .expect("unrelated run stop blocked by replay")
            .unwrap();
    }

    #[test]
    fn stale_attachment_cannot_detach_replacement() {
        let sink = PtyStream::new("run".into());
        let first = sink
            .attach_from(
                replay_sink(Arc::new(Mutex::new(Vec::new()))),
                PtyCursor::default(),
            )
            .unwrap();
        let second = sink
            .attach_from(
                replay_sink(Arc::new(Mutex::new(Vec::new()))),
                PtyCursor::default(),
            )
            .unwrap();

        assert!(sink.detach(first));
        assert!(!sink.detach(first));
        assert!(sink.state.lock().attachments.contains_key(&second));
        assert!(sink.detach(second));
        assert!(sink.state.lock().attachments.is_empty());
    }

    #[test]
    fn concurrent_duplicate_spawn_never_replaces_process() {
        let service = Arc::new(PtyService::new());
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let attempts = (0..2)
            .map(|_| {
                let service = Arc::clone(&service);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    spawn_sh(&service, "duplicate", "sleep 60")
                })
            })
            .collect::<Vec<_>>();
        barrier.wait();
        let results = attempts
            .into_iter()
            .map(|attempt| attempt.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(service.run_state("duplicate"), Some(PtyRunState::Live));
        service.kill("duplicate").unwrap();
    }

    #[test]
    fn detached_retained_run_replays_started_tail_exit_without_respawning() {
        let service = PtyService::new();
        spawn_sh(&service, "detached", "printf tail").unwrap();
        for _ in 0..200 {
            if service.run_state("detached") == Some(PtyRunState::Completed(Some(0))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            service.run_state("detached"),
            Some(PtyRunState::Completed(Some(0)))
        );
        let deliveries = Arc::new(Mutex::new(Vec::new()));
        service
            .attach_from(
                "detached",
                channels(Arc::clone(&deliveries)),
                PtyCursor::default(),
            )
            .unwrap();
        assert_eq!(
            *deliveries.lock(),
            vec![
                Delivery::Event("started"),
                Delivery::Output(b"tail".to_vec()),
                Delivery::Event("exit"),
                Delivery::Event("synced"),
            ]
        );
        service.kill("detached").unwrap();
    }

    #[test]
    fn retained_completion_publishes_outside_pty_locks() {
        let service = Arc::new(PtyService::new());
        let transcript = Arc::new(Mutex::new(None));
        let callback_service = Arc::clone(&service);
        let callback_transcript = Arc::clone(&transcript);
        let archive: CompletedRunSink = Arc::new(move |run| {
            assert_eq!(
                callback_service.run_state("archived"),
                Some(PtyRunState::Completed(Some(0)))
            );
            assert!(callback_service.cursor("archived").is_some());
            *callback_transcript.lock() = Some(run);
        });
        service
            .spawn(
                "archived".to_string(),
                &std::env::current_dir().unwrap(),
                "sh",
                &["-c", "printf archived"],
                None,
                None,
                80,
                24,
                None,
                Some(archive),
            )
            .unwrap();
        for _ in 0..200 {
            if transcript.lock().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let run = transcript
            .lock()
            .take()
            .expect("completed transcript published");
        assert_eq!(run.output, b"archived");
        assert!(matches!(
            run.events.first(),
            Some((_, PtyEvent::Started { .. }))
        ));
        assert!(matches!(
            run.events.last(),
            Some((_, PtyEvent::Exit { .. }))
        ));
    }

    #[test]
    fn reserved_start_does_not_block_other_real_pty() {
        let service = Arc::new(PtyService::new());
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        *service.startup_hook.lock() = Some(Arc::new(move |id, pid| {
            if id == "held" && pid.is_none() {
                entered_tx.send(()).unwrap();
                release_rx.lock().recv().unwrap();
            }
        }));
        std::thread::scope(|scope| {
            let held = scope.spawn(|| spawn_sh(&service, "held", "sleep 60"));
            if entered_rx.recv_timeout(Duration::from_secs(5)).is_err() {
                let _ = release_tx.send(());
                panic!("reserved startup did not reach barrier");
            }
            assert!(spawn_sh(&service, "held", "exit 0").is_err());
            let (progress_tx, progress_rx) = std::sync::mpsc::channel();
            let service = &service;
            scope.spawn(move || {
                let result = (|| {
                    spawn_sh(service, "other", "sleep 60").map_err(|error| error.to_string())?;
                    let operations = (|| {
                        service.write("other", b"echo independent\n")?;
                        service.local("other")?.backend.resize(100, 30)
                    })();
                    let stopped = service.kill("other");
                    operations?;
                    stopped
                })();
                progress_tx.send(result).unwrap();
            });
            let progress = progress_rx.recv_timeout(Duration::from_secs(3));
            if progress.is_err() {
                release_tx.send(()).unwrap();
                if held.join().unwrap().is_ok() {
                    service.kill("held").unwrap();
                }
                panic!("reserved startup blocked unrelated PTY");
            }
            service.kill("held").unwrap();
            release_tx.send(()).unwrap();
            assert!(held.join().unwrap().is_err());
            progress
                .expect("reserved startup blocked unrelated PTY")
                .unwrap();
        });
        assert_eq!(service.run_state("held"), None);
    }

    #[test]
    fn reserved_child_is_reaped_on_stop_or_shutdown() {
        for shutdown in [false, true] {
            let service = Arc::new(PtyService::new());
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let release_rx = Mutex::new(release_rx);
            *service.startup_hook.lock() = Some(Arc::new(move |id, pid| {
                if id == "held" {
                    if let Some(pid) = pid {
                        entered_tx.send(pid).unwrap();
                        release_rx.lock().recv().unwrap();
                    }
                }
            }));
            std::thread::scope(|scope| {
                let held = scope.spawn(|| spawn_sh(&service, "held", "sleep 60"));
                let pid = entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(pid > 0);
                if shutdown {
                    assert_eq!(service.kill_all(), 1);
                } else {
                    service.kill("held").unwrap();
                }
                release_tx.send(()).unwrap();
                assert!(held.join().unwrap().is_err());
                assert_eq!(service.run_state("held"), None);
                assert_eq!(
                    unsafe { libc::kill(pid as i32, 0) },
                    -1,
                    "cancelled child survived"
                );
                assert_eq!(
                    std::io::Error::last_os_error().raw_os_error(),
                    Some(libc::ESRCH)
                );
            });
        }
    }

    #[test]
    fn blocked_backend_write_does_not_hold_registry_or_fence_kill() {
        struct BlockingWriter(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);
        impl Write for BlockingWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.send(()).unwrap();
                self.1.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let service = PtyService::new();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        spawn_sh(&service, "blocked", "exec sleep 60").unwrap();
        spawn_sh(&service, "other", "exec sleep 60").unwrap();
        let blocked = service.local("blocked").unwrap();
        *blocked.backend.writer.lock() = Box::new(BlockingWriter(entered_tx, release_rx));
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| service.write("blocked", b"data"));
            entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let (progress_tx, progress_rx) = std::sync::mpsc::channel();
            let service = &service;
            scope.spawn(move || {
                progress_tx
                    .send((|| {
                        service.write("other", b"independent")?;
                        service.local("other")?.backend.resize(80, 24)?;
                        service.kill("blocked")
                    })())
                    .unwrap();
            });
            let progress = progress_rx.recv_timeout(Duration::from_secs(3));
            release_tx.send(()).unwrap();
            writer.join().unwrap().unwrap();
            progress
                .expect("blocked write prevented unrelated I/O or kill")
                .unwrap();
        });
        assert!(matches!(blocked.backend.exit.result(), Some(Ok(_))));
        service.kill("other").unwrap();
    }
    #[test]
    fn stale_stream_cannot_detach_new_incarnation_with_same_run_id() {
        let service = PtyService::new();
        spawn_sh(&service, "same", "sleep 60").unwrap();
        let old = service
            .attach_from(
                "same",
                replay_sink(Arc::new(Mutex::new(Vec::new()))),
                PtyCursor::default(),
            )
            .unwrap();
        service.kill("same").unwrap();
        spawn_sh(&service, "same", "sleep 60").unwrap();
        let current = service
            .attach_from(
                "same",
                replay_sink(Arc::new(Mutex::new(Vec::new()))),
                PtyCursor::default(),
            )
            .unwrap();
        assert_ne!(old, current);
        assert!(!service.detach_attachment("same", old).unwrap());
        assert!(service.detach_attachment("same", current).unwrap());
        service.kill("same").unwrap();
    }
    #[test]
    fn multi_client_attach_from_fans_out_live_output() {
        let sink = PtyStream::new("run".into());
        let deliveries_a = Arc::new(Mutex::new(Vec::new()));
        let deliveries_b = Arc::new(Mutex::new(Vec::new()));

        let token_a = sink
            .attach_from(replay_sink(Arc::clone(&deliveries_a)), PtyCursor::default())
            .unwrap();
        let token_b = sink
            .attach_from(replay_sink(Arc::clone(&deliveries_b)), PtyCursor::default())
            .unwrap();
        assert_ne!(token_a, token_b);

        sink.emit_output(b"hello-both".to_vec());

        assert!(deliveries_a
            .lock()
            .iter()
            .any(|d| matches!(d, ReplayDelivery::Output(0, bytes) if bytes == b"hello-both")));
        assert!(deliveries_b
            .lock()
            .iter()
            .any(|d| matches!(d, ReplayDelivery::Output(0, bytes) if bytes == b"hello-both")));
    }

    #[test]
    fn late_subscriber_receives_scrollback_and_synced_without_evicting_first() {
        let sink = PtyStream::new("run".into());
        let deliveries_a = Arc::new(Mutex::new(Vec::new()));
        let deliveries_b = Arc::new(Mutex::new(Vec::new()));

        sink.attach_from(replay_sink(Arc::clone(&deliveries_a)), PtyCursor::default())
            .unwrap();
        sink.emit_output(b"before-b".to_vec());

        sink.attach_from(replay_sink(Arc::clone(&deliveries_b)), PtyCursor::default())
            .unwrap();
        // Late subscriber received retained scrollback + Synced.
        {
            let b = deliveries_b.lock();
            assert!(b
                .iter()
                .any(|d| matches!(d, ReplayDelivery::Output(0, bytes) if bytes == b"before-b")));
            assert!(matches!(b.last(), Some(ReplayDelivery::Event(_, "synced"))));
        }

        // First subscriber is still attached and receives subsequent output too.
        sink.emit_output(b"-after-b".to_vec());
        assert!(deliveries_a
            .lock()
            .iter()
            .any(|d| matches!(d, ReplayDelivery::Output(_, bytes) if bytes == b"-after-b")));
        assert!(deliveries_b
            .lock()
            .iter()
            .any(|d| matches!(d, ReplayDelivery::Output(_, bytes) if bytes == b"-after-b")));
    }

    #[test]
    fn detaching_or_closing_one_subscriber_keeps_other_receiving() {
        let sink = PtyStream::new("run".into());
        let deliveries_a = Arc::new(Mutex::new(Vec::new()));
        let deliveries_b = Arc::new(Mutex::new(Vec::new()));
        let fail_c = Arc::new(AtomicBool::new(false));
        let fail_c_flag = Arc::clone(&fail_c);
        let sink_c: EventSink<PtyReplay> = Arc::new(move |_| {
            if fail_c_flag.load(Ordering::Acquire) {
                Err("closed".to_owned())
            } else {
                Ok(())
            }
        });

        let token_a = sink
            .attach_from(replay_sink(Arc::clone(&deliveries_a)), PtyCursor::default())
            .unwrap();
        let _token_b = sink
            .attach_from(replay_sink(Arc::clone(&deliveries_b)), PtyCursor::default())
            .unwrap();
        let token_c = sink.attach_from(sink_c, PtyCursor::default()).unwrap();

        // Explicit detach of A leaves B intact.
        assert!(sink.detach(token_a));
        assert!(!sink.detach(token_a));

        // Closing C causes only C to be removed on next emit; B keeps receiving.
        fail_c.store(true, Ordering::Release);
        sink.emit_output(b"only-b".to_vec());

        assert!(!deliveries_a
            .lock()
            .iter()
            .any(|d| matches!(d, ReplayDelivery::Output(_, bytes) if bytes == b"only-b")));
        assert!(deliveries_b
            .lock()
            .iter()
            .any(|d| matches!(d, ReplayDelivery::Output(_, bytes) if bytes == b"only-b")));
        // C was evicted on failure, so detaching C now returns false.
        assert!(!sink.detach(token_c));
    }

    #[test]
    fn reattaching_one_stream_keeps_peer_replay_and_live_delivery_ordered() {
        let fixture = LocalFixture::new();
        let service = &fixture.service;
        fixture.spawn("shared", "exec sleep 60");
        let initial = Arc::new(Mutex::new(Vec::new()));
        let old = service
            .attach_from(
                "shared",
                channels(Arc::clone(&initial)),
                PtyCursor::default(),
            )
            .unwrap();
        let local = service.local("shared").unwrap();
        local.stream.emit_output(b"before".to_vec());

        let network = Arc::new(Mutex::new(Vec::new()));
        let token = service
            .attach_from(
                "shared",
                replay_sink(Arc::clone(&network)),
                PtyCursor::default(),
            )
            .unwrap();
        assert_eq!(local.backend.master.lock().get_size().unwrap().cols, 80);

        let broken = Arc::new(|frame| match frame {
            PtyReplay::Output { .. } => Err("closed".into()),
            _ => Ok(()),
        });
        assert!(service
            .attach_from("shared", broken, PtyCursor::default())
            .is_err());
        assert!(service.attachment_backend("shared", old).is_ok());

        let replacement = Arc::new(Mutex::new(Vec::new()));
        let cursor = service.cursor("shared").unwrap();
        assert!(service.detach_attachment("shared", old).unwrap());
        let new = service
            .attach_from("shared", replay_sink(Arc::clone(&replacement)), cursor)
            .unwrap();
        assert_ne!(old, new);
        assert!(!service.detach_attachment("shared", old).unwrap());
        let net_backend = service.attachment_backend("shared", token).unwrap();
        let resumed = service.attachment_backend("shared", new).unwrap();
        assert!(Arc::ptr_eq(&net_backend, &resumed));
        net_backend.resize(120, 40).unwrap();
        assert_eq!(local.backend.master.lock().get_size().unwrap().cols, 120);

        local.stream.emit_output(b"live".to_vec());
        assert!(service.detach_attachment("shared", new).unwrap());
        local.stream.emit_output(b"network-only".to_vec());
        assert_eq!(
            *initial.lock(),
            [
                Delivery::Event("started"),
                Delivery::Event("synced"),
                Delivery::Output(b"before".to_vec())
            ]
        );
        assert_eq!(
            *replacement.lock(),
            [
                ReplayDelivery::Event(1, "synced"),
                ReplayDelivery::Output(6, b"live".to_vec()),
            ]
        );
        assert_eq!(
            *network.lock(),
            [
                ReplayDelivery::Reset(
                    PtyCursor {
                        incarnation: Some(local.stream.incarnation),
                        ..PtyCursor::default()
                    },
                    0
                ),
                ReplayDelivery::Event(1, "started"),
                ReplayDelivery::Output(0, b"before".to_vec()),
                ReplayDelivery::Event(1, "synced"),
                ReplayDelivery::Output(6, b"live".to_vec()),
                ReplayDelivery::Output(10, b"network-only".to_vec()),
            ]
        );
    }
}
