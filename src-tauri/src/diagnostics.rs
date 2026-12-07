//! Per-node page diagnostics: script errors, unhandled rejections, and a
//! snapshot of which sidebar tab types the page registered. The client has
//! no devtools in release builds, so this is the only way to see why a page
//! feature silently failed (for example the file previewer never registering).
//!
//! Only fixed-shape, bounded records are kept. The record never carries page
//! content, cookies, or query strings; token-shaped runs are masked.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Webview};

use crate::policy::connection_id;

/// Records kept per node; older ones are dropped.
const MAX_RECORDS_PER_NODE: usize = 50;
/// Upper bound on one error message after masking.
const MAX_MESSAGE_CHARS: usize = 400;
/// Tab types listed in the snapshot, longest first so the list stays short.
const MAX_TAB_TYPES: usize = 40;
/// The boot graph is much larger than the tab registry; do not truncate away
/// the very module being diagnosed (`sidebar-documentpreview` sorts after
/// `ui-plan`, beyond the first forty entries).
const MAX_BOOT_ENTRIES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageError {
    /// `error` for `window.onerror`, `rejection` for `unhandledrejection`.
    pub kind: String,
    /// Masked, truncated message.
    pub message: String,
    /// Source file basename only, never a full URL with a query.
    pub source: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

fn default_preview_state() -> String {
    "unseen".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabSnapshot {
    /// Sidebar tab kinds the page registered, sorted.
    pub tab_kinds: Vec<String>,
    /// Package ids present in the page's boot graph, sorted.
    pub boot_entries: Vec<String>,
    /// Whether the client's download hook saw the module loader.
    pub loader_seen: bool,
    /// documentpreview registration → factory → apply lifecycle.
    #[serde(default = "default_preview_state")]
    pub preview_state: String,
    #[serde(default)]
    pub preview_revision: String,
    #[serde(default)]
    pub preview_boot_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDiagnostics {
    pub errors: Vec<PageError>,
    pub snapshot: Option<TabSnapshot>,
}

#[derive(Default)]
pub struct Diagnostics {
    errors: Mutex<std::collections::HashMap<String, VecDeque<PageError>>>,
    snapshots: Mutex<std::collections::HashMap<String, TabSnapshot>>,
}

impl Diagnostics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_error(&self, id: &str, error: PageError) {
        let mut map = self.errors.lock().expect("diagnostics lock");
        let queue = map.entry(id.to_owned()).or_default();
        if queue.len() >= MAX_RECORDS_PER_NODE {
            queue.pop_front();
        }
        queue.push_back(error);
    }

    pub fn record_snapshot(&self, id: &str, snapshot: TabSnapshot) {
        self.snapshots
            .lock()
            .expect("diagnostics lock")
            .insert(id.to_owned(), snapshot);
    }

    pub fn get(&self, id: &str) -> NodeDiagnostics {
        let errors = self
            .errors
            .lock()
            .expect("diagnostics lock")
            .get(id)
            .map(|queue| queue.iter().cloned().collect())
            .unwrap_or_default();
        let snapshot = self
            .snapshots
            .lock()
            .expect("diagnostics lock")
            .get(id)
            .cloned();
        NodeDiagnostics { errors, snapshot }
    }

    pub fn forget(&self, id: &str) {
        self.errors.lock().expect("diagnostics lock").remove(id);
        self.snapshots.lock().expect("diagnostics lock").remove(id);
    }

    pub fn clear_snapshot(&self, id: &str) {
        self.snapshots.lock().expect("diagnostics lock").remove(id);
    }
}

/// Mask token-shaped runs and explicit credential forms so a secret that
/// leaked into an error message is not copied out with the diagnostics.
pub fn mask_message(raw: &str) -> String {
    let bounded: String = raw.chars().take(MAX_MESSAGE_CHARS * 4).collect();
    let mut out = String::with_capacity(bounded.len());
    let mut run = String::new();
    for ch in bounded.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            run.push(ch);
            continue;
        }
        flush_run(&mut out, &mut run);
        out.push(ch);
    }
    flush_run(&mut out, &mut run);
    for prefix in [
        "bearer ",
        "token=",
        "api_key=",
        "api-key=",
        "authorization=",
    ] {
        out = mask_prefixed_secret(&out, prefix);
    }
    out.chars().take(MAX_MESSAGE_CHARS).collect()
}

/// Mask the value after a case-insensitive credential prefix, stopping at the
/// usual message or query delimiters. The prefix itself remains readable.
fn mask_prefixed_secret(input: &str, prefix: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(found) = lower[cursor..].find(prefix) {
        let value_start = cursor + found + prefix.len();
        out.push_str(&input[cursor..value_start]);
        let remainder = &input[value_start..];
        let value_len = remainder
            .find(|ch: char| {
                ch.is_whitespace() || matches!(ch, '&' | ';' | ',' | '\'' | '"' | ')' | ']')
            })
            .unwrap_or(remainder.len());
        if value_len > 0 {
            out.push_str("<masked>");
        }
        cursor = value_start + value_len;
    }
    out.push_str(&input[cursor..]);
    out
}

fn flush_run(out: &mut String, run: &mut String) {
    if run.is_empty() {
        return;
    }
    let mixed =
        run.chars().any(|c| c.is_ascii_digit()) && run.chars().any(|c| c.is_ascii_alphabetic());
    if run.len() >= 24 && mixed {
        out.push_str("<masked>");
    } else {
        out.push_str(run);
    }
    run.clear();
}

/// Keep only the file name of a script URL; a full URL may carry a query.
pub fn script_basename(source: &str) -> Option<String> {
    let path = source.split(['?', '#']).next()?;
    let name = path.rsplit('/').next()?;
    if name.is_empty() {
        None
    } else {
        Some(name.chars().take(120).collect())
    }
}

/// Bound and sort the snapshot's lists so a hostile page cannot inflate it.
pub fn normalize_snapshot(mut snapshot: TabSnapshot) -> TabSnapshot {
    snapshot.tab_kinds.sort();
    snapshot.tab_kinds.dedup();
    snapshot.tab_kinds.truncate(MAX_TAB_TYPES);
    snapshot.boot_entries.sort();
    snapshot.boot_entries.dedup();
    snapshot.boot_entries.truncate(MAX_BOOT_ENTRIES);
    snapshot.preview_state = snapshot.preview_state.chars().take(80).collect();
    snapshot.preview_revision = snapshot.preview_revision.chars().take(80).collect();
    snapshot.preview_boot_revision = snapshot.preview_boot_revision.chars().take(80).collect();
    snapshot
}

fn page_source() -> String {
    include_str!("../../src/page-diagnostics.ts")
        .replace(
            "export function installPageDiagnostics",
            "function installPageDiagnostics",
        )
        .replace(
            "export const pageSnapshotScript",
            "const pageSnapshotScript",
        )
}

/// Initialization script run at document start, before any module executes.
pub fn initialization_script() -> String {
    let source = page_source();
    format!("(() => {{\n{source}\ninstallPageDiagnostics(window);\n}})();")
}

/// Evaluate once after page load: the module registry and boot graph now exist.
pub fn page_snapshot_eval_script() -> String {
    let source = page_source();
    format!(
        "(() => {{\n{source}\ninstallPageDiagnostics(window);\neval(pageSnapshotScript);\n}})();"
    )
}

fn diagnostic_message(stage: &'static str) -> String {
    format!("[dsh-download] {stage}")
}

pub(crate) fn diagnostic(stage: &'static str) {
    eprintln!("{}", diagnostic_message(stage));
}

fn diagnostic_title_stage(title: &str) -> Option<&'static str> {
    const STAGES: &[&str] = &[
        "bridge-existing",
        "bridge-ipc-unavailable",
        "bridge-install",
        "save-request",
        "save-request-rejected",
        "save-url-rejected",
        "save-mode-rejected",
        "save-field-rejected",
        "save-ipc-start",
        "save-ipc-saved",
        "save-ipc-cancelled",
        "save-ipc-invalid",
        "save-ipc-acl-rejected",
        "save-ipc-error",
        "bridge-installed",
        "bridge-missing",
        "ipc-unavailable",
        "snapshot-eval-start",
        "snapshot-ipc-start",
        "snapshot-ipc-sent",
        "snapshot-ipc-error",
    ];
    let stage = title.strip_prefix("[dsh-download] ")?;
    STAGES.iter().copied().find(|candidate| *candidate == stage)
}

pub fn diagnose_title(title: &str) {
    if let Some(stage) = diagnostic_title_stage(title) {
        diagnostic(stage);
    }
}

/// The save bridge is macOS-only: `save_download` is registered only there,
/// so on Windows the generated call passes `false` and the bridge keeps just
/// the diagnostics hooks (loader timing, sidebar, preview, session) while
/// the official page save stays official.
pub fn file_actions_initialization_script() -> String {
    let source = include_str!("../../src/file-actions.ts").replace(
        "export function installFileActionsBridge",
        "function installFileActionsBridge",
    );
    format!(
        "(() => {{\n{source}\ninstallFileActionsBridge(window, {});\n}})();",
        cfg!(target_os = "macos")
    )
}

pub fn file_actions_probe_script() -> &'static str {
    r#"(() => {
  const report = () => {
    const title = document.title
    const installed = typeof window.dshDesktop?.fileActions?.save === 'function'
    const ipc = typeof window.__TAURI_INTERNALS__?.invoke === 'function'
    const stage = installed ? 'bridge-installed' : ipc ? 'bridge-missing' : 'ipc-unavailable'
    const diagnostic = `[dsh-download] ${stage}`
    document.title = diagnostic
    setTimeout(() => {
      if (document.title === diagnostic) document.title = title
    }, 50)
  }
  report()
  setTimeout(report, 100)
})();"#
}

pub fn authorize_diagnostics(authority: &mut tauri::ipc::RuntimeAuthority) {
    for command in [
        "report_page_error",
        "report_page_snapshot",
        "notify_session_event",
    ] {
        authority.__allow_command(
            command.into(),
            tauri::utils::acl::ExecutionContext::Remote {
                url: "http{s}?://*:*/*"
                    .parse()
                    .expect("HTTP(S) remote URL pattern"),
            },
        );
    }
}

fn node_id_of(webview: &Webview) -> Result<String, String> {
    let id = webview
        .label()
        .strip_prefix("dsh-")
        .ok_or("仅已登记节点可上报诊断")?;
    connection_id(id)?;
    Ok(id.to_owned())
}

#[tauri::command]
pub fn report_page_error(
    webview: Webview,
    app: AppHandle,
    kind: String,
    message: String,
    source: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
) -> Result<(), String> {
    let id = node_id_of(&webview)?;
    if kind != "error" && kind != "rejection" {
        return Err("诊断类型无效".into());
    }
    app.state::<Diagnostics>().record_error(
        &id,
        PageError {
            kind,
            message: mask_message(&message),
            source: source.as_deref().and_then(script_basename),
            line,
            column,
        },
    );
    eprintln!("[dsh-diagnostics] page-error-recorded id={id}");
    Ok(())
}

#[tauri::command]
pub fn report_page_snapshot(
    webview: Webview,
    app: AppHandle,
    tab_kinds: Vec<String>,
    boot_entries: Vec<String>,
    loader_seen: bool,
    preview_state: String,
    preview_revision: String,
    preview_boot_revision: String,
) -> Result<(), String> {
    let id = node_id_of(&webview)?;
    app.state::<Diagnostics>().record_snapshot(
        &id,
        normalize_snapshot(TabSnapshot {
            tab_kinds,
            boot_entries,
            loader_seen,
            preview_state,
            preview_revision,
            preview_boot_revision,
        }),
    );
    eprintln!("[dsh-diagnostics] snapshot-recorded id={id}");
    Ok(())
}

/// Shell-only: refresh and read a node's diagnostics by id.
///
/// Child WebViews (`get_webview`) are an unstable Tauri API that this app
/// only enables on macOS, where node tabs exist; the command stays
/// registered everywhere so the shell gets a clear answer elsewhere.
#[tauri::command]
pub async fn node_diagnostics(
    window: Webview,
    app: AppHandle,
    id: String,
) -> Result<NodeDiagnostics, String> {
    crate::require_shell(&window)?;
    connection_id(&id)?;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, id);
        return Err("页面诊断仅 macOS 支持".into());
    }
    #[cfg(target_os = "macos")]
    {
        refresh_diagnostics(app, id).await
    }
}

/// Re-run the page snapshot in the node's child WebView and wait for it.
#[cfg(target_os = "macos")]
async fn refresh_diagnostics(app: AppHandle, id: String) -> Result<NodeDiagnostics, String> {
    let label = format!("dsh-{id}");
    let view = app.get_webview(&label).ok_or("节点页面尚未打开")?;
    app.state::<Diagnostics>().clear_snapshot(&id);
    view.eval(page_snapshot_eval_script())
        .map_err(|_| "无法读取节点页面诊断")?;
    tauri::async_runtime::spawn_blocking(move || {
        for _ in 0..40 {
            let diagnostics = app.state::<Diagnostics>().get(&id);
            if diagnostics.snapshot.is_some() {
                return diagnostics;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        app.state::<Diagnostics>().get(&id)
    })
    .await
    .map_err(|_| "无法读取节点页面诊断".to_owned())
}

pub fn forget_node(app: &AppHandle, id: &str) {
    app.state::<Diagnostics>().forget(id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_scripts_have_no_module_exports_and_call_the_expected_commands() {
        let init = initialization_script();
        assert!(init.contains("installPageDiagnostics(window)"));
        assert!(!init.contains("export "));
        let snapshot = page_snapshot_eval_script();
        assert!(snapshot.contains("installPageDiagnostics(window)"));
        assert!(snapshot.contains("eval(pageSnapshotScript)"));
        assert!(snapshot.contains("report_page_snapshot"));
        assert!(!snapshot.contains("export "));
        // The save override is macOS-only (save_download exists only there):
        // the generated call must pass the platform flag explicitly.
        let file_actions = file_actions_initialization_script();
        assert!(file_actions.contains(&format!(
            "installFileActionsBridge(window, {})",
            cfg!(target_os = "macos")
        )));
        assert!(!file_actions.contains("installFileActionsBridge(window)\n"));
        assert!(!file_actions.contains("export "));
    }

    #[test]
    fn ring_keeps_last_records_only() {
        let diag = Diagnostics::new();
        for i in 0..(MAX_RECORDS_PER_NODE + 5) {
            diag.record_error(
                "node",
                PageError {
                    kind: "error".into(),
                    message: i.to_string(),
                    source: None,
                    line: None,
                    column: None,
                },
            );
        }
        let kept = diag.get("node").errors;
        assert_eq!(kept.len(), MAX_RECORDS_PER_NODE);
        assert_eq!(
            kept.last().unwrap().message,
            (MAX_RECORDS_PER_NODE + 4).to_string()
        );
        assert_eq!(kept.first().unwrap().message, "5");
    }

    #[test]
    fn nodes_are_isolated_and_forgotten() {
        let diag = Diagnostics::new();
        diag.record_error(
            "a",
            PageError {
                kind: "error".into(),
                message: "x".into(),
                source: None,
                line: None,
                column: None,
            },
        );
        assert!(diag.get("b").errors.is_empty());
        diag.forget("a");
        assert!(diag.get("a").errors.is_empty());
    }

    #[test]
    fn token_shaped_runs_are_masked_but_plain_words_survive() {
        assert_eq!(
            mask_message("Unexpected token in JSON"),
            "Unexpected token in JSON"
        );
        assert_eq!(
            mask_message("fetch failed for abcDEF1234567890xyz987654 failed"),
            "fetch failed for <masked> failed"
        );
        // Pure hex hashes and pure digits are identifiers, not secrets.
        assert_eq!(
            mask_message("012345678901234567890123 ok"),
            "012345678901234567890123 ok"
        );
    }

    #[test]
    fn explicit_credential_forms_are_masked_regardless_of_length() {
        assert_eq!(
            mask_message("request failed: Bearer short-secret"),
            "request failed: Bearer <masked>"
        );
        assert_eq!(
            mask_message("token=abc123&next=ok"),
            "token=<masked>&next=ok"
        );
        assert_eq!(mask_message("api_key=xy, done"), "api_key=<masked>, done");
    }

    #[test]
    fn long_messages_are_truncated() {
        let long = "x".repeat(MAX_MESSAGE_CHARS + 50);
        assert_eq!(mask_message(&long).chars().count(), MAX_MESSAGE_CHARS);
    }

    #[test]
    fn script_source_keeps_only_the_basename() {
        assert_eq!(
            script_basename("http://127.0.0.1:3080/plugins/a/b.js?rev=abc").as_deref(),
            Some("b.js")
        );
        assert_eq!(
            script_basename("eval at foo").as_deref(),
            Some("eval at foo")
        );
        assert_eq!(script_basename(""), None);
    }

    #[test]
    fn snapshot_lists_are_sorted_deduped_and_bounded() {
        let snapshot = normalize_snapshot(TabSnapshot {
            tab_kinds: vec!["text".into(), "files".into(), "text".into()],
            boot_entries: (0..100).map(|i| i.to_string()).collect(),
            loader_seen: true,
            preview_state: "apply-started".into(),
            preview_revision: "loaded-rev".into(),
            preview_boot_revision: "boot-rev".into(),
        });
        assert_eq!(snapshot.tab_kinds, vec!["files", "text"]);
        assert_eq!(snapshot.boot_entries.len(), 100);
        assert!(snapshot.boot_entries.len() <= MAX_BOOT_ENTRIES);
        assert!(snapshot.loader_seen);
        assert_eq!(snapshot.preview_state, "apply-started");
    }

    #[test]
    fn diagnostics_are_fixed_bounded_stage_messages() {
        let message = diagnostic_message("command-start");
        assert_eq!(message, "[dsh-download] command-start");
        assert!(message.len() < 64);
    }

    #[test]
    fn javascript_title_diagnostics_accept_only_recognized_fixed_stages() {
        for stage in [
            "bridge-existing",
            "bridge-ipc-unavailable",
            "bridge-install",
            "save-request",
            "save-request-rejected",
            "save-url-rejected",
            "save-mode-rejected",
            "save-field-rejected",
            "save-ipc-start",
            "save-ipc-saved",
            "save-ipc-cancelled",
            "save-ipc-invalid",
            "save-ipc-acl-rejected",
            "save-ipc-error",
            "bridge-installed",
            "bridge-missing",
            "ipc-unavailable",
            "snapshot-eval-start",
            "snapshot-ipc-start",
            "snapshot-ipc-sent",
            "snapshot-ipc-error",
        ] {
            let title = format!("[dsh-download] {stage}");
            assert_eq!(diagnostic_title_stage(&title), Some(stage));
            assert!(title.len() < 64);
        }
        for title in [
            "ORIGINAL_TITLE_SENTINEL",
            "[dsh-download] URL_SENTINEL",
            "[dsh-download] bridge-install COOKIE_SENTINEL",
            "[dsh-download] bridge-install\nPATH_SENTINEL",
            "prefix [dsh-download] bridge-install",
        ] {
            assert_eq!(diagnostic_title_stage(title), None);
        }
    }

    #[test]
    fn generated_page_load_probe_checks_only_booleans_and_restores_title() {
        let script = file_actions_probe_script();
        for required in [
            "typeof window.dshDesktop?.fileActions?.save === 'function'",
            "typeof window.__TAURI_INTERNALS__?.invoke === 'function'",
            "'bridge-installed'",
            "'bridge-missing'",
            "'ipc-unavailable'",
            "document.title = diagnostic",
            "if (document.title === diagnostic) document.title = title",
            "}, 50)",
            "setTimeout(report, 100)",
        ] {
            assert!(script.contains(required), "probe missing {required}");
        }
        for forbidden in [
            "location", "cookie", "token", "secret", "password", "console", "JSON", "invoke(",
            "save(",
        ] {
            assert!(!script.contains(forbidden), "probe contains {forbidden}");
        }
    }
}
