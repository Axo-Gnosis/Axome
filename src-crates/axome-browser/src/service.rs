use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axo::{HostTool, SessionTools};
use playwright_rs::api::LaunchOptions;
use playwright_rs::protocol::{
    Browser, BrowserContext, BrowserContextOptions, EmulateMediaOptions, Playwright, Viewport,
};
use tokio::sync::{broadcast, Mutex};

use crate::discovery::resolve_executable;
use crate::tab::ManagedTab;
use crate::tool::BrowserTool;
use crate::viewer::{
    wrap_local_init_script, BrowserColorScheme, BrowserEvent, BrowserHooks, BrowserTabSummary,
};

#[derive(Debug, Clone)]
pub struct BrowserConfig {
    pub enabled: bool,
    pub headless: bool,
    pub cdp_url: Option<String>,
    pub executable_path: Option<String>,
    pub idle_close_secs: u64,
    pub spill_dir: PathBuf,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            headless: true,
            cdp_url: None,
            executable_path: None,
            idle_close_secs: 1800,
            spill_dir: std::env::temp_dir().join("axo-browser"),
        }
    }
}

struct BrowserPool {
    playwright: Option<Playwright>,
    headless: Option<(Option<PathBuf>, Browser)>,
    headed: Option<(Option<PathBuf>, Browser)>,
    cdp: HashMap<String, Browser>,
}

impl BrowserPool {
    fn new() -> Self {
        Self {
            playwright: None,
            headless: None,
            headed: None,
            cdp: HashMap::new(),
        }
    }

    async fn playwright(&mut self) -> Result<&Playwright, String> {
        if self.playwright.is_none() {
            let pw = Playwright::launch().await.map_err(|err| {
                format!(
                    "Failed to start Playwright driver: {err}. \
                     Ensure the Playwright driver is installed or PLAYWRIGHT_DRIVER_PATH / PLAYWRIGHT_NODE_EXE + PLAYWRIGHT_CLI_JS are configured."
                )
            })?;
            self.playwright = Some(pw);
        }
        Ok(self.playwright.as_ref().expect("just initialized"))
    }

    fn slot_mut(&mut self, headless: bool) -> &mut Option<(Option<PathBuf>, Browser)> {
        if headless {
            &mut self.headless
        } else {
            &mut self.headed
        }
    }

    async fn acquire_browser(
        &mut self,
        headless: bool,
        executable: Option<PathBuf>,
        cdp_url: Option<&str>,
    ) -> Result<Browser, String> {
        if let Some(url) = cdp_url.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(existing) = self.cdp.get(url) {
                if existing.is_connected() {
                    return Ok(existing.clone());
                }
            }
            let pw = self.playwright().await?;
            match pw.chromium().connect_over_cdp(url, None).await {
                Ok(browser) => {
                    self.cdp.insert(url.to_owned(), browser.clone());
                    return Ok(browser);
                }
                Err(err) => {
                    self.playwright.take();
                    return Err(format!("Failed to connect over CDP to '{url}': {err}"));
                }
            }
        }

        if let Some((cached_exe, existing)) = self.slot_mut(headless).as_ref() {
            if cached_exe == &executable && existing.is_connected() {
                return Ok(existing.clone());
            }
        }

        let mut opts = LaunchOptions::default().headless(headless);
        if let Some(ref exe) = executable {
            opts = opts.executable_path(exe.to_string_lossy().into_owned());
        }

        let pw = self.playwright().await?;
        let browser = match pw.chromium().launch_with_options(opts).await {
            Ok(browser) => browser,
            Err(err) => {
                self.playwright.take();
                let target = executable
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Playwright Chromium".to_owned());
                return Err(format!("Failed to launch browser ({target}): {err}"));
            }
        };

        *self.slot_mut(headless) = Some((executable, browser.clone()));
        Ok(browser)
    }

    async fn shutdown(&mut self) {
        if let Some((_, browser)) = self.headless.take() {
            let _ = browser.close().await;
        }
        if let Some((_, browser)) = self.headed.take() {
            let _ = browser.close().await;
        }
        // Never kill user-owned CDP browsers; just drop our handles.
        self.cdp.clear();
        self.playwright.take();
    }
}

pub(crate) struct ScopeState {
    pub(crate) context: Option<BrowserContext>,
    pub(crate) workspace_dir: Option<String>,
    pub(crate) isolated: bool,
    pub(crate) tabs_by_name: HashMap<String, String>,
    pub(crate) tabs: HashMap<String, Arc<ManagedTab>>,
    pub(crate) headed: bool,
    pub(crate) cdp_url: Option<String>,
}

impl ScopeState {
    fn new() -> Self {
        Self {
            context: None,
            workspace_dir: None,
            isolated: false,
            tabs_by_name: HashMap::new(),
            tabs: HashMap::new(),
            headed: false,
            cdp_url: None,
        }
    }

    fn remove_tab(&mut self, id: &str, expected_name: Option<&str>) -> Option<Arc<ManagedTab>> {
        let removed = self.tabs.remove(id);
        let name = expected_name.or_else(|| removed.as_deref().map(|t| t.name.as_str()));
        if let Some(name) = name {
            if self.tabs_by_name.get(name).map(String::as_str) == Some(id) {
                self.tabs_by_name.remove(name);
            }
        }
        removed
    }

    fn next_auto_name(&self) -> String {
        let mut idx = 1usize;
        loop {
            let candidate = format!("tab-{idx}");
            if !self.tabs_by_name.contains_key(&candidate) {
                return candidate;
            }
            idx += 1;
        }
    }
}

pub struct BrowserService {
    pool: Mutex<BrowserPool>,
    scopes: Arc<Mutex<HashMap<String, Arc<Mutex<ScopeState>>>>>,
    tabs_by_id: Arc<parking_lot::RwLock<HashMap<String, Arc<ManagedTab>>>>,
    tool_refs: parking_lot::Mutex<HashMap<String, usize>>,
    hooks: parking_lot::RwLock<BrowserHooks>,
    events: broadcast::Sender<BrowserEvent>,
}

impl Default for BrowserService {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserService {
    pub fn new() -> Self {
        Self::new_with_hooks(BrowserHooks::default())
    }

    pub fn new_with_hooks(hooks: BrowserHooks) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            pool: Mutex::new(BrowserPool::new()),
            scopes: Arc::new(Mutex::new(HashMap::new())),
            tabs_by_id: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            tool_refs: parking_lot::Mutex::new(HashMap::new()),
            hooks: parking_lot::RwLock::new(hooks),
            events,
        }
    }

    pub fn set_local_init_script(&self, script: Option<Arc<str>>) {
        self.hooks.write().local_init_script = script;
    }

    pub fn set_local_apply_script(&self, script: Option<Arc<str>>) {
        self.hooks.write().local_apply_script = script;
    }

    pub(crate) fn local_apply_script(&self) -> Option<Arc<str>> {
        self.hooks.read().local_apply_script.clone()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<BrowserEvent> {
        self.events.subscribe()
    }

    pub(crate) fn emit_event(&self, event: BrowserEvent) {
        let _ = self.events.send(event);
    }

    /// Builds the deferred `browser` `HostTool` for one `axo` session.
    ///
    /// `scope_key` identifies the shared workspace browser context; sessions may still opt into an
    /// isolated per-session context via `isolated: true`.
    pub fn host_tools(self: &Arc<Self>, scope_key: String, config: BrowserConfig) -> Vec<HostTool> {
        if !config.enabled {
            return Vec::new();
        }
        let service = Arc::clone(self);
        vec![HostTool::deferred(Arc::new(
            move |session_tools: &Arc<SessionTools>| {
                let raw_id = session_tools.schemes.context().session_id.trim();
                let session_id = if raw_id.is_empty() {
                    uuid::Uuid::new_v4().to_string()
                } else {
                    raw_id.to_owned()
                };
                let isolated_scope_key = format!("isolated:{session_id}");
                *service
                    .tool_refs
                    .lock()
                    .entry(isolated_scope_key.clone())
                    .or_insert(0) += 1;
                Arc::new(BrowserTool::new(
                    Arc::clone(&service),
                    Arc::clone(session_tools),
                    scope_key.clone(),
                    isolated_scope_key,
                    session_id,
                    config.clone(),
                ))
            },
        ))]
    }

    pub(crate) async fn release_tool_handle(&self, isolated_scope_key: &str, fallback_dir: &Path) {
        let should_close = {
            let mut refs = self.tool_refs.lock();
            match refs.get_mut(isolated_scope_key) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    false
                }
                Some(_) => {
                    refs.remove(isolated_scope_key);
                    true
                }
                None => true,
            }
        };
        if should_close {
            self.close_scope(isolated_scope_key, false).await;
            let still_open = self.scopes.lock().await.contains_key(isolated_scope_key);
            if !still_open {
                let _ = tokio::fs::remove_dir_all(fallback_dir).await;
            }
        }
    }

    pub(crate) async fn scope_handle(&self, scope_key: &str) -> Arc<Mutex<ScopeState>> {
        let mut scopes = self.scopes.lock().await;
        Arc::clone(
            scopes
                .entry(scope_key.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(ScopeState::new()))),
        )
    }

    pub(crate) async fn find_tab_by_name(
        &self,
        scope_key: &str,
        tab_name: &str,
    ) -> Option<Arc<ManagedTab>> {
        let handle = {
            let scopes = self.scopes.lock().await;
            scopes.get(scope_key).cloned()
        }?;
        let mut scope = handle.lock().await;
        let id = scope.tabs_by_name.get(tab_name)?.clone();
        let tab = scope.tabs.get(&id).cloned()?;
        if tab.page.is_closed() {
            scope.remove_tab(&id, Some(tab_name));
            self.tabs_by_id.write().remove(&id);
            return None;
        }
        Some(tab)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn open_or_get_tab(
        &self,
        scope_key: &str,
        workspace_dir: Option<&str>,
        isolated: bool,
        tab_name: Option<&str>,
        config: &BrowserConfig,
        headed_override: Option<bool>,
        cdp_url_override: Option<&str>,
        persist: Option<bool>,
        color_scheme: BrowserColorScheme,
    ) -> Result<(Arc<ManagedTab>, bool), String> {
        let handle = self.scope_handle(scope_key).await;
        let mut scope = handle.lock().await;
        if scope.workspace_dir.is_none() {
            scope.workspace_dir = workspace_dir.map(str::to_owned);
        }
        scope.isolated = isolated;

        let want_headed = headed_override.unwrap_or(!config.headless);
        let want_cdp = cdp_url_override
            .or(config.cdp_url.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let resolved_name = match tab_name {
            Some(name) => name.to_owned(),
            None => scope.next_auto_name(),
        };

        if let Some(existing_id) = scope.tabs_by_name.get(&resolved_name).cloned() {
            let is_closed = scope
                .tabs
                .get(&existing_id)
                .is_none_or(|tab| tab.page.is_closed());
            if is_closed {
                scope.remove_tab(&existing_id, Some(&resolved_name));
                self.tabs_by_id.write().remove(&existing_id);
            }
        }

        if !scope.tabs.is_empty()
            && ((headed_override.is_some() && scope.headed != want_headed)
                || (cdp_url_override.is_some() && scope.cdp_url != want_cdp))
        {
            return Err(
                "Cannot switch headed/cdp_url while tabs are open in this scope; close existing tabs first."
                    .to_owned(),
            );
        }

        if let Some(existing_id) = scope.tabs_by_name.get(&resolved_name) {
            if let Some(tab) = scope.tabs.get(existing_id).cloned() {
                if let Some(p) = persist {
                    tab.persist.store(p, Ordering::Release);
                }
                tab.touch();
                return Ok((tab, false));
            }
        }

        // One BrowserContext per scope keeps cookies/storage shared across tabs;
        // recreation is only allowed when no tabs are open.
        let need_context = scope.context.is_none()
            || (scope.tabs.is_empty()
                && (scope.headed != want_headed || scope.cdp_url != want_cdp));

        if need_context {
            if let Some(old_ctx) = scope.context.take() {
                if scope.cdp_url.is_none() {
                    let _ = old_ctx.close().await;
                }
            }
            let exe = if want_cdp.is_some() {
                None
            } else {
                let configured = config.executable_path.clone();
                tokio::task::spawn_blocking(move || resolve_executable(configured.as_deref()))
                    .await
                    .map_err(|err| format!("Browser discovery task failed: {err}"))??
            };
            let browser = {
                let mut pool = self.pool.lock().await;
                pool.acquire_browser(!want_headed, exe, want_cdp.as_deref())
                    .await?
            };
            let ctx = if want_cdp.is_some() {
                let contexts = browser.contexts();
                if let Some(first) = contexts.into_iter().next() {
                    first
                } else {
                    browser
                        .new_context()
                        .await
                        .map_err(|err| format!("Failed to create browser context: {err}"))?
                }
            } else {
                let opts = BrowserContextOptions::builder()
                    .viewport(Viewport {
                        width: 1280,
                        height: 800,
                    })
                    .build();
                browser
                    .new_context_with_options(opts)
                    .await
                    .map_err(|err| format!("Failed to create browser context: {err}"))?
            };
            scope.context = Some(ctx);
            scope.headed = want_headed;
            scope.cdp_url = want_cdp;
        }

        let ctx = scope
            .context
            .as_ref()
            .cloned()
            .ok_or_else(|| "Browser context unavailable".to_owned())?;
        let page = match ctx.new_page().await {
            Ok(page) => page,
            Err(err) => {
                if let Some(dead_ctx) = scope.context.take() {
                    if scope.cdp_url.is_none() {
                        let _ = dead_ctx.close().await;
                    }
                }
                return Err(format!("Failed to open browser tab: {err}"));
            }
        };

        let local_init_script = self.hooks.read().local_init_script.clone();
        if let Some(script) = local_init_script {
            let guarded = wrap_local_init_script(&script);
            let _ = page.add_init_script(&guarded).await;
        }
        if color_scheme != BrowserColorScheme::Auto {
            let opts = EmulateMediaOptions::builder()
                .color_scheme(color_scheme.to_playwright())
                .build();
            let _ = page.emulate_media(Some(opts)).await;
        }

        let tab_id = format!("btab-{}", uuid::Uuid::new_v4());
        let tabs_by_id = Arc::clone(&self.tabs_by_id);
        let scopes_ref = Arc::clone(&self.scopes);
        let runtime = tokio::runtime::Handle::current();
        let on_close: Arc<dyn Fn(&str, &str) + Send + Sync> = Arc::new(move |scope_k, id| {
            let removed = tabs_by_id.write().remove(id);
            let tab_name = removed.map(|t| t.name.clone());
            let scope_k = scope_k.to_owned();
            let id = id.to_owned();
            let scopes = Arc::clone(&scopes_ref);
            runtime.spawn(async move {
                let handle = {
                    let guard = scopes.lock().await;
                    guard.get(&scope_k).cloned()
                };
                if let Some(handle) = handle {
                    let mut scope = handle.lock().await;
                    scope.remove_tab(&id, tab_name.as_deref());
                }
            });
        });

        let tab = ManagedTab::attach(
            tab_id.clone(),
            scope_key.to_owned(),
            scope.workspace_dir.clone(),
            scope.isolated,
            resolved_name.clone(),
            page,
            persist.unwrap_or(false),
            color_scheme,
            on_close,
        )
        .await;

        scope.tabs_by_name.insert(resolved_name, tab_id.clone());
        scope.tabs.insert(tab_id.clone(), Arc::clone(&tab));
        self.tabs_by_id.write().insert(tab_id, Arc::clone(&tab));

        Ok((tab, true))
    }

    pub(crate) async fn list_tabs(&self, scope_key: &str) -> Vec<BrowserTabSummary> {
        let handle = {
            let scopes = self.scopes.lock().await;
            scopes.get(scope_key).cloned()
        };
        let Some(handle) = handle else {
            return Vec::new();
        };
        let live_tabs: Vec<Arc<ManagedTab>> = {
            let mut scope = handle.lock().await;
            let closed_ids: Vec<(String, String)> = scope
                .tabs
                .iter()
                .filter(|(_, tab)| tab.page.is_closed())
                .map(|(id, tab)| (id.clone(), tab.name.clone()))
                .collect();
            for (id, name) in closed_ids {
                scope.remove_tab(&id, Some(&name));
                self.tabs_by_id.write().remove(&id);
            }
            scope.tabs.values().cloned().collect()
        };
        let mut summaries = Vec::with_capacity(live_tabs.len());
        for tab in live_tabs {
            summaries.push(tab.summary().await);
        }
        summaries.sort_by(|a, b| a.name.cmp(&b.name));
        summaries
    }

    pub async fn close_tab(&self, tab_id: &str) -> Result<(), String> {
        let removed = self.tabs_by_id.write().remove(tab_id);
        let Some(tab) = removed else {
            return Ok(());
        };
        let handle = {
            let scopes = self.scopes.lock().await;
            scopes.get(&tab.scope_key).cloned()
        };
        if let Some(handle) = handle {
            let mut scope = handle.lock().await;
            scope.remove_tab(tab_id, Some(&tab.name));
        }
        let _ = tab.page.close().await;
        Ok(())
    }

    pub async fn close_scope(&self, scope_key: &str, force_all: bool) {
        close_scope_parts(&self.scopes, &self.tabs_by_id, scope_key, force_all).await;
    }

    /// Closes all scopes (both shared and isolated) whose workspace directory or scope key matches
    /// or sits under any of `roots`, concurrently bounded by `deadline`.
    pub async fn close_scopes_under(&self, roots: &[String], deadline: Instant) {
        let entries: Vec<(String, Arc<Mutex<ScopeState>>)> = {
            let scopes = self.scopes.lock().await;
            scopes
                .iter()
                .map(|(k, v)| (k.clone(), Arc::clone(v)))
                .collect()
        };
        let mut matching = Vec::new();
        for (key, handle) in entries {
            let workspace = handle.lock().await.workspace_dir.clone();
            let candidate = workspace.as_deref().unwrap_or(key.as_str());
            let candidate_path = Path::new(candidate);
            if roots
                .iter()
                .any(|root| candidate_path.starts_with(Path::new(root)))
            {
                matching.push(key);
            }
        }
        if matching.is_empty() {
            return;
        }
        let close_all = async {
            let mut set = tokio::task::JoinSet::new();
            for key in matching {
                let scopes = Arc::clone(&self.scopes);
                let tabs_by_id = Arc::clone(&self.tabs_by_id);
                set.spawn(async move {
                    close_scope_parts(&scopes, &tabs_by_id, &key, true).await;
                });
            }
            while set.join_next().await.is_some() {}
        };
        let _ = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), close_all).await;
    }

    /// Runs `js_for_scheme(tab.color_scheme)` on every live `file://` tab across all scopes,
    /// pre-computing scripts per distinct color scheme and evaluating concurrently with a 2s
    /// per-tab timeout.
    pub async fn run_local_script_all(
        &self,
        mut js_for_scheme: impl FnMut(BrowserColorScheme) -> String,
    ) {
        let tabs: Vec<Arc<ManagedTab>> = self
            .tabs_by_id
            .read()
            .values()
            .filter(|tab| !tab.page.is_closed() && tab.page.url().starts_with("file://"))
            .cloned()
            .collect();
        if tabs.is_empty() {
            return;
        }
        let mut script_cache: HashMap<BrowserColorScheme, Arc<str>> = HashMap::new();
        let mut tasks = tokio::task::JoinSet::new();
        for tab in tabs {
            let scheme = *tab.color_scheme.lock();
            let js = Arc::clone(
                script_cache
                    .entry(scheme)
                    .or_insert_with(|| Arc::from(js_for_scheme(scheme))),
            );
            tasks.spawn(async move {
                let _ =
                    tokio::time::timeout(Duration::from_secs(2), tab.page.evaluate_expression(&js))
                        .await;
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    /// Reaps idle non-persistent headless tabs older than `idle_close_secs`.
    pub async fn reap_idle(&self, idle_close_secs: u64) {
        if idle_close_secs == 0 {
            return;
        }
        let cutoff = Duration::from_secs(idle_close_secs);
        let now = Instant::now();
        let handles: Vec<Arc<Mutex<ScopeState>>> = {
            let scopes = self.scopes.lock().await;
            scopes.values().cloned().collect()
        };
        for handle in handles {
            let mut scope = handle.lock().await;
            if scope.headed || scope.cdp_url.is_some() {
                continue;
            }
            let removed = remove_matching_tabs(&mut scope, |tab| {
                !tab.persist.load(Ordering::Acquire)
                    && now.saturating_duration_since(*tab.last_used.lock()) >= cutoff
            });
            for tab in &removed {
                self.tabs_by_id.write().remove(&tab.id);
            }
            let old_ctx = if scope.tabs.is_empty() {
                scope.context.take()
            } else {
                None
            };
            drop(scope);

            for tab in removed {
                let _ = tab.page.close().await;
            }
            if let Some(ctx) = old_ctx {
                let _ = ctx.close().await;
            }
        }
    }

    pub async fn shutdown(&self) {
        let all_keys: Vec<String> = {
            let scopes = self.scopes.lock().await;
            scopes.keys().cloned().collect()
        };
        for key in all_keys {
            self.close_scope(&key, true).await;
        }
        self.pool.lock().await.shutdown().await;
    }
}

fn remove_matching_tabs(
    scope: &mut ScopeState,
    mut pred: impl FnMut(&Arc<ManagedTab>) -> bool,
) -> Vec<Arc<ManagedTab>> {
    let ids: Vec<(String, String)> = scope
        .tabs
        .iter()
        .filter(|(_, tab)| pred(tab))
        .map(|(id, tab)| (id.clone(), tab.name.clone()))
        .collect();
    let mut removed = Vec::with_capacity(ids.len());
    for (id, name) in ids {
        if let Some(tab) = scope.remove_tab(&id, Some(&name)) {
            removed.push(tab);
        }
    }
    removed
}

async fn close_scope_parts(
    scopes: &Arc<Mutex<HashMap<String, Arc<Mutex<ScopeState>>>>>,
    tabs_by_id: &Arc<parking_lot::RwLock<HashMap<String, Arc<ManagedTab>>>>,
    scope_key: &str,
    force_all: bool,
) {
    let handle = {
        let guard = scopes.lock().await;
        guard.get(scope_key).cloned()
    };
    let Some(handle) = handle else {
        return;
    };
    let mut scope = handle.lock().await;
    let is_cdp = scope.cdp_url.is_some();
    let removed = remove_matching_tabs(&mut scope, |t| {
        force_all || !t.persist.load(Ordering::Acquire)
    });
    for tab in &removed {
        tabs_by_id.write().remove(&tab.id);
    }
    let empty = scope.tabs.is_empty();
    let old_ctx = if empty && !is_cdp {
        scope.context.take()
    } else {
        None
    };
    drop(scope);

    let mut close_tasks = tokio::task::JoinSet::new();
    for tab in removed {
        close_tasks.spawn(async move {
            let _ = tab.page.close().await;
        });
    }
    while close_tasks.join_next().await.is_some() {}
    if let Some(ctx) = old_ctx {
        let _ = ctx.close().await;
    }
    if empty {
        let mut guard = scopes.lock().await;
        if let Some(current) = guard.get(scope_key) {
            if Arc::ptr_eq(current, &handle) && handle.lock().await.tabs.is_empty() {
                guard.remove(scope_key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn release_tool_handle_waits_for_last_clone() {
        let service = BrowserService::new();
        let fallback =
            std::env::temp_dir().join(format!("axo-browser-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&fallback).unwrap();
        service.tool_refs.lock().insert("isolated:s1".into(), 2);

        service.release_tool_handle("isolated:s1", &fallback).await;
        assert!(fallback.exists());

        service.release_tool_handle("isolated:s1", &fallback).await;
        assert!(!fallback.exists());
    }
}
