#[cfg(target_os = "android")]
mod android;
mod config_io;
#[allow(dead_code)]
mod diagnostics;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
mod downloads;
mod endpoints;
mod notify;
mod policy;
#[cfg(not(target_os = "android"))]
mod recovery;
mod tray;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod tabs;
use policy::*;
use serde::Deserialize;
#[cfg(not(target_os = "android"))]
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::Webview;
#[cfg(not(target_os = "android"))]
use tauri::WebviewUrl;
#[cfg(target_os = "linux")]
use tauri::WebviewWindowBuilder;
#[cfg(not(target_os = "android"))]
use tauri::{Emitter, Manager};
#[cfg(not(target_os = "android"))]
use tauri_plugin_opener::OpenerExt;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    id: String,
    name: String,
    mode: String,
    endpoints: Option<Vec<endpoints::Endpoint>>,
    url: Option<String>,
    #[cfg(not(target_os = "android"))]
    ssh_profile: Option<String>,
    #[cfg(not(target_os = "android"))]
    ssh_user: Option<String>,
    #[cfg(not(target_os = "android"))]
    remote_port: u16,
    #[cfg(not(target_os = "android"))]
    ssh_config: Option<String>,
}
#[cfg(not(target_os = "android"))]
struct Tunnel {
    generation: u64,
    process: Child,
    command: Command,
    stopped: bool,
    activated: bool,
    exhausted: bool,
    callback: Option<Arc<dyn Fn(&str, u8) + Send + Sync>>,
}
#[cfg(not(target_os = "android"))]
impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
#[cfg(not(target_os = "android"))]
type WindowTunnel = Arc<Mutex<WindowBinding>>;
#[cfg(not(target_os = "android"))]
#[derive(Default)]
struct WindowBinding {
    closed: bool,
    child: Option<Weak<Mutex<Tunnel>>>,
    generation: u64,
}
#[cfg(not(target_os = "android"))]
fn bind_pending_slot(slot: &WindowTunnel, child: &Arc<Mutex<Tunnel>>) -> Result<(), String> {
    let generation = child.lock().map_err(|_| "SSH 状态不可用")?.generation;
    let mut binding = slot.lock().map_err(|_| "窗口状态不可用")?;
    if binding.closed {
        return Err("连接窗口已关闭".into());
    }
    binding.child = Some(Arc::downgrade(child));
    binding.generation = generation;
    Ok(())
}
#[cfg(not(target_os = "android"))]
fn close_binding(slot: &WindowTunnel) -> (Option<Arc<Mutex<Tunnel>>>, u64) {
    slot.lock()
        .map(|mut binding| {
            binding.closed = true;
            (
                binding.child.as_ref().and_then(Weak::upgrade),
                binding.generation,
            )
        })
        .unwrap_or((None, 0))
}
#[cfg(not(target_os = "android"))]
struct TunnelAttempt {
    rollback: Option<Box<dyn FnOnce() + Send>>,
}
#[cfg(not(target_os = "android"))]
impl Drop for TunnelAttempt {
    fn drop(&mut self) {
        if let Some(rollback) = self.rollback.take() {
            rollback()
        }
    }
}
#[cfg(not(target_os = "android"))]
impl TunnelAttempt {
    fn commit(&mut self) {
        self.rollback = None;
    }
}
#[cfg(not(target_os = "android"))]
#[derive(Default)]
struct Connections {
    window_tunnels: Mutex<HashMap<String, WindowTunnel>>,
    tunnels: Mutex<HashMap<String, Arc<Mutex<Tunnel>>>>,
    exiting: AtomicBool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    window_hidden: AtomicBool,
    urls: Mutex<HashMap<String, tauri::Url>>,
    selected_entries: Mutex<HashMap<String, usize>>,
    opening_nodes: Mutex<std::collections::HashSet<String>>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    tabs: Mutex<tabs::TabRegistry>,
    #[cfg(target_os = "macos")]
    ssh: Mutex<HashMap<String, downloads::SshTarget>>,
}

fn require_shell(window: &Webview) -> Result<(), String> {
    let url = window.url().map_err(|_| "无法验证客户端来源")?;
    if !local_shell_identity(window.label(), window.window().label(), &url) {
        return Err("仅本地客户端壳可调用此操作".into());
    }
    Ok(())
}
fn local_shell_identity(webview_label: &str, window_label: &str, url: &tauri::Url) -> bool {
    let local = (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
        || (["http", "https"].contains(&url.scheme()) && url.host_str() == Some("tauri.localhost"))
        || (cfg!(debug_assertions)
            && url.scheme() == "http"
            && url.host_str() == Some("localhost")
            && url.port() == Some(1420));
    webview_label == "main" && window_label == "main" && local
}
#[cfg(not(target_os = "android"))]
fn emit_shell_event(app: &tauri::AppHandle, event: &str, payload: serde_json::Value) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(shell) = app.get_webview("main") {
        let _ = shell.emit(event, payload);
    }
    #[cfg(target_os = "linux")]
    if let Some(shell) = app.get_webview_window("main") {
        let _ = shell.emit(event, payload);
    }
}

#[cfg(not(target_os = "android"))]
fn kill_tunnel(child: &Arc<Mutex<Tunnel>>) {
    if let Ok(mut tunnel) = child.lock() {
        tunnel.stopped = true;
        let _ = tunnel.process.kill();
        let _ = tunnel.process.wait();
    }
}
#[cfg(not(target_os = "android"))]
fn stop_tunnel(app: &tauri::AppHandle, id: &str) {
    stop_tunnel_state(&app.state::<Connections>(), id, None);
}
#[cfg(not(target_os = "android"))]
fn stop_tunnel_state(state: &Connections, id: &str, expected: Option<&Arc<Mutex<Tunnel>>>) {
    if let Ok(mut tunnels) = state.tunnels.lock() {
        if expected.is_some_and(|expected| {
            !tunnels
                .get(id)
                .is_some_and(|current| Arc::ptr_eq(current, expected))
        }) {
            return;
        }
        if let Some(child) = tunnels.remove(id) {
            kill_tunnel(&child);
        }
    }
}

#[cfg(not(target_os = "android"))]
fn stop_all(state: &Connections) {
    state.exiting.store(true, Ordering::SeqCst);
    if let Ok(mut tunnels) = state.tunnels.lock() {
        for (_, child) in tunnels.drain() {
            kill_tunnel(&child);
        }
    }
}
#[cfg(not(target_os = "android"))]
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
/// `CREATE_NO_WINDOW` (WinBase.h): the ssh forwarder is a console program,
/// and without this every node the user opens pops a black terminal window
/// that stays until the tunnel ends. Other platforms have no console to hide.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Spawn `command` without a visible console window on Windows.
#[cfg(windows)]
pub(crate) fn quiet_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// No-op twin for the other desktop platforms; `Command` itself is only
/// imported off Android, so the stub must stay off Android too.
#[cfg(not(any(windows, target_os = "android")))]
pub(crate) fn quiet_console(_command: &mut Command) {}

#[cfg(not(target_os = "android"))]
fn register_tunnel(
    state: &Connections,
    id: &str,
    mut command: Command,
    port: u16,
) -> Result<Arc<Mutex<Tunnel>>, String> {
    let mut tunnels = state.tunnels.lock().map_err(|_| "SSH 状态不可用")?;
    if state.exiting.load(Ordering::SeqCst) {
        return Err("客户端正在退出".into());
    }
    if tunnels.contains_key(id) {
        return Err("该连接已有转发任务，请等待或关闭旧窗口".into());
    }
    let child = Arc::new(Mutex::new(Tunnel {
        generation: NEXT_GENERATION.fetch_add(1, Ordering::SeqCst),
        // The flag stays on `command`, so a later reconnect through
        // recovery.rs respawns just as quietly.
        process: {
            quiet_console(&mut command);
            command.spawn()
        }
        .map_err(|_| "无法启动系统 OpenSSH")?,
        command,
        stopped: false,
        activated: false,
        exhausted: false,
        callback: None,
    }));
    tunnels.insert(id.to_owned(), child.clone());
    drop(tunnels);
    let monitored = child.clone();
    std::thread::spawn(move || recovery::supervise(monitored, port));
    Ok(child)
}
#[cfg(not(target_os = "android"))]
fn ssh_ready(child: Arc<Mutex<Tunnel>>, port: u16) -> Result<(), String> {
    ssh_ready_with_timeout(child, port, Duration::from_secs(12))
}
#[cfg(not(target_os = "android"))]
fn ssh_ready_with_timeout(
    child: Arc<Mutex<Tunnel>>,
    port: u16,
    timeout: Duration,
) -> Result<(), String> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if child.lock().map(|t| t.stopped).unwrap_or(true) {
            return Err("连接已关闭".into());
        }
        if child
            .lock()
            .map_err(|_| "SSH 状态不可用")?
            .process
            .try_wait()
            .map_err(|_| "无法检查 SSH 状态")?
            .is_some()
        {
            return Err("SSH 已退出：请在终端验证密钥、Host 别名、known_hosts 和转发权限".into());
        }
        if let Ok(mut stream) =
            TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(150))
        {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
            let _ = stream.write_all(
                format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            );
            let mut response = [0_u8; 12];
            if stream.read_exact(&mut response).is_ok() && transport_response(&response) {
                // Reachability only: 401 is expected before login, never reported as authenticated.
                let mut tunnel = child.lock().map_err(|_| "SSH 状态不可用")?;
                if tunnel.stopped {
                    return Err("连接已关闭".into());
                }
                tunnel.activated = true;
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err("SSH 转发未就绪：远端 DSH 端口没有响应；请检查端口或重试".into())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenNodeResult {
    generation: u64,
    endpoint_index: usize,
}

#[cfg(not(target_os = "android"))]
struct OpeningNode {
    app: tauri::AppHandle,
    id: String,
}
#[cfg(not(target_os = "android"))]
impl Drop for OpeningNode {
    fn drop(&mut self) {
        if let Ok(mut ids) = self.app.state::<Connections>().opening_nodes.lock() {
            ids.remove(&self.id);
        }
    }
}
#[tauri::command]
async fn open_node(
    window: Webview,
    app: tauri::AppHandle,
    record: Connection,
    token: Option<String>,
    request_id: String,
) -> Result<OpenNodeResult, String> {
    require_shell(&window)?;
    connection_id(&request_id)?;
    #[cfg(target_os = "android")]
    {
        // Select from the ORIGINAL ordered endpoint list: skip SSH, require
        // HTTPS, and let the native side probe in order for real availability.
        let candidates = endpoints::android_https_entries(&record, token.as_deref())?;
        let index = android::open_ordered(&app, &record, candidates).await?;
        return Ok(OpenNodeResult {
            generation: 0,
            endpoint_index: index,
        });
    }
    #[cfg(not(target_os = "android"))]
    {
        let entries = endpoints::validate_entries(&record)?;
        // Validate before any transport side effects; never send the token during discovery.
        login_url(
            tauri::Url::parse("http://127.0.0.1/").unwrap(),
            token.as_deref(),
        )?;
        {
            let state = app.state::<Connections>();
            let mut ids = state.opening_nodes.lock().map_err(|_| "节点状态不可用")?;
            if !ids.insert(record.id.clone()) {
                return Err("节点正在连接，请等待".into());
            }
        }
        let _opening = OpeningNode {
            app: app.clone(),
            id: record.id.clone(),
        };
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let session = tabs::begin(&app, &record.id, &record.name)?;
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let mut attempt = tabs::OpenAttempt::new(&app, session.clone());
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let has_existing = app.get_webview(&format!("dsh-{}", record.id)).is_some();
        #[cfg(target_os = "linux")]
        let has_existing = app
            .get_webview_window(&format!("dsh-{}", record.id))
            .is_some();
        if has_existing {
            let index = app
                .state::<Connections>()
                .selected_entries
                .lock()
                .map_err(|_| "入口状态不可用")?
                .get(&record.id)
                .copied()
                .ok_or("请关闭旧连接窗口后重试")?;
            let entry = entries.get(index).ok_or("请保存修改并关闭旧窗口后重试")?;
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let generation = tabs::open_connection(
                &app,
                entry.connection(&record.id, &record.name),
                token,
                session.clone(),
            )
            .await?;
            #[cfg(target_os = "linux")]
            let generation = open_connection(
                window,
                app.clone(),
                entry.connection(&record.id, &record.name),
                token,
            )
            .await?;
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                attempt.success()?;
            }
            return Ok(OpenNodeResult {
                generation,
                endpoint_index: index,
            });
        }
        let (index, generation) = endpoints::try_in_order(entries.len(), |index| {
            let entry = entries[index].clone();
            #[cfg(target_os = "linux")]
            let window = window.clone();
            let app = app.clone();
            let token = token.clone();
            let id = record.id.clone();
            let name = record.name.clone();
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let session = session.clone();
            let request_id = request_id.clone();
            async move {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                if session.cancelled.load(Ordering::SeqCst) {
                    return Err("标签已关闭".into());
                }
                if app.state::<Connections>().exiting.load(Ordering::SeqCst) {
                    return Err("客户端正在退出".into());
                }
                emit_shell_event(
                    &app,
                    "node-attempt",
                    serde_json::json!({"id":id,"requestId":request_id,"index":index}),
                );
                let probe = entry.clone();
                tauri::async_runtime::spawn_blocking(move || probe.probe())
                    .await
                    .map_err(|_| "连接探测未完成")??;
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                if session.cancelled.load(Ordering::SeqCst) {
                    return Err("标签已关闭".into());
                }
                if app.state::<Connections>().exiting.load(Ordering::SeqCst) {
                    return Err("客户端正在退出".into());
                }
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                {
                    tabs::open_connection(&app, entry.connection(&id, &name), token, session).await
                }
                #[cfg(target_os = "linux")]
                {
                    open_connection(window, app, entry.connection(&id, &name), token).await
                }
            }
        })
        .await?;
        app.state::<Connections>()
            .selected_entries
            .lock()
            .map_err(|_| "入口状态不可用")?
            .insert(record.id.clone(), index);
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            attempt.success()?;
        }
        Ok(OpenNodeResult {
            generation,
            endpoint_index: index,
        })
    }
}

#[tauri::command]
async fn open_connection(
    window: Webview,
    app: tauri::AppHandle,
    record: Connection,
    token: Option<String>,
) -> Result<u64, String> {
    require_shell(&window)?;
    connection_id(&record.id)?;
    if record.name.trim().is_empty() || record.name.len() > 160 {
        return Err("连接名称无效".into());
    }
    #[cfg(target_os = "android")]
    {
        return android::open(&app, record, token).await.map(|_| 0);
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let _ = (app, record, token);
        return Err("macOS 标签连接必须从本地节点管理器打开".into());
    }
    #[cfg(target_os = "linux")]
    {
        let label = format!("dsh-{}", record.id);
        let existing = app.get_webview_window(&label);
        let existing_slot = if existing.is_some() {
            Some(
                app.state::<Connections>()
                    .window_tunnels
                    .lock()
                    .map_err(|_| "窗口状态不可用")?
                    .get(&record.id)
                    .cloned()
                    .ok_or("请关闭旧窗口后重试")?,
            )
        } else {
            None
        };
        let needs_retry = record.mode == "ssh-forward" && {
            let state = app.state::<Connections>();
            let tunnels = state.tunnels.lock().map_err(|_| "SSH 状态不可用")?;
            tunnels
                .get(&record.id)
                .map(|t| t.lock().map(|t| t.exhausted || t.stopped).unwrap_or(true))
                .unwrap_or(true)
        };
        if needs_retry {
            stop_tunnel(&app, &record.id);
        }
        if let Some(existing) = existing.as_ref().filter(|_| !needs_retry) {
            if record.mode == "direct" || token.as_ref().is_some_and(|t| !t.is_empty()) {
                let state = app.state::<Connections>();
                let base = state
                    .urls
                    .lock()
                    .map_err(|_| "连接状态不可用")?
                    .get(&record.id)
                    .cloned()
                    .ok_or("请关闭连接窗口后重新打开")?;
                existing
                    .navigate(login_url(base, token.as_deref())?)
                    .map_err(|_| "重新认证失败")?;
            }
            existing.set_focus().map_err(|_| "无法聚焦连接窗口")?;
            return Ok(tunnel_generation(&app, &record.id));
        }
        let mut pending: Option<TunnelAttempt> = None;
        let base = match record.mode.as_str() {
            "direct" => direct_url(record.url.as_deref().ok_or("缺少 DSH 地址")?)?,
            "ssh-forward" => {
                #[cfg(mobile)]
                {
                    return Err("Android 暂不支持 SSH 转发；请使用已有 HTTPS 入口".into());
                }
                #[cfg(desktop)]
                {
                    let port = local_port(&record.id);
                    let reservation = TcpListener::bind(("127.0.0.1", port))
                        .map_err(|_| "本地转发端口被占用；请关闭旧连接或新建连接记录")?;
                    let config = match record.ssh_config.as_deref() {
                        None | Some("default") => None,
                        Some("none") => Some(std::path::PathBuf::from(if cfg!(windows) {
                            "NUL"
                        } else {
                            "/dev/null"
                        })),
                        Some("fleet") => Some(
                            app.path()
                                .home_dir()
                                .map_err(|_| "无法定位 SSH 配置")?
                                .join(".ssh/dsh-fleet-config"),
                        ),
                        _ => return Err("SSH 配置选项无效".into()),
                    };
                    let args = ssh_args(
                        record.ssh_profile.as_deref().ok_or("缺少 SSH Host")?,
                        record.ssh_user.as_deref().filter(|u| !u.is_empty()),
                        record.remote_port,
                        port,
                        config.as_ref().and_then(|p| p.to_str()),
                    )?;
                    // Validate transient login before starting anything.
                    let base = tauri::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
                    login_url(base.clone(), token.as_deref())?;
                    drop(reservation);
                    let mut command = Command::new("ssh");
                    command
                        .args(args)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    let child =
                        register_tunnel(&app.state::<Connections>(), &record.id, command, port)?;
                    let rollback_app = app.clone();
                    let rollback_id = record.id.clone();
                    let rollback_child = child.clone();
                    pending = Some(TunnelAttempt {
                        rollback: Some(Box::new(move || {
                            stop_tunnel_state(
                                &rollback_app.state::<Connections>(),
                                &rollback_id,
                                Some(&rollback_child),
                            )
                        })),
                    });
                    if let Some(slot) = existing_slot.as_ref() {
                        bind_pending_slot(slot, &child)?;
                    }
                    let result = tauri::async_runtime::spawn_blocking(move || {
                        ssh_ready_with_timeout(child, port, Duration::from_secs(5))
                    })
                    .await;
                    match result {
                        Ok(Ok(())) => (),
                        _ => {
                            stop_tunnel(&app, &record.id);
                            return Err(
                                "SSH 转发未就绪；请检查 Host、密钥、转发权限和远端端口".into()
                            );
                        }
                    }
                    base
                }
            }
            _ => return Err("连接模式无效".into()),
        };
        let target = login_url(base.clone(), token.as_deref())?;
        if let Some(existing) = existing {
            install_recovery_events(&app, &record.id, &base);
            let binding = existing_slot
                .as_ref()
                .ok_or("窗口状态不可用")?
                .lock()
                .map_err(|_| "窗口状态不可用")?;
            if binding.closed {
                return Err("连接窗口已关闭".into());
            }
            existing
                .navigate(target)
                .map_err(|_| "无法重新加载连接窗口")?;
            existing.set_focus().map_err(|_| "无法聚焦连接窗口")?;
            if let Some(guard) = pending.as_mut() {
                guard.commit();
            }
            return Ok(tunnel_generation(&app, &record.id));
        }
        let nav_base = base.clone();
        let nav_app = app.clone();
        let popup_base = base.clone();
        let popup_app = app.clone();
        let mut builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(target))
            .title(format!("DSH · {}", record.name))
            .inner_size(1440.0, 920.0)
            .disable_drag_drop_handler()
            .on_page_load(|view, payload| {
                if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished)
                    && payload.url().query_pairs().any(|(key, _)| key == "token")
                {
                    let _ = view
                        .eval("history.replaceState(null, '', location.pathname + location.hash)");
                }
            })
            .on_navigation(move |url| {
                if same_origin(&nav_base, url) {
                    true
                } else {
                    open_external(&nav_app, url);
                    false
                }
            })
            .on_new_window(move |url, _| {
                if same_origin(&popup_base, &url) {
                    // Keep same-origin actions in the owned view, never create an unguarded WebView.
                    if let Some(view) = popup_app.get_webview_window(&label) {
                        let _ = view.navigate(url);
                    }
                } else {
                    open_external(&popup_app, &url);
                }
                tauri::webview::NewWindowResponse::Deny
            });
        #[cfg(target_os = "macos")]
        {
            builder = builder.data_store_identifier(partition_id(&record.id));
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            builder = builder.data_directory(
                app.path()
                    .app_data_dir()
                    .map_err(|_| "无法定位分区目录")?
                    .join("partitions")
                    .join(&record.id),
            );
        }
        let view = match builder.build() {
            Ok(view) => view,
            Err(_) => {
                stop_tunnel(&app, &record.id);
                return Err("无法创建 DSH 窗口".into());
            }
        };
        app.state::<Connections>()
            .urls
            .lock()
            .map_err(|_| "连接状态不可用")?
            .insert(record.id.clone(), base.clone());
        let initial_generation = if record.mode == "direct" {
            NEXT_GENERATION.fetch_add(1, Ordering::SeqCst)
        } else {
            tunnel_generation(&app, &record.id)
        };
        let slot = Arc::new(Mutex::new(WindowBinding {
            closed: false,
            child: None,
            generation: if initial_generation == 0 {
                NEXT_GENERATION.fetch_add(1, Ordering::SeqCst)
            } else {
                initial_generation
            },
        }));
        app.state::<Connections>()
            .window_tunnels
            .lock()
            .map_err(|_| "窗口状态不可用")?
            .insert(record.id.clone(), slot.clone());
        install_recovery_events(&app, &record.id, &base);
        let generation = tunnel_generation(&app, &record.id);
        let close_app = app.clone();
        let close_id = record.id;
        view.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let (expected, generation) = close_binding(&slot);
                if let Some(expected) = expected {
                    stop_tunnel_state(&close_app.state::<Connections>(), &close_id, Some(&expected));
                }
                emit_shell_event(&close_app,"connection-status",serde_json::json!({"id":close_id,"state":"disconnected","attempt":0,"generation":generation}));
            }
        });
        if let Some(guard) = pending.as_mut() {
            guard.commit();
        }
        Ok(generation)
    }
}
#[cfg(not(target_os = "android"))]
fn install_recovery_events(app: &tauri::AppHandle, id: &str, base: &tauri::Url) {
    let state = app.state::<Connections>();
    let Ok(tunnels) = state.tunnels.lock() else {
        return;
    };
    let Some(child) = tunnels.get(id) else { return };
    let expected = Arc::downgrade(child);
    if let Ok(slots) = state.window_tunnels.lock() {
        if let Some(slot) = slots.get(id) {
            if let Ok(mut bound) = slot.lock() {
                bound.child = Some(expected.clone());
                bound.generation = child
                    .lock()
                    .map(|t| t.generation)
                    .unwrap_or(bound.generation);
            }
        }
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let Some(view) = app.get_webview(&format!("dsh-{id}")) else {
        return;
    };
    #[cfg(target_os = "linux")]
    let Some(view) = app.get_webview_window(&format!("dsh-{id}")) else {
        return;
    };
    let app = app.clone();
    let id = id.to_owned();
    let base = base.clone();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let tab_session = app
        .state::<Connections>()
        .tabs
        .lock()
        .ok()
        .and_then(|tabs| tabs.get(&id));
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let tab_generation = tab_session
        .as_ref()
        .map(|session| session.generation.load(Ordering::SeqCst))
        .unwrap_or(0);
    if let Ok(mut tunnel) = child.lock() {
        let generation = tunnel.generation;
        tunnel.callback = Some(Arc::new(move |status, attempt| {
            let Some(expected) = expected.upgrade() else {
                return;
            };
            let active = app
                .state::<Connections>()
                .tunnels
                .lock()
                .map(|tasks| {
                    tasks
                        .get(&id)
                        .is_some_and(|current| Arc::ptr_eq(current, &expected))
                })
                .unwrap_or(false);
            if !active {
                return;
            }
            if status == "failed" {
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                if let Some(session) = tab_session.as_ref() {
                    tabs::mark_transport_failed(&app, session, tab_generation);
                }
            }
            emit_shell_event(
                &app,
                "connection-status",
                serde_json::json!({"id":id,"state":status,"attempt":attempt,"generation":generation}),
            );
            if status == "ready" {
                // Capture the exact old window handle: never look up a replacement window by label.
                let _ = view.navigate(base.clone());
            }
        }));
    }
}
#[cfg(not(target_os = "android"))]
fn tunnel_generation(app: &tauri::AppHandle, id: &str) -> u64 {
    app.state::<Connections>()
        .tunnels
        .lock()
        .ok()
        .and_then(|tasks| {
            tasks
                .get(id)
                .and_then(|t| t.lock().ok().map(|t| t.generation))
        })
        .unwrap_or_else(|| {
            app.state::<Connections>()
                .window_tunnels
                .lock()
                .ok()
                .and_then(|slots| {
                    slots
                        .get(id)
                        .and_then(|slot| slot.lock().ok().map(|slot| slot.generation))
                })
                .unwrap_or(0)
        })
}
#[cfg(not(target_os = "android"))]
fn open_external(app: &tauri::AppHandle, url: &tauri::Url) {
    if ["https", "http"].contains(&url.scheme())
        && url.username().is_empty()
        && url.password().is_none()
        && !url.query_pairs().any(|(k, _)| {
            ["token", "password", "secret", "authorization"].contains(&k.to_lowercase().as_str())
        })
    {
        let _ = app.opener().open_url(url.as_str(), None::<&str>);
    }
}
#[tauri::command]
async fn close_connection(
    window: Webview,
    app: tauri::AppHandle,
    id: String,
) -> Result<(), String> {
    require_shell(&window)?;
    connection_id(&id)?;
    #[cfg(target_os = "android")]
    {
        return android::call(&app, "close", serde_json::json!({ "id": id })).await;
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        return tabs::close(&app, &id);
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(view) = app.get_webview_window(&format!("dsh-{id}")) {
            view.close().map_err(|_| "无法关闭旧连接窗口")?;
        }
        stop_tunnel(&app, &id);
        app.state::<Connections>()
            .urls
            .lock()
            .map_err(|_| "连接状态不可用")?
            .remove(&id);
        Ok(())
    }
}
#[tauri::command]
async fn delete_connection(
    window: Webview,
    app: tauri::AppHandle,
    id: String,
) -> Result<(), String> {
    require_shell(&window)?;
    connection_id(&id)?;
    #[cfg(target_os = "android")]
    {
        return android::call(&app, "delete", serde_json::json!({ "id": id })).await;
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        return tabs::delete(&app, &id);
    }
    #[cfg(target_os = "linux")]
    {
        let label = format!("dsh-{id}");
        let view = if let Some(view) = app.get_webview_window(&label) {
            view
        } else {
            let mut builder = WebviewWindowBuilder::new(
                &app,
                &label,
                WebviewUrl::External("about:blank".parse().unwrap()),
            )
            .visible(false);
            #[cfg(target_os = "macos")]
            {
                builder = builder.data_store_identifier(partition_id(&id));
            }
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            {
                builder = builder.data_directory(
                    app.path()
                        .app_data_dir()
                        .map_err(|_| "无法定位分区")?
                        .join("partitions")
                        .join(&id),
                );
            }
            builder.build().map_err(|_| "无法打开待清理分区")?
        };
        let cleared = view
            .clear_all_browsing_data()
            .map_err(|_| "无法清理连接分区");
        let closed = view.close().map_err(|_| "无法关闭连接窗口");
        stop_tunnel(&app, &id);
        cleared?;
        closed?;
        app.state::<Connections>()
            .urls
            .lock()
            .map_err(|_| "连接状态不可用")?
            .remove(&id);
        Ok(())
    }
}
#[tauri::command]
fn list_tabs(window: Webview, app: tauri::AppHandle) -> Result<tabs_api::Snapshot, String> {
    require_shell(&window)?;
    tabs_api::snapshot(&app)
}
#[tauri::command]
fn switch_tab(
    window: Webview,
    app: tauri::AppHandle,
    id: Option<String>,
) -> Result<tabs_api::Snapshot, String> {
    require_shell(&window)?;
    tabs_api::switch(&app, id)
}
#[tauri::command]
async fn close_tab(
    window: Webview,
    app: tauri::AppHandle,
    id: String,
) -> Result<tabs_api::Snapshot, String> {
    require_shell(&window)?;
    connection_id(&id)?;
    tabs_api::close(&app, &id)
}
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod tabs_api {
    use super::*;
    pub type Snapshot = tabs::TabSnapshot;
    pub fn snapshot(app: &tauri::AppHandle) -> Result<Snapshot, String> {
        tabs::snapshot(app)
    }
    pub fn switch(app: &tauri::AppHandle, id: Option<String>) -> Result<Snapshot, String> {
        app.state::<Connections>()
            .tabs
            .lock()
            .map_err(|_| "标签状态不可用")?
            .activate(id.as_deref())?;
        tabs::apply_visibility(app)?;
        snapshot(app)
    }
    pub fn close(app: &tauri::AppHandle, id: &str) -> Result<Snapshot, String> {
        tabs::close(app, id)?;
        snapshot(app)
    }
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod tabs_api {
    pub type Snapshot = serde_json::Value;
    pub fn snapshot(_app: &tauri::AppHandle) -> Result<Snapshot, String> {
        Err("当前平台尚未提供标签预览".into())
    }
    pub fn switch(app: &tauri::AppHandle, _id: Option<String>) -> Result<Snapshot, String> {
        snapshot(app)
    }
    pub fn close(app: &tauri::AppHandle, _id: &str) -> Result<Snapshot, String> {
        snapshot(app)
    }
}
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .manage(diagnostics::Diagnostics::new())
        .manage(notify::NotifyState::default());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(android::init());
    #[cfg(not(target_os = "android"))]
    let builder = builder.manage(Connections::default());
    #[cfg(not(target_os = "android"))]
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init());
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let context = {
        let mut context = tauri::generate_context!();
        // The tab module injects the diagnostics scripts on Windows as well,
        // so page→native reports need the remote ACL there too.
        #[cfg(target_os = "macos")]
        downloads::authorize_save_download(context.runtime_authority_mut());
        diagnostics::authorize_diagnostics(context.runtime_authority_mut());
        context
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let context = tauri::generate_context!();
    builder
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            list_tabs,
            switch_tab,
            close_tab,
            open_node,
            open_connection,
            delete_connection,
            close_connection,
            #[cfg(target_os = "macos")]
            downloads::save_download,
            diagnostics::report_page_error,
            diagnostics::report_page_snapshot,
            notify::notify_session_event,
            diagnostics::node_diagnostics,
            config_io::save_config_file,
            config_io::copy_config_text,
            config_io::open_config_source
        ])
        .setup(|app| {
            // Windows: a forced kill leaves ssh.exe -L orphans holding the
            // per-node forward ports; sweep them before any connection tries
            // to bind. Other platforms get the no-op stub.
            let _ = tray::cleanup_orphan_forwarders();
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            tabs::install(app)?;
            #[cfg(windows)]
            tray::install(app)?;

            Ok(())
        })
        .build(context)
        .expect("无法启动 DSH Client")
        .run(|_app, _event| {
            // On Windows the single manager window hosts every connection as a
            // tab; the 1180x780 default leaves it small on desktop screens, so
            // start maximized. Maximizing in `setup` is undone by the first
            // show; Ready is after that.
            #[cfg(windows)]
            if let tauri::RunEvent::Ready = _event {
                if let Some(window) = _app.get_webview_window("main") {
                    let _ = window.maximize();
                }
            }
            // RunEvent::Reopen is a macOS-only variant; Windows never compiles it.
            #[cfg(target_os = "macos")]
            if matches!(_event, tauri::RunEvent::Reopen { .. }) {
                tabs::reveal(_app);
            }
            #[cfg(not(target_os = "android"))]
            if matches!(_event, tauri::RunEvent::Exit) {
                stop_all(&_app.state::<Connections>());
            }
        });
}

#[cfg(all(test, windows))]
mod console_tests {
    use super::*;

    #[test]
    fn no_window_flag_is_the_documented_create_no_window_value() {
        // WinBase.h: #define CREATE_NO_WINDOW 0x08000000. A wrong constant
        // silently brings the console back, and only a real GUI session can
        // see that, so the value itself is pinned here.
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
    }

    #[test]
    fn quiet_console_does_not_break_spawning() {
        let mut command = Command::new("cmd");
        command.args(["/C", "exit", "0"]);
        quiet_console(&mut command);
        let status = command.spawn().and_then(|mut child| child.wait()).unwrap();
        assert!(status.success());
    }
}

#[cfg(test)]
mod shell_identity_tests {
    use super::*;
    #[test]
    fn only_the_local_main_webview_has_shell_authority() {
        let local = tauri::Url::parse("tauri://localhost/").unwrap();
        let remote = tauri::Url::parse("https://dsh.example/").unwrap();
        assert!(local_shell_identity("main", "main", &local));
        assert!(!local_shell_identity("dsh-node", "main", &local));
        assert!(!local_shell_identity("main", "main", &remote));
        assert!(!local_shell_identity("main", "other", &local));
    }
}

#[cfg(all(test, unix))]
mod lifecycle_tests {
    use super::*;

    #[test]
    fn stale_window_cleanup_cannot_kill_a_replacement_forward() {
        let state = Connections::default();
        let mut first = Command::new("sleep");
        first.arg("30");
        let old = register_tunnel(&state, "same-id", first, 0).unwrap();
        stop_tunnel_state(&state, "same-id", None);
        let mut second = Command::new("sleep");
        second.arg("30");
        let replacement = register_tunnel(&state, "same-id", second, 0).unwrap();
        stop_tunnel_state(&state, "same-id", Some(&old));
        let alive = replacement
            .lock()
            .unwrap()
            .process
            .try_wait()
            .unwrap()
            .is_none();
        stop_all(&state);
        assert!(alive, "old window teardown must not kill replacement task");
    }
    #[test]
    fn lost_forward_recovers_in_place_without_changing_its_origin() {
        struct Cleanup(Connections);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                stop_all(&self.0);
            }
        }
        let cleanup = Cleanup(Connections::default());
        let reservation = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = reservation.local_addr().unwrap().port();
        drop(reservation);
        let command = fixture_command(port);
        let child = register_tunnel(&cleanup.0, "test-recovery", command, port).unwrap();
        ssh_ready(child.clone(), port).unwrap();
        let first_pid = {
            let mut tunnel = child.lock().unwrap();
            let pid = tunnel.process.id();
            tunnel.process.kill().unwrap();
            pid
        };
        let until = Instant::now() + Duration::from_secs(6);
        let mut recovered = false;
        while Instant::now() < until {
            if child.lock().unwrap().process.id() != first_pid
                && ssh_ready(child.clone(), port).is_ok()
            {
                recovered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            recovered,
            "a dropped forward must be recreated on the same origin"
        );
        stop_all(&cleanup.0);
        assert!(child.lock().unwrap().process.try_wait().unwrap().is_some());
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
    #[test]
    #[ignore = "Subprocess HTTP fixture invoked by lifecycle tests only"]
    fn http_fixture_child() {
        let port: u16 = std::env::var("DSH_CLIENT_HTTP_FIXTURE_PORT")
            .expect("fixture port required")
            .parse()
            .unwrap();
        if let Ok(delay) = std::env::var("DSH_CLIENT_HTTP_FIXTURE_DELAY_MS") {
            std::thread::sleep(Duration::from_millis(delay.parse().unwrap()));
        }
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        for incoming in listener.incoming() {
            let mut stream = incoming.unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK");
        }
    }
    fn fixture_command(port: u16) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "lifecycle_tests::http_fixture_child",
            ])
            .env("DSH_CLIENT_HTTP_FIXTURE_PORT", port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }
    struct Fixture(Connections);
    impl Drop for Fixture {
        fn drop(&mut self) {
            stop_all(&self.0);
        }
    }
    fn forward_fixture() -> (Fixture, Arc<Mutex<Tunnel>>, u16) {
        let fixture = Fixture(Connections::default());
        let reserved = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = reserved.local_addr().unwrap().port();
        drop(reserved);
        let command = fixture_command(port);
        let child = register_tunnel(&fixture.0, "test", command, port).unwrap();
        ssh_ready(child.clone(), port).unwrap();
        (fixture, child, port)
    }
    fn recovery_events(child: &Arc<Mutex<Tunnel>>) -> std::sync::mpsc::Receiver<(String, u8)> {
        let (send, receive) = std::sync::mpsc::channel();
        child.lock().unwrap().callback = Some(Arc::new(move |status, attempt| {
            let _ = send.send((status.to_owned(), attempt));
        }));
        receive
    }
    #[test]
    fn closing_manual_retry_window_cancels_new_pending_before_readiness() {
        let fixture = Fixture(Connections::default());
        let slot: WindowTunnel = Arc::new(Mutex::new(WindowBinding::default()));
        fixture
            .0
            .window_tunnels
            .lock()
            .unwrap()
            .insert("retry".into(), slot.clone());
        let mut command = Command::new("sleep");
        command.arg("30");
        let pending = register_tunnel(&fixture.0, "retry", command, 45999).unwrap();
        bind_pending_slot(&slot, &pending).unwrap();
        assert_eq!(
            slot.lock().unwrap().generation,
            pending.lock().unwrap().generation
        );
        // This is the exact per-window Destroyed callback's lookup/cleanup path.
        let bound = close_binding(&slot).0.unwrap();
        stop_tunnel_state(&fixture.0, "retry", Some(&bound));
        assert!(
            pending
                .lock()
                .unwrap()
                .process
                .try_wait()
                .unwrap()
                .is_some()
        );
        assert!(!fixture.0.tunnels.lock().unwrap().contains_key("retry"));
    }
    #[test]
    fn window_closed_before_pending_bind_cancels_the_exact_new_child() {
        let fixture = Arc::new(Fixture(Connections::default()));
        let slot = Arc::new(Mutex::new(WindowBinding::default()));
        assert!(close_binding(&slot).0.is_none());
        let mut command = Command::new("sleep");
        command.arg("30");
        let pending = register_tunnel(&fixture.0, "race", command, 45996).unwrap();
        let state = fixture.clone();
        let child = pending.clone();
        let guard = TunnelAttempt {
            rollback: Some(Box::new(move || {
                stop_tunnel_state(&state.0, "race", Some(&child))
            })),
        };
        assert!(bind_pending_slot(&slot, &pending).is_err());
        drop(guard);
        assert!(
            pending
                .lock()
                .unwrap()
                .process
                .try_wait()
                .unwrap()
                .is_some()
        );
        assert!(!fixture.0.tunnels.lock().unwrap().contains_key("race"));
    }
    #[test]
    fn failed_open_attempt_rolls_back_pending_and_success_disarms_cleanup() {
        let fixture = Arc::new(Fixture(Connections::default()));
        let mut command = Command::new("sleep");
        command.arg("30");
        let pending = register_tunnel(&fixture.0, "attempt", command, 45998).unwrap();
        let state = fixture.clone();
        let child = pending.clone();
        let guard = TunnelAttempt {
            rollback: Some(Box::new(move || {
                stop_tunnel_state(&state.0, "attempt", Some(&child))
            })),
        };
        drop(guard);
        assert!(
            pending
                .lock()
                .unwrap()
                .process
                .try_wait()
                .unwrap()
                .is_some()
        );
        assert!(!fixture.0.tunnels.lock().unwrap().contains_key("attempt"));
        let mut command = Command::new("sleep");
        command.arg("30");
        let alive = register_tunnel(&fixture.0, "success", command, 45997).unwrap();
        let state = fixture.clone();
        let child = alive.clone();
        let mut guard = TunnelAttempt {
            rollback: Some(Box::new(move || {
                stop_tunnel_state(&state.0, "success", Some(&child))
            })),
        };
        guard.commit();
        drop(guard);
        assert!(alive.lock().unwrap().process.try_wait().unwrap().is_none());
        stop_tunnel_state(&fixture.0, "success", Some(&alive));
    }
    #[test]
    fn initial_five_second_budget_does_not_shorten_running_recovery_budget() {
        let fixture = Fixture(Connections::default());
        let reserved = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = reserved.local_addr().unwrap().port();
        drop(reserved);
        let mut command = fixture_command(port);
        command.env("DSH_CLIENT_HTTP_FIXTURE_DELAY_MS", "6000");
        let child = register_tunnel(&fixture.0, "slow", command, port).unwrap();
        assert!(ssh_ready_with_timeout(child.clone(), port, Duration::from_secs(5)).is_err());
        stop_tunnel_state(&fixture.0, "slow", Some(&child));
        let mut command = fixture_command(port);
        command.env("DSH_CLIENT_HTTP_FIXTURE_DELAY_MS", "6000");
        let child = register_tunnel(&fixture.0, "slow", command, port).unwrap();
        // Independent delayed child needs over five seconds from this recovery call.
        assert!(ssh_ready(child.clone(), port).is_ok());
        stop_tunnel_state(&fixture.0, "slow", Some(&child));
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
    #[test]
    fn failed_recovery_has_a_finite_budget_and_leaves_no_child() {
        let (_fixture, child, _) = forward_fixture();
        let events = recovery_events(&child);
        {
            let mut tunnel = child.lock().unwrap();
            tunnel.command = Command::new("false");
            tunnel.process.kill().unwrap();
        }
        let mut observed = vec![];
        loop {
            let event = events.recv_timeout(Duration::from_secs(6)).unwrap();
            observed.push(event.clone());
            if event.0 == "failed" {
                break;
            }
        }
        assert_eq!(
            observed,
            [
                ("reconnecting".into(), 1),
                ("reconnecting".into(), 2),
                ("reconnecting".into(), 3),
                ("failed".into(), 3)
            ]
        );
        let last_pid = child.lock().unwrap().process.id();
        std::thread::sleep(Duration::from_millis(200));
        let mut tunnel = child.lock().unwrap();
        assert!(tunnel.exhausted);
        assert_eq!(tunnel.process.id(), last_pid);
        assert!(tunnel.process.try_wait().unwrap().is_some());
    }
    #[test]
    fn closing_during_backoff_cancels_all_future_spawns() {
        let (fixture, child, port) = forward_fixture();
        let events = recovery_events(&child);
        let first_pid = {
            let mut tunnel = child.lock().unwrap();
            let pid = tunnel.process.id();
            tunnel.process.kill().unwrap();
            pid
        };
        assert_eq!(
            events.recv_timeout(Duration::from_secs(6)).unwrap(),
            ("reconnecting".into(), 1)
        );
        stop_all(&fixture.0);
        std::thread::sleep(Duration::from_millis(250));
        let mut tunnel = child.lock().unwrap();
        assert!(tunnel.stopped);
        assert_eq!(tunnel.process.id(), first_pid);
        assert!(tunnel.process.try_wait().unwrap().is_some());
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
    #[test]
    fn recovery_refuses_a_port_taken_by_another_service() {
        let (_fixture, child, port) = forward_fixture();
        let events = recovery_events(&child);
        let (reservation, first_pid) = {
            let mut tunnel = child.lock().unwrap();
            let pid = tunnel.process.id();
            tunnel.process.kill().unwrap();
            tunnel.process.wait().unwrap();
            (TcpListener::bind(("127.0.0.1", port)).unwrap(), pid)
        };
        loop {
            let event = events.recv_timeout(Duration::from_secs(6)).unwrap();
            assert_ne!(event.0, "ready");
            if event.0 == "failed" {
                break;
            }
        }
        assert_eq!(child.lock().unwrap().process.id(), first_pid);
        assert_eq!(reservation.local_addr().unwrap().port(), port);
    }
    #[test]
    #[ignore = "Opt-in test against the user-authorized .13 SSH route"]
    fn live_air_forward_ready_and_cleanup() {
        assert_eq!(std::env::var("DSH_CLIENT_LIVE_SSH").as_deref(), Ok("1"));
        let state = Connections::default();
        let reservation = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = reservation.local_addr().unwrap().port();
        let args = ssh_args(
            "10.250.0.13",
            Some("zcj123v"),
            3080,
            port,
            Some("/dev/null"),
        )
        .unwrap();
        drop(reservation);
        let mut command = Command::new("ssh");
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let pending = register_tunnel(&state, "live-air", command, port).unwrap();
        let ready = ssh_ready(pending.clone(), port);
        assert!(ready.is_ok(), "authorized initial forward failed");
        let events = recovery_events(&pending);
        let first_pid = {
            let mut tunnel = pending.lock().unwrap();
            let pid = tunnel.process.id();
            tunnel.process.kill().unwrap();
            pid
        };
        loop {
            let event = events.recv_timeout(Duration::from_secs(25)).unwrap();
            assert_ne!(event.0, "failed", "authorized SSH route did not recover");
            if event.0 == "ready" {
                break;
            }
        }
        assert_ne!(pending.lock().unwrap().process.id(), first_pid);
        assert!(ssh_ready(pending.clone(), port).is_ok());
        stop_all(&state);
        assert!(
            ready.is_ok(),
            "authorized SSH route did not reach remote HTTP"
        );
        assert!(
            pending
                .lock()
                .unwrap()
                .process
                .try_wait()
                .unwrap()
                .is_some()
        );
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
    #[test]
    fn exiting_kills_a_tunnel_even_while_readiness_holds_an_arc() {
        let state = Connections::default();
        let mut command = Command::new("sleep");
        command.arg("30");
        let pending = register_tunnel(&state, "test", command, 0).unwrap();
        stop_all(&state);
        assert!(
            pending
                .lock()
                .unwrap()
                .process
                .try_wait()
                .unwrap()
                .is_some()
        );
        assert!(state.tunnels.lock().unwrap().is_empty());
        assert!(register_tunnel(&state, "late", Command::new("sleep"), 0).is_err());
    }
}
