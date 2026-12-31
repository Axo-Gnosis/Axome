use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axo::{SessionTools, Target};
use axo_agent::{ExecutionMode, Replay, Tool, ToolContext, ToolError, ToolOutput};
use axo_ai::{ToolCall, UserBlock};
use base64::Engine as _;
use playwright_rs::protocol::{Page, Viewport};
use playwright_rs::{GotoOptions, ScreenshotOptions};
use serde::Deserialize;
use serde_json::{json, Value};
use url::Url;

use crate::output::{bound_output, render_console_logs, render_network_logs};
use crate::policy::resolve_navigation_url;
use crate::service::{BrowserConfig, BrowserService};
use crate::tab::{
    capture_aria_snapshot, parse_wait_until, resolve_locator, save_spill_target,
    settle_after_action, ManagedTab, TelemetryDelta,
};
use crate::viewer::{BrowserColorScheme, BrowserEvent, BrowserTabSummary};

const MAX_BATCH_STEPS: usize = 12;
const DEFAULT_TAB: &str = "main";

const GUIDELINES: &[Cow<'static, str>] = &[
    Cow::Borrowed("Use `browser` for interactive web pages, localhost UI verification, local HTML/SVG previews (`local://...` or workspace files), console/network errors, JS evaluation, and screenshots. For static docs/URLs, prefer `web_fetch`."),
    Cow::Borrowed("Pass `present: true` on `open` or `goto` when you want to show the URL or local file directly to the user in the host's browser pane; pass `isolated: true` on `open` when you need a clean cookie jar separate from the workspace browser."),
    Cow::Borrowed("Batch sequential operations in `steps` (e.g. `open` + `snapshot`, or `click` + `snapshot`) to save turns. Use `resize` or `width`/`height` on `open` for responsive layout checks."),
    Cow::Borrowed("Prefer `snapshot` (AI ARIA tree with `@e1` refs) before acting; use `screenshot` when visual layout confirmation is needed."),
    Cow::Borrowed("New console errors, failed network requests, and auto-handled JS dialogs are appended automatically after each call."),
];

pub struct BrowserTool {
    service: Arc<BrowserService>,
    session_tools: Arc<SessionTools>,
    shared_scope_key: String,
    isolated_scope_key: String,
    session_id: String,
    fallback_spill_dir: PathBuf,
    config: BrowserConfig,
    parameters: Value,
}

impl BrowserTool {
    pub fn new(
        service: Arc<BrowserService>,
        session_tools: Arc<SessionTools>,
        shared_scope_key: String,
        isolated_scope_key: String,
        session_id: String,
        config: BrowserConfig,
    ) -> Self {
        let fallback_spill_dir = config.spill_dir.join(&session_id);
        Self {
            service,
            session_tools,
            shared_scope_key,
            isolated_scope_key,
            session_id,
            fallback_spill_dir,
            config,
            parameters: build_parameters_schema(),
        }
    }

    fn scope_for(&self, isolated: Option<bool>) -> &str {
        if isolated.unwrap_or(false) {
            &self.isolated_scope_key
        } else {
            &self.shared_scope_key
        }
    }

    async fn resolve_tab(
        &self,
        tab_name: &str,
        isolated: Option<bool>,
    ) -> Result<Arc<ManagedTab>, String> {
        if let Some(iso) = isolated {
            return self
                .service
                .find_tab_by_name(self.scope_for(Some(iso)), tab_name)
                .await
                .ok_or_else(|| {
                    format!("No open tab named '{tab_name}'. Call action 'open' first.")
                });
        }
        if let Some(tab) = self
            .service
            .find_tab_by_name(&self.isolated_scope_key, tab_name)
            .await
        {
            return Ok(tab);
        }
        if let Some(tab) = self
            .service
            .find_tab_by_name(&self.shared_scope_key, tab_name)
            .await
        {
            return Ok(tab);
        }
        Err(format!(
            "No open tab named '{tab_name}'. Call action 'open' first."
        ))
    }

    async fn apply_local_theme_if_needed(&self, tab: &ManagedTab) {
        if !tab.page.url().starts_with("file://") {
            return;
        }
        if let Some(script) = self.service.local_apply_script() {
            let _ = tab.page.evaluate_expression(&script).await;
        }
    }

    async fn present_if_requested(
        &self,
        tab: &ManagedTab,
        raw_url: Option<&str>,
        present: Option<bool>,
    ) -> (BrowserTabSummary, bool) {
        let mut summary = tab.summary().await;
        summary.display_url = raw_url
            .map(str::trim)
            .filter(|u| u.starts_with("local://"))
            .map(str::to_owned);
        if present.unwrap_or(false) {
            self.service.emit_event(BrowserEvent::TabPresented {
                tab: summary.clone(),
                session_id: Some(self.session_id.clone()),
            });
            (summary, true)
        } else {
            (summary, false)
        }
    }

    async fn resolve_url(&self, raw: &str) -> Result<Url, String> {
        let local_dir = match self.session_tools.schemes.exact("local://") {
            Some(url) => match self.session_tools.schemes.resolve(&url).await {
                Ok(Target::File { path, .. }) => Some(path),
                _ => None,
            },
            None => None,
        };
        let workspace_dir = self.session_tools.schemes.context().cwd.as_path();
        resolve_navigation_url(raw, Some(workspace_dir), local_dir.as_deref())
    }
}

fn step_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["action"],
        "properties": {
            "action": {
                "type": "string",
                "enum": [
                    "open", "goto", "back", "forward", "reload", "resize", "tabs", "close",
                    "snapshot", "text", "screenshot",
                    "click", "dblclick", "hover", "fill", "type", "press", "select",
                    "check", "uncheck", "scroll", "click_at", "upload_file",
                    "wait_for", "eval", "logs", "network"
                ],
                "description": "Browser action to perform."
            },
            "tab": { "type": "string", "description": "Named tab (default: \"main\")." },
            "url": { "type": "string", "description": "Target URL (http/https, local://..., or a file inside the workspace)." },
            "present": { "type": "boolean", "description": "Surface this tab in the host's visible browser pane (for `open` / `goto`)." },
            "isolated": { "type": "boolean", "description": "Use a session-isolated browser context instead of the shared workspace browser context." },
            "width": { "type": "integer", "minimum": 240, "maximum": 3840, "description": "Viewport width in CSS pixels (must be paired with `height` on `open`; required on `resize`)." },
            "height": { "type": "integer", "minimum": 240, "maximum": 2160, "description": "Viewport height in CSS pixels (must be paired with `width` on `open`; required on `resize`)." },
            "headed": { "type": "boolean", "description": "Launch a visible browser window (for `open`)." },
            "persist": { "type": "boolean", "description": "Keep this tab alive past session end / idle reap (for `open`)." },
            "cdp_url": { "type": "string", "description": "Optional Chrome DevTools Protocol URL to attach to an existing browser." },
            "wait_until": { "type": "string", "enum": ["domcontentloaded", "load", "networkidle", "commit"] },
            "all": { "type": "boolean", "description": "Close all non-persistent tabs in the target scope (for `close`)." },
            "target": { "type": "string", "description": "ARIA ref from `snapshot` (e.g. \"@e12\") or CSS/text locator." },
            "selector": { "type": "string", "description": "Optional CSS/ARIA locator scope for `snapshot`, `text`, `screenshot`, or `wait_for`." },
            "depth": { "type": "integer", "minimum": 1, "maximum": 32, "description": "Max ARIA tree depth for `snapshot`." },
            "boxes": { "type": "boolean", "description": "Include bounding boxes in `snapshot`." },
            "full_page": { "type": "boolean", "description": "Capture full scrollable page in `screenshot`." },
            "text": { "type": "string", "description": "Text to fill, type, or wait for." },
            "key": { "type": "string", "description": "Keyboard key to press (e.g. \"Enter\", \"Escape\", \"Control+A\")." },
            "values": { "type": "array", "items": { "type": "string" }, "description": "Option value(s) for `select`." },
            "dx": { "type": "number", "description": "Horizontal scroll delta in pixels (default 0)." },
            "dy": { "type": "number", "description": "Vertical scroll delta in pixels (default 500)." },
            "x": { "type": "number", "description": "Viewport X coordinate for `click_at`." },
            "y": { "type": "number", "description": "Viewport Y coordinate for `click_at`." },
            "paths": { "type": "array", "items": { "type": "string" }, "description": "Local file path(s) for `upload_file`." },
            "timeout_ms": { "type": "integer", "minimum": 100, "maximum": 60000, "description": "Timeout in ms for `wait_for` (default 10000)." },
            "expression": { "type": "string", "description": "JavaScript expression to evaluate in page context (for `eval`)." },
            "clear": { "type": "boolean", "description": "Clear stored logs/network entries after reading." },
            "failed_only": { "type": "boolean", "description": "Return only 4xx/5xx/failed requests (for `network`)." }
        }
    })
}

fn build_parameters_schema() -> Value {
    let step = step_schema();
    let mut props = step
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    props.insert(
        "steps".to_owned(),
        json!({
            "type": "array",
            "minItems": 1,
            "maxItems": MAX_BATCH_STEPS,
            "items": step,
            "description": "Batch of sequential actions to run in one call (use either `action` or `steps`, not both)."
        }),
    );
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": props
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserStep {
    action: String,
    tab: Option<String>,
    url: Option<String>,
    present: Option<bool>,
    isolated: Option<bool>,
    width: Option<u32>,
    height: Option<u32>,
    headed: Option<bool>,
    persist: Option<bool>,
    cdp_url: Option<String>,
    wait_until: Option<String>,
    all: Option<bool>,
    target: Option<String>,
    selector: Option<String>,
    depth: Option<i32>,
    boxes: Option<bool>,
    full_page: Option<bool>,
    text: Option<String>,
    key: Option<String>,
    values: Option<Vec<String>>,
    dx: Option<f64>,
    dy: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    paths: Option<Vec<String>>,
    timeout_ms: Option<u64>,
    expression: Option<String>,
    clear: Option<bool>,
    failed_only: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserBatchArgs {
    steps: Vec<BrowserStep>,
}

fn parse_steps(args: Value) -> Result<Vec<BrowserStep>, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| "Browser arguments must be a JSON object".to_owned())?;
    if obj.contains_key("steps") {
        if obj.contains_key("action") {
            return Err("Provide either `action` or `steps`, not both".to_owned());
        }
        let batch: BrowserBatchArgs = serde_json::from_value(args)
            .map_err(|err| format!("Invalid browser arguments: {err}"))?;
        if batch.steps.is_empty() {
            return Err("`steps` must contain at least one action".to_owned());
        }
        if batch.steps.len() > MAX_BATCH_STEPS {
            return Err(format!("`steps` exceeds maximum of {MAX_BATCH_STEPS}"));
        }
        return Ok(batch.steps);
    }
    if obj.contains_key("action") {
        let step: BrowserStep = serde_json::from_value(args)
            .map_err(|err| format!("Invalid browser arguments: {err}"))?;
        return Ok(vec![step]);
    }
    Err("Provide either `action` or `steps`".to_owned())
}

impl Drop for BrowserTool {
    fn drop(&mut self) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let service = Arc::clone(&self.service);
            let isolated_scope_key = self.isolated_scope_key.clone();
            let fallback_dir = self.fallback_spill_dir.clone();
            handle.spawn(async move {
                service
                    .release_tool_handle(&isolated_scope_key, &fallback_dir)
                    .await;
            });
        }
    }
}

#[async_trait]
impl Tool for BrowserTool {
    fn name(&self) -> &str {
        "browser"
    }

    fn description(&self) -> &str {
        "Drive a Chromium-based browser via Playwright: open pages (including local:// and workspace HTML files), inspect AI ARIA snapshots (@e1 refs), click/fill/type/eval, resize viewports, capture screenshots, present tabs to the user, and read console/network errors."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn replay(&self, _call: &ToolCall) -> Replay {
        Replay::Never
    }

    fn prompt_guidelines(&self) -> &[Cow<'static, str>] {
        GUIDELINES
    }

    async fn execute(&self, cx: ToolContext) -> Result<ToolOutput, ToolError> {
        if !self.config.enabled {
            return Err(ToolError("Browser tool is disabled in settings.".into()));
        }
        self.service.reap_idle(self.config.idle_close_secs).await;

        let steps = parse_steps(Value::Object(cx.call.arguments.clone())).map_err(ToolError)?;

        let run = self.run_steps(steps);
        tokio::select! {
            biased;
            _ = cx.cancel.cancelled() => Err(ToolError("Browser operation cancelled".to_owned())),
            res = run => res.map_err(ToolError),
        }
    }
}

struct StepOutcome {
    action: String,
    tab: String,
    tab_id: Option<String>,
    presented: bool,
    text: String,
    raw_text: Option<String>,
    image: Option<(String, Vec<u8>)>,
    url: Option<String>,
    title: Option<String>,
    spilled_path: Option<String>,
    delta: TelemetryDelta,
}

struct StepError {
    message: String,
    delta: TelemetryDelta,
}

impl From<String> for StepError {
    fn from(message: String) -> Self {
        Self {
            message,
            delta: TelemetryDelta::default(),
        }
    }
}

impl BrowserTool {
    async fn run_steps(&self, steps: Vec<BrowserStep>) -> Result<ToolOutput, String> {
        let mut inline_parts: Vec<String> = Vec::new();
        let mut raw_parts: Vec<String> = Vec::new();
        let mut steps_merged = false;
        let mut content: Vec<UserBlock> = Vec::new();
        let mut telemetry = TelemetryDelta::default();
        let mut step_summaries: Vec<String> = Vec::new();
        let mut last_tab = DEFAULT_TAB.to_owned();
        let mut last_tab_id: Option<String> = None;
        let mut any_presented = false;
        let mut last_url: Option<String> = None;
        let mut last_title: Option<String> = None;
        let mut screenshot_path: Option<String> = None;
        let mut has_screenshot = false;

        let step_count = steps.len();
        for (idx, step) in steps.into_iter().enumerate() {
            let action = step.action.clone();
            let is_last = idx + 1 == step_count;
            let outcome = match self.run_single(step, is_last).await {
                Ok(o) => o,
                Err(step_err) => {
                    telemetry
                        .console_errors
                        .extend(step_err.delta.console_errors);
                    telemetry
                        .failed_requests
                        .extend(step_err.delta.failed_requests);
                    telemetry.dialogs.extend(step_err.delta.dialogs);

                    let msg = if step_count > 1 {
                        format!(
                            "Step {}/{step_count} ({action}) failed: {}",
                            idx + 1,
                            step_err.message
                        )
                    } else {
                        step_err.message
                    };
                    let (body, _) = bound_output(
                        &msg,
                        &msg,
                        false,
                        &telemetry,
                        Some(self.session_tools.as_ref()),
                        &self.fallback_spill_dir,
                    )
                    .await;
                    return Err(body);
                }
            };

            last_tab = outcome.tab;
            if let Some(id) = outcome.tab_id {
                last_tab_id = Some(id);
            }
            any_presented |= outcome.presented;
            if let Some(u) = outcome.url {
                last_url = Some(u);
            }
            if let Some(t) = outcome.title {
                last_title = Some(t);
            }
            if let Some(p) = outcome.spilled_path {
                screenshot_path = Some(p);
            }
            telemetry
                .console_errors
                .extend(outcome.delta.console_errors);
            telemetry
                .failed_requests
                .extend(outcome.delta.failed_requests);
            telemetry.dialogs.extend(outcome.delta.dialogs);

            step_summaries.push(outcome.action);
            if outcome.raw_text.is_some() {
                steps_merged = true;
            }
            if !outcome.text.is_empty() {
                raw_parts.push(outcome.raw_text.unwrap_or_else(|| outcome.text.clone()));
                inline_parts.push(outcome.text);
            }
            if let Some((mime_type, bytes)) = outcome.image {
                has_screenshot = true;
                let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                content.push(UserBlock::Image {
                    data: Arc::from(encoded),
                    mime_type,
                });
            }
        }

        let inline_body = inline_parts.join("\n\n");
        let raw_body = raw_parts.join("\n\n");
        let (body, output_spill) = bound_output(
            &inline_body,
            &raw_body,
            steps_merged,
            &telemetry,
            Some(self.session_tools.as_ref()),
            &self.fallback_spill_dir,
        )
        .await;
        let spilled_path = output_spill.or(screenshot_path);

        content.insert(0, UserBlock::Text { text: body });

        let details = json!({
            "action": step_summaries.first().cloned().unwrap_or_default(),
            "steps": step_summaries,
            "tab": last_tab,
            "tabId": last_tab_id,
            "presented": any_presented,
            "url": last_url,
            "title": last_title,
            "consoleErrors": telemetry.console_errors.len(),
            "failedRequests": telemetry.failed_requests.len(),
            "spilledPath": spilled_path,
            "hasScreenshot": has_screenshot,
        });

        Ok(ToolOutput {
            content,
            details: Some(details),
            is_error: false,
            ..ToolOutput::default()
        })
    }
    async fn run_single(
        &self,
        step: BrowserStep,
        need_title: bool,
    ) -> Result<StepOutcome, StepError> {
        let tab_name = step.tab.clone().unwrap_or_else(|| DEFAULT_TAB.to_owned());
        let action = step.action.clone();

        match action.as_str() {
            "open" => {
                let parsed = match step.url.as_deref() {
                    Some(raw) => Some(self.resolve_url(raw).await?),
                    None => None,
                };
                let isolated = step.isolated.unwrap_or(false);
                let scope_key = self.scope_for(Some(isolated));
                let (tab, _) = self
                    .service
                    .open_or_get_tab(
                        scope_key,
                        Some(self.shared_scope_key.as_str()),
                        isolated,
                        Some(&tab_name),
                        &self.config,
                        step.headed,
                        step.cdp_url.as_deref(),
                        step.persist,
                        BrowserColorScheme::Auto,
                    )
                    .await?;
                tab.touch();

                if let (Some(w), Some(h)) = (step.width, step.height) {
                    let _ = tab
                        .page
                        .set_viewport_size(Viewport {
                            width: w.clamp(240, 3840),
                            height: h.clamp(240, 2160),
                        })
                        .await;
                }
                if let Some(ref url) = parsed {
                    if let Err(err) =
                        navigate_page(&tab.page, url, step.wait_until.as_deref()).await
                    {
                        return Err(StepError {
                            message: format!("Failed to open '{url}': {err}"),
                            delta: tab.drain_delta(),
                        });
                    }
                    self.apply_local_theme_if_needed(&tab).await;
                }
                let (summary, presented) = self
                    .present_if_requested(&tab, step.url.as_deref(), step.present)
                    .await;

                let landed = summary.url;
                let title = if need_title {
                    summary.title
                } else {
                    String::new()
                };
                let delta = tab.drain_delta();
                Ok(StepOutcome {
                    action,
                    tab: tab_name.clone(),
                    tab_id: Some(tab.id.clone()),
                    presented,
                    text: if title.is_empty() {
                        format!("Opened tab '{tab_name}': {landed}")
                    } else {
                        format!("Opened tab '{tab_name}': {landed} ({title})")
                    },
                    raw_text: None,
                    image: None,
                    url: Some(landed),
                    title: need_title.then_some(title),
                    spilled_path: None,
                    delta,
                })
            }

            "tabs" => {
                let shared = self.service.list_tabs(&self.shared_scope_key).await;
                let isolated = self.service.list_tabs(&self.isolated_scope_key).await;
                let mut lines = Vec::new();
                for t in shared {
                    lines.push(format!(
                        "- {}: {} ({}){}",
                        t.name,
                        t.url,
                        t.title,
                        if t.persist { " [persist]" } else { "" }
                    ));
                }
                for t in isolated {
                    lines.push(format!(
                        "- {}: {} ({}) [isolated]{}",
                        t.name,
                        t.url,
                        t.title,
                        if t.persist { " [persist]" } else { "" }
                    ));
                }
                let text = if lines.is_empty() {
                    "No open browser tabs.".to_owned()
                } else {
                    lines.join("\n")
                };
                Ok(StepOutcome {
                    action,
                    tab: tab_name,
                    tab_id: None,
                    presented: false,
                    text,
                    raw_text: None,
                    image: None,
                    url: None,
                    title: None,
                    spilled_path: None,
                    delta: TelemetryDelta::default(),
                })
            }

            "close" => {
                if step.all.unwrap_or(false) {
                    let scope_key = self.scope_for(step.isolated);
                    self.service.close_scope(scope_key, false).await;
                    return Ok(StepOutcome {
                        action,
                        tab: tab_name,
                        tab_id: None,
                        presented: false,
                        text: "Closed all non-persistent browser tabs for this scope.".to_owned(),
                        raw_text: None,
                        image: None,
                        url: None,
                        title: None,
                        spilled_path: None,
                        delta: TelemetryDelta::default(),
                    });
                }
                let tab = self.resolve_tab(&tab_name, step.isolated).await?;
                self.service.close_tab(&tab.id).await?;
                Ok(StepOutcome {
                    action,
                    tab: tab_name.clone(),
                    tab_id: Some(tab.id.clone()),
                    presented: false,
                    text: format!("Closed tab '{tab_name}'."),
                    raw_text: None,
                    image: None,
                    url: None,
                    title: None,
                    spilled_path: None,
                    delta: TelemetryDelta::default(),
                })
            }

            _ => self.run_tab_action(step, tab_name, need_title).await,
        }
    }

    async fn run_tab_action(
        &self,
        step: BrowserStep,
        tab_name: String,
        need_title: bool,
    ) -> Result<StepOutcome, StepError> {
        let tab = self.resolve_tab(&tab_name, step.isolated).await?;
        tab.touch();

        let action = step.action.clone();
        let mut image: Option<(String, Vec<u8>)> = None;
        let mut spilled_path: Option<String> = None;
        let mut raw_text: Option<String> = None;
        let mut presented = false;

        let res: Result<String, String> = async {
            let text = match action.as_str() {
                "goto" => {
                    let raw = step
                        .url
                        .as_deref()
                        .ok_or_else(|| "goto requires `url`".to_owned())?;
                    let url = self
                        .resolve_url(raw)
                        .await
                        .map_err(|err| format!("goto failed: {err}"))?;
                    navigate_page(&tab.page, &url, step.wait_until.as_deref())
                        .await
                        .map_err(|err| format!("goto failed: {err}"))?;
                    self.apply_local_theme_if_needed(&tab).await;
                    let (summary, was_presented) = self
                        .present_if_requested(&tab, Some(raw), step.present)
                        .await;
                    presented = was_presented;
                    format!("Navigated to {}", summary.url)
                }

                "back" => {
                    tab.page
                        .go_back(None)
                        .await
                        .map_err(|err| format!("back failed: {err}"))?;
                    format!("Navigated back to {}", tab.page.url())
                }

                "forward" => {
                    tab.page
                        .go_forward(None)
                        .await
                        .map_err(|err| format!("forward failed: {err}"))?;
                    format!("Navigated forward to {}", tab.page.url())
                }

                "reload" => {
                    tab.page
                        .reload(None)
                        .await
                        .map_err(|err| format!("reload failed: {err}"))?;
                    self.apply_local_theme_if_needed(&tab).await;
                    format!("Reloaded {}", tab.page.url())
                }

                "resize" => {
                    let width = step
                        .width
                        .ok_or_else(|| "resize requires `width`".to_owned())?
                        .clamp(240, 3840);
                    let height = step
                        .height
                        .ok_or_else(|| "resize requires `height`".to_owned())?
                        .clamp(240, 2160);
                    tab.page
                        .set_viewport_size(Viewport { width, height })
                        .await
                        .map_err(|err| format!("resize failed: {err}"))?;
                    format!("Resized viewport to {width}x{height}")
                }

                "snapshot" => {
                    let depth = step.depth.map(|d| d.clamp(1, 32));
                    capture_aria_snapshot(
                        &tab.page,
                        step.selector.as_deref(),
                        depth,
                        step.boxes.unwrap_or(false),
                    )
                    .await?
                }

                "text" => {
                    let sel = clean_opt(step.selector.as_deref()).unwrap_or("body");
                    let loc = resolve_locator(&tab.page, sel);
                    loc.inner_text()
                        .await
                        .map_err(|err| format!("text('{sel}') failed: {err}"))?
                }

                "screenshot" => {
                    let opts = ScreenshotOptions::builder()
                        .full_page(step.full_page.unwrap_or(false))
                        .build();
                    let target_sel = clean_opt(step.selector.as_deref())
                        .or_else(|| clean_opt(step.target.as_deref()));
                    let bytes = match target_sel {
                        Some(sel) => {
                            let loc = resolve_locator(&tab.page, sel);
                            loc.screenshot(Some(opts))
                                .await
                                .map_err(|err| format!("screenshot('{sel}') failed: {err}"))?
                        }
                        None => tab
                            .page
                            .screenshot(Some(opts))
                            .await
                            .map_err(|err| format!("screenshot failed: {err}"))?,
                    };
                    let saved = save_spill_target(
                        Some(self.session_tools.as_ref()),
                        &self.fallback_spill_dir,
                        "screenshot",
                        "png",
                        &bytes,
                    )
                    .await;
                    let note = match &saved {
                        Some(p) => {
                            format!("Captured screenshot ({} bytes, saved to {p})", bytes.len())
                        }
                        None => format!("Captured screenshot ({} bytes)", bytes.len()),
                    };
                    spilled_path = saved;
                    image = Some(("image/png".to_owned(), bytes));
                    note
                }

                "click" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "click")?;
                    loc.click(None)
                        .await
                        .map_err(|err| format!("click('{target}') failed: {err}"))?;
                    settle_after_action(&tab.page).await;
                    format!("Clicked {target}")
                }

                "dblclick" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "dblclick")?;
                    loc.dblclick(None)
                        .await
                        .map_err(|err| format!("dblclick('{target}') failed: {err}"))?;
                    settle_after_action(&tab.page).await;
                    format!("Double-clicked {target}")
                }

                "hover" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "hover")?;
                    loc.hover(None)
                        .await
                        .map_err(|err| format!("hover('{target}') failed: {err}"))?;
                    format!("Hovered {target}")
                }

                "fill" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "fill")?;
                    let text = step
                        .text
                        .as_deref()
                        .ok_or_else(|| "fill requires `text`".to_owned())?;
                    loc.fill(text, None)
                        .await
                        .map_err(|err| format!("fill('{target}') failed: {err}"))?;
                    format!("Filled {target}")
                }

                "type" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "type")?;
                    let text = step
                        .text
                        .as_deref()
                        .ok_or_else(|| "type requires `text`".to_owned())?;
                    loc.press_sequentially(text, None)
                        .await
                        .map_err(|err| format!("type('{target}') failed: {err}"))?;
                    format!("Typed into {target}")
                }

                "press" => {
                    let key = step
                        .key
                        .as_deref()
                        .ok_or_else(|| "press requires `key`".to_owned())?;
                    if let Some(target) = clean_opt(step.target.as_deref()) {
                        let loc = resolve_locator(&tab.page, target);
                        loc.press(key, None)
                            .await
                            .map_err(|err| format!("press('{key}' on '{target}') failed: {err}"))?;
                    } else {
                        tab.page
                            .keyboard()
                            .press(key, None)
                            .await
                            .map_err(|err| format!("press('{key}') failed: {err}"))?;
                    }
                    settle_after_action(&tab.page).await;
                    format!("Pressed {key}")
                }

                "select" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "select")?;
                    let values = step
                        .values
                        .as_deref()
                        .filter(|v| !v.is_empty())
                        .ok_or_else(|| "select requires non-empty `values`".to_owned())?;
                    if values.len() == 1 {
                        loc.select_option(values[0].as_str(), None)
                            .await
                            .map_err(|err| format!("select('{target}') failed: {err}"))?;
                    } else {
                        let refs: Vec<&str> = values.iter().map(String::as_str).collect();
                        loc.select_option_multiple(&refs, None)
                            .await
                            .map_err(|err| format!("select('{target}') failed: {err}"))?;
                    }
                    format!("Selected {:?} on {target}", values)
                }

                "check" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "check")?;
                    loc.check(None)
                        .await
                        .map_err(|err| format!("check('{target}') failed: {err}"))?;
                    format!("Checked {target}")
                }

                "uncheck" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "uncheck")?;
                    loc.uncheck(None)
                        .await
                        .map_err(|err| format!("uncheck('{target}') failed: {err}"))?;
                    format!("Unchecked {target}")
                }

                "scroll" => {
                    let dx = step.dx.unwrap_or(0.0);
                    let dy = step.dy.unwrap_or(500.0);
                    tab.page
                        .mouse()
                        .wheel(dx, dy)
                        .await
                        .map_err(|err| format!("scroll failed: {err}"))?;
                    format!("Scrolled ({dx}, {dy})")
                }

                "click_at" => {
                    let x = step.x.ok_or_else(|| "click_at requires `x`".to_owned())?;
                    let y = step.y.ok_or_else(|| "click_at requires `y`".to_owned())?;
                    tab.page
                        .mouse()
                        .click(x, y, None)
                        .await
                        .map_err(|err| format!("click_at({x}, {y}) failed: {err}"))?;
                    settle_after_action(&tab.page).await;
                    format!("Clicked at ({x}, {y})")
                }

                "upload_file" => {
                    let (target, loc) = require_target_locator(&tab.page, &step, "upload_file")?;
                    let paths = step
                        .paths
                        .as_deref()
                        .filter(|p| !p.is_empty())
                        .ok_or_else(|| "upload_file requires non-empty `paths`".to_owned())?;
                    if paths.len() == 1 {
                        let path = PathBuf::from(&paths[0]);
                        loc.set_input_files(&path, None)
                            .await
                            .map_err(|err| format!("upload_file failed: {err}"))?;
                    } else {
                        let bufs: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
                        let refs: Vec<&PathBuf> = bufs.iter().collect();
                        loc.set_input_files_multiple(&refs, None)
                            .await
                            .map_err(|err| format!("upload_file failed: {err}"))?;
                    }
                    format!("Uploaded {} file(s) to {target}", paths.len())
                }

                "wait_for" => {
                    let timeout = Duration::from_millis(
                        step.timeout_ms
                            .map(|t| t.clamp(100, 60_000))
                            .unwrap_or(10_000),
                    );
                    if let Some(sel) = clean_opt(step.selector.as_deref())
                        .or_else(|| clean_opt(step.target.as_deref()))
                    {
                        let loc = resolve_locator(&tab.page, sel);
                        tokio::time::timeout(timeout, loc.wait_for(None))
                            .await
                            .map_err(|_| format!("Timed out waiting for selector '{sel}'"))?
                            .map_err(|err| format!("wait_for('{sel}') failed: {err}"))?;
                        format!("Selector '{sel}' is ready")
                    } else if let Some(expected_text) = clean_opt(step.text.as_deref()) {
                        let loc = tab.page.locator(format!("text={expected_text}")).first();
                        tokio::time::timeout(timeout, loc.wait_for(None))
                            .await
                            .map_err(|_| format!("Timed out waiting for text '{expected_text}'"))?
                            .map_err(|err| format!("wait_for text failed: {err}"))?;
                        format!("Text '{expected_text}' appeared")
                    } else if let Some(url) = clean_opt(step.url.as_deref()) {
                        tokio::time::timeout(timeout, tab.page.wait_for_url(url, None))
                            .await
                            .map_err(|_| format!("Timed out waiting for URL '{url}'"))?
                            .map_err(|err| format!("wait_for url failed: {err}"))?;
                        format!("URL matched '{url}'")
                    } else {
                        return Err("wait_for requires `selector`, `text`, or `url`".to_owned());
                    }
                }

                "eval" => {
                    let expr = step
                        .expression
                        .as_deref()
                        .ok_or_else(|| "eval requires `expression`".to_owned())?;
                    let val: Value = tab
                        .page
                        .evaluate::<(), Value>(expr, None)
                        .await
                        .map_err(|err| format!("eval failed: {err}"))?;
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
                }

                "logs" => {
                    let entries = tab
                        .telemetry
                        .lock()
                        .all_console(step.clear.unwrap_or(false));
                    if entries.is_empty() {
                        "No console logs recorded.".to_owned()
                    } else {
                        let rendered = render_console_logs(&entries);
                        raw_text = rendered.raw;
                        rendered.inline
                    }
                }

                "network" => {
                    let entries = tab.telemetry.lock().all_network(
                        step.failed_only.unwrap_or(false),
                        step.clear.unwrap_or(false),
                    );
                    if entries.is_empty() {
                        "No matching network requests recorded.".to_owned()
                    } else {
                        let rendered = render_network_logs(&entries);
                        raw_text = rendered.raw;
                        rendered.inline
                    }
                }

                other => return Err(format!("Unknown browser action '{other}'")),
            };
            Ok(text)
        }
        .await;

        let delta = tab.drain_delta();
        let text = match res {
            Ok(text) => text,
            Err(message) => return Err(StepError { message, delta }),
        };

        let url = tab.page.url();
        let title = if need_title {
            Some(tab.page.title().await.unwrap_or_default())
        } else {
            None
        };

        Ok(StepOutcome {
            action,
            tab: tab_name,
            tab_id: Some(tab.id.clone()),
            presented,
            text,
            raw_text,
            image,
            url: Some(url),
            title,
            spilled_path,
            delta,
        })
    }
}

fn clean_opt(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

fn require_target_locator<'a>(
    page: &Page,
    step: &'a BrowserStep,
    action: &str,
) -> Result<(&'a str, playwright_rs::protocol::Locator), String> {
    let target = step
        .target
        .as_deref()
        .ok_or_else(|| format!("{action} requires `target`"))?;
    Ok((target, resolve_locator(page, target)))
}

async fn navigate_page(page: &Page, url: &Url, wait_until: Option<&str>) -> Result<(), String> {
    let opts = GotoOptions::new().wait_until(parse_wait_until(wait_until));
    page.goto(url.as_str(), Some(opts))
        .await
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_action_and_batched_steps() {
        let steps = parse_steps(json!({
            "action": "open",
            "url": "http://localhost:5173",
            "present": true,
            "isolated": false,
            "width": 1024,
            "height": 768
        }))
        .unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].action, "open");
        assert_eq!(steps[0].present, Some(true));
        assert_eq!(steps[0].isolated, Some(false));
        assert_eq!(steps[0].width, Some(1024));
        assert_eq!(steps[0].height, Some(768));

        let steps = parse_steps(json!({
            "steps": [
                {"action": "open", "url": "http://localhost:5173"},
                {"action": "resize", "width": 390, "height": 844},
                {"action": "snapshot", "boxes": true}
            ]
        }))
        .unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[1].action, "resize");
        assert_eq!(steps[1].width, Some(390));
        assert_eq!(steps[2].action, "snapshot");
        assert_eq!(steps[2].boxes, Some(true));
    }

    #[test]
    fn rejects_empty_oversized_mixed_and_unknown_fields() {
        assert!(parse_steps(json!({"steps": []})).is_err());

        let too_many = vec![json!({"action": "tabs"}); MAX_BATCH_STEPS + 1];
        assert!(parse_steps(json!({"steps": too_many})).is_err());

        let mixed = parse_steps(json!({
            "action": "open",
            "steps": [{"action": "tabs"}]
        }))
        .unwrap_err();
        assert!(mixed.contains("not both"));

        let unknown = parse_steps(json!({"action": "open", "bogus": 1})).unwrap_err();
        assert!(unknown.contains("unknown field"));
    }
}
