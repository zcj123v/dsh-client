//! macOS session notifications: turn a node page's "a session finished /
//! needs you / failed" report into a system notification, deduplicated per
//! node, session and kind so a flapping status never spams the user.
//!
//! Clicking a notification is routed back to its node tab through the
//! notification id, which is a small stable integer per node.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager, Webview};

use crate::policy::connection_id;

/// Same node + session + kind within this window is one notification.
const DEDUPE_WINDOW: Duration = Duration::from_secs(5);
/// Shortest gap between any two notifications, so a burst reads as one.
const BURST_GAP: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionEventKind {
    Completed,
    ActionRequired,
    Failed,
}

impl SessionEventKind {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "completed" => Some(Self::Completed),
            "action-required" => Some(Self::ActionRequired),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    /// The user-facing line for this event, without the node name.
    fn body(self) -> &'static str {
        match self {
            Self::Completed => "一个会话已完成",
            Self::ActionRequired => "一个会话需要你确认",
            Self::Failed => "一个会话出错了",
        }
    }
}

/// Human-readable copy for one notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationCopy {
    pub title: String,
    pub body: String,
}

/// Build the copy from a bounded node name and the event kind.
pub fn notification_copy(node_name: &str, kind: SessionEventKind) -> NotificationCopy {
    let name: String = node_name.chars().take(40).collect();
    NotificationCopy {
        title: format!("DSH · {name}"),
        body: kind.body().to_owned(),
    }
}

/// Per-(node, session, kind) and global burst gating.
#[derive(Default)]
pub struct NotifyGate {
    last: Mutex<HashMap<(String, String, SessionEventKind), Instant>>,
    last_any: Mutex<Option<Instant>>,
}

impl NotifyGate {
    /// Whether this event should produce a notification now.
    pub fn admit(&self, now: Instant, node: &str, session: &str, kind: SessionEventKind) -> bool {
        let mut last = self.last.lock().expect("notify gate lock");
        let key = (node.to_owned(), session.to_owned(), kind);
        if last
            .get(&key)
            .is_some_and(|at| now.duration_since(*at) < DEDUPE_WINDOW)
        {
            return false;
        }
        let mut last_any = self.last_any.lock().expect("notify gate lock");
        if last_any.is_some_and(|at| now.duration_since(at) < BURST_GAP) {
            return false;
        }
        last.insert(key, now);
        *last_any = Some(now);
        true
    }
}

/// Stable small integers for notification ids, so a click can be mapped back.
#[derive(Default)]
pub struct NotificationIds {
    next: Mutex<i32>,
    by_node: Mutex<HashMap<String, i32>>,
}

impl NotificationIds {
    /// The id for `node`, assigned on first use and stable afterwards.
    pub fn id_for(&self, node: &str) -> i32 {
        let mut by_node = self.by_node.lock().expect("notification id lock");
        if let Some(id) = by_node.get(node) {
            return *id;
        }
        let mut next = self.next.lock().expect("notification id lock");
        *next += 1;
        let id = *next;
        by_node.insert(node.to_owned(), id);
        id
    }

    /// The node a delivered notification id belongs to, if it is ours.
    #[allow(dead_code)] // used once notification clicks are routed to tabs
    pub fn node_for(&self, id: i32) -> Option<String> {
        self.by_node
            .lock()
            .expect("notification id lock")
            .iter()
            .find(|(_, value)| **value == id)
            .map(|(node, _)| node.clone())
    }
}

/// Everything the notification path needs at runtime.
pub struct NotifyState {
    pub gate: NotifyGate,
    pub ids: NotificationIds,
}

impl Default for NotifyState {
    fn default() -> Self {
        Self {
            gate: NotifyGate::default(),
            ids: NotificationIds::default(),
        }
    }
}

/// Validate the incoming report and decide whether to notify.
pub fn admit_event(
    state: &NotifyState,
    now: Instant,
    node: &str,
    session: &str,
    kind: &str,
) -> Option<SessionEventKind> {
    if !connection_id(session).is_ok() && !is_session_id(session) {
        return None;
    }
    let kind = SessionEventKind::parse(kind)?;
    state.gate.admit(now, node, session, kind).then_some(kind)
}

/// Session ids look like `session-<uuid>` or a bare uuid; anything longer
/// than 128 printable characters is not one of ours.
fn is_session_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.chars().all(|c| c.is_ascii_graphic())
}

#[tauri::command]
pub fn notify_session_event(
    webview: Webview,
    app: AppHandle,
    session_id: String,
    kind: String,
) -> Result<(), String> {
    let node = webview
        .label()
        .strip_prefix("dsh-")
        .ok_or("仅已登记节点可上报会话事件")?
        .to_owned();
    connection_id(&node)?;
    let event = admit_event(
        &app.state::<NotifyState>(),
        Instant::now(),
        &node,
        &session_id,
        &kind,
    )
    .ok_or("会话事件无效或重复")?;
    show(&app, &node, event);
    Ok(())
}

/// One line per attempt so the real-device run shows exactly where the
/// system said no. `granted` is the authorization decision, `error` the
/// system's own failure description when it refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Authorization was granted and the request was accepted.
    Delivered,
    /// The user (or the system) has not allowed notifications for this app.
    Denied,
    /// The system returned an error; the text is bounded before logging.
    Failed(String),
}

/// Classify an authorization completion into a loggable outcome.
pub fn authorization_outcome(granted: bool, error: Option<&str>) -> Result<(), Delivery> {
    match error {
        Some(text) => Err(Delivery::Failed(text.chars().take(200).collect())),
        None if granted => Ok(()),
        None => Err(Delivery::Denied),
    }
}

/// Classify the add-request completion.
pub fn delivery_outcome(error: Option<&str>) -> Delivery {
    match error {
        None => Delivery::Delivered,
        Some(text) => Delivery::Failed(text.chars().take(200).collect()),
    }
}

/// One AppleScript string literal. JSON escaping (`\"`, `\\`, `\n`) is a
/// subset of what AppleScript accepts inside double quotes, so the copy can
/// never terminate the literal and continue the script.
fn applescript_literal(text: &str) -> String {
    serde_json::to_string(text).expect("a Rust string always serializes as JSON")
}

/// The `osascript` argument vector that shows `copy` as a notification.
pub fn osascript_args(copy: &NotificationCopy) -> Vec<String> {
    vec![
        "-e".to_owned(),
        format!(
            "display notification {} with title {}",
            applescript_literal(&copy.body),
            applescript_literal(&copy.title)
        ),
    ]
}

/// Fall back to the system scripting bridge, the route that works without a
/// developer identity. `osascript` posts as the scripting host, not as this
/// app, so the user sees "Script Editor" and a click does not return here.
#[cfg(target_os = "macos")]
fn show_via_osascript(copy: &NotificationCopy, node: &str) {
    match std::process::Command::new("osascript")
        .args(osascript_args(copy))
        .status()
    {
        Ok(status) if status.success() => {
            eprintln!("[dsh-notify] node={node} Delivered(osascript)")
        }
        Ok(status) => eprintln!(
            "[dsh-notify] node={node} Failed(osascript exit {})",
            status.code().unwrap_or(-1)
        ),
        Err(error) => eprintln!("[dsh-notify] node={node} Failed(osascript spawn: {error})"),
    }
}

/// Show one notification for `node` through UNUserNotificationCenter, the
/// supported macOS path. Every outcome is logged: the plugin route used by
/// the first attempt dispatched on a background task and discarded the
/// error, which is how a denied app looked identical to a delivered one.
#[cfg(target_os = "macos")]
fn show(app: &AppHandle, node: &str, kind: SessionEventKind) {
    use block2::RcBlock;
    use objc2_foundation::NSString;
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
        UNUserNotificationCenter,
    };

    let name = app
        .state::<crate::Connections>()
        .tabs
        .lock()
        .ok()
        .and_then(|tabs| tabs.get(node).map(|session| session.name.clone()))
        .unwrap_or_else(|| node.chars().take(8).collect());
    let copy = notification_copy(&name, kind);
    let identifier = format!(
        "dsh-session-{}",
        app.state::<NotifyState>().ids.id_for(node)
    );
    let node = node.to_owned();
    let node_inner = node.clone();
    let dispatched = app.run_on_main_thread(move || {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let options = UNAuthorizationOptions::Alert
            | UNAuthorizationOptions::Sound
            | UNAuthorizationOptions::Badge;
        let title = NSString::from_str(&copy.title);
        let body = NSString::from_str(&copy.body);
        let identifier = NSString::from_str(&identifier);
        let node_auth = node_inner.clone();
        let copy_auth = copy.clone();
        let copy_add = copy.clone();
        let center_auth = center.clone();
        center.requestAuthorizationWithOptions_completionHandler(
            options,
            &RcBlock::new(
                move |granted: objc2::runtime::Bool, error: *mut objc2_foundation::NSError| {
                    let error_text =
                        unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
                    if let Err(delivery) =
                        authorization_outcome(granted.as_bool(), error_text.as_deref())
                    {
                        eprintln!(
                            "[dsh-notify] node={node_auth} {delivery:?}; falling back to osascript"
                        );
                        show_via_osascript(&copy_auth, &node_auth);
                        return;
                    }
                    let content = UNMutableNotificationContent::new();
                    content.setTitle(&title);
                    content.setBody(&body);
                    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                        &identifier,
                        &content,
                        None,
                    );
                    let node_add = node_auth.clone();
                    let copy_add = copy_add.clone();
                    center_auth.addNotificationRequest_withCompletionHandler(
                        &request,
                        Some(&RcBlock::new(
                            move |error: *mut objc2_foundation::NSError| {
                                let error_text = unsafe { error.as_ref() }
                                    .map(|e| e.localizedDescription().to_string());
                                let delivery = delivery_outcome(error_text.as_deref());
                                eprintln!("[dsh-notify] node={node_add} {delivery:?}");
                                if matches!(delivery, Delivery::Failed(_)) {
                                    show_via_osascript(&copy_add, &node_add);
                                }
                            },
                        )),
                    );
                },
            ),
        );
    });
    if let Err(error) = dispatched {
        eprintln!("[dsh-notify] node={node} main-thread-dispatch-failed error={error}");
    }
}

#[cfg(not(target_os = "macos"))]
fn show(_app: &AppHandle, _node: &str, _kind: SessionEventKind) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> NotifyState {
        NotifyState::default()
    }

    #[test]
    fn copy_names_the_node_and_describes_the_event() {
        let copy = notification_copy("Mac Mini", SessionEventKind::Completed);
        assert_eq!(copy.title, "DSH · Mac Mini");
        assert_eq!(copy.body, "一个会话已完成");
        assert_eq!(
            notification_copy("x", SessionEventKind::Failed).body,
            "一个会话出错了"
        );
    }

    #[test]
    fn long_node_names_are_bounded() {
        let copy = notification_copy(&"n".repeat(200), SessionEventKind::ActionRequired);
        assert_eq!(copy.title.chars().count(), "DSH · ".chars().count() + 40);
    }

    #[test]
    fn kind_is_strict() {
        assert_eq!(
            SessionEventKind::parse("completed"),
            Some(SessionEventKind::Completed)
        );
        assert_eq!(
            SessionEventKind::parse("action-required"),
            Some(SessionEventKind::ActionRequired)
        );
        assert_eq!(SessionEventKind::parse("Completed"), None);
        assert_eq!(SessionEventKind::parse(""), None);
    }

    #[test]
    fn same_event_is_deduplicated_within_the_window() {
        let s = state();
        let t0 = Instant::now();
        assert_eq!(
            admit_event(&s, t0, "n1", "session-a", "completed"),
            Some(SessionEventKind::Completed)
        );
        // Inside the burst gap nothing else is admitted either.
        assert_eq!(
            admit_event(
                &s,
                t0 + Duration::from_millis(100),
                "n1",
                "session-b",
                "failed"
            ),
            None
        );
        let later = t0 + BURST_GAP + Duration::from_millis(10);
        assert_eq!(
            admit_event(&s, later, "n1", "session-a", "completed"),
            None,
            "same key inside window"
        );
        assert_eq!(
            admit_event(&s, later, "n1", "session-a", "failed"),
            Some(SessionEventKind::Failed),
            "other kind is a new event"
        );
        let after = t0 + DEDUPE_WINDOW + Duration::from_secs(1);
        assert_eq!(
            admit_event(&s, after, "n1", "session-a", "completed"),
            Some(SessionEventKind::Completed)
        );
    }

    #[test]
    fn malformed_input_is_rejected() {
        let s = state();
        let t0 = Instant::now();
        assert_eq!(admit_event(&s, t0, "n1", "", "completed"), None);
        assert_eq!(admit_event(&s, t0, "n1", "session-a", "exploded"), None);
    }

    #[test]
    fn authorization_result_distinguishes_granted_denied_and_system_error() {
        assert_eq!(authorization_outcome(true, None), Ok(()));
        assert_eq!(authorization_outcome(false, None), Err(Delivery::Denied));
        assert_eq!(
            authorization_outcome(false, Some("not entitled")),
            Err(Delivery::Failed("not entitled".into()))
        );
        let long = "e".repeat(500);
        assert_eq!(
            authorization_outcome(false, Some(&long)),
            Err(Delivery::Failed("e".repeat(200)))
        );
    }

    #[test]
    fn add_request_result_is_delivered_or_a_bounded_failure() {
        assert_eq!(delivery_outcome(None), Delivery::Delivered);
        let long = "x".repeat(300);
        assert_eq!(
            delivery_outcome(Some(&long)),
            Delivery::Failed("x".repeat(200))
        );
    }

    #[test]
    fn osascript_args_escape_the_copy_into_literal_strings() {
        let copy = NotificationCopy {
            title: "DSH · Mac's Mini".into(),
            body: "a \"quoted\" line\nbreak".into(),
        };
        let args = osascript_args(&copy);
        assert_eq!(args[0], "-e");
        // The copy must be two AppleScript string literals; nothing in the
        // text may terminate the literal and continue the script.
        assert_eq!(
            args[1],
            "display notification \"a \\\"quoted\\\" line\\nbreak\" with title \"DSH · Mac's Mini\""
        );
        assert!(!args[1].contains("\" & "));
    }

    #[test]
    fn osascript_script_rejects_a_copy_that_would_break_out_of_the_literal() {
        // A literal newline inside the body is the only way JSON escaping
        // could differ from AppleScript's; it must arrive escaped, not raw.
        let copy = NotificationCopy {
            title: "t".into(),
            body: "line1\nline2".into(),
        };
        let script = &osascript_args(&copy)[1];
        assert!(
            script.contains("\\n"),
            "newline must be escaped in the AppleScript source"
        );
        assert!(!script.contains('\n'), "no raw newline in the source");
    }

    #[test]
    fn notification_ids_are_stable_per_node_and_reversible() {
        let ids = NotificationIds::default();
        let a = ids.id_for("node-a");
        assert_eq!(ids.id_for("node-a"), a);
        let b = ids.id_for("node-b");
        assert_ne!(a, b);
        assert_eq!(ids.node_for(a).as_deref(), Some("node-a"));
        assert_eq!(ids.node_for(b).as_deref(), Some("node-b"));
        assert_eq!(ids.node_for(9999), None);
    }
}
