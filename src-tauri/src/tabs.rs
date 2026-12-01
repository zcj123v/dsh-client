use super::*;
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TabInfo {
    pub id: String,
    pub name: String,
    pub state: String,
    pub generation: u64,
}
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TabSnapshot {
    pub tabs: Vec<TabInfo>,
    pub active_id: Option<String>,
}
pub struct TabSession {
    pub id: String,
    pub name: String,
    pub generation: AtomicU64,
    pub cancelled: AtomicBool,
    state: Mutex<String>,
}
#[derive(Default)]
pub struct TabRegistry {
    sessions: Vec<Arc<TabSession>>,
    active: Option<String>,
}
impl TabRegistry {
    pub fn begin(&mut self, id: &str, name: &str, generation: u64) -> Arc<TabSession> {
        if let Some(session) = self.get(id) {
            if session.state.lock().is_ok_and(|state| *state == "failed") {
                session.generation.store(generation, Ordering::SeqCst);
                *session.state.lock().unwrap() = "opening".into();
                self.active = Some(id.into());
            }
            return session;
        }
        let session = Arc::new(TabSession {
            id: id.into(),
            name: name.into(),
            generation: AtomicU64::new(generation),
            cancelled: AtomicBool::new(false),
            state: Mutex::new("opening".into()),
        });
        self.sessions.push(session.clone());
        self.active = Some(id.into());
        session
    }
    pub fn get(&self, id: &str) -> Option<Arc<TabSession>> {
        self.sessions.iter().find(|s| s.id == id).cloned()
    }
    pub fn activate(&mut self, id: Option<&str>) -> Result<(), String> {
        if let Some(id) = id {
            if self.get(id).is_none() {
                return Err("标签已关闭".into());
            }
        }
        self.active = id.map(str::to_owned);
        Ok(())
    }
    pub fn close(&mut self, id: &str) -> Option<Arc<TabSession>> {
        let index = self.sessions.iter().position(|s| s.id == id)?;
        let removed = self.sessions.remove(index);
        removed.cancelled.store(true, Ordering::SeqCst);
        if self.active.as_deref() == Some(id) {
            self.active = self
                .sessions
                .get(index.saturating_sub(1))
                .or(self.sessions.first())
                .map(|s| s.id.clone());
        }
        Some(removed)
    }
    pub fn finish(&mut self, session: &Arc<TabSession>, generation: u64, success: bool) -> bool {
        if session.cancelled.load(Ordering::SeqCst)
            || session.generation.load(Ordering::SeqCst) != generation
            || !self
                .get(&session.id)
                .is_some_and(|s| Arc::ptr_eq(&s, session))
        {
            return false;
        }
        *session.state.lock().unwrap() = if success { "ready" } else { "failed" }.into();
        if !success && self.active.as_deref() == Some(&session.id) {
            self.active = None;
        }
        true
    }
    pub fn mark_failed(&mut self, session: &Arc<TabSession>, generation: u64) -> bool {
        if session.cancelled.load(Ordering::SeqCst)
            || session.generation.load(Ordering::SeqCst) != generation
            || !self
                .get(&session.id)
                .is_some_and(|current| Arc::ptr_eq(&current, session))
        {
            return false;
        }
        *session.state.lock().unwrap() = "failed".into();
        if self.active.as_deref() == Some(&session.id) {
            self.active = None;
        }
        true
    }
    pub fn snapshot(&self) -> TabSnapshot {
        TabSnapshot {
            tabs: self
                .sessions
                .iter()
                .map(|s| TabInfo {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    state: s.state.lock().unwrap().clone(),
                    generation: s.generation.load(Ordering::SeqCst),
                })
                .collect(),
            active_id: self.active.clone(),
        }
    }
}
pub fn content_layout(region: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let (x, y, w, h) = region;
    (x, y + 56., w.max(0.), (h - 56.).max(0.))
}
/// Wry's child coordinates cover the full-size NSView, including the titlebar.
/// AppKit's public contentLayoutRect identifies the unobscured HTML viewport.
/// Read it on the main thread and convert it to the parent's top-left coordinates.
#[cfg(target_os = "macos")]
fn content_region(app: &tauri::AppHandle) -> Result<(f64, f64, f64, f64), String> {
    let shell = app.get_webview("main").ok_or("管理页面不可用")?;
    let (tx, rx) = std::sync::mpsc::channel();
    shell
        .with_webview(move |platform| {
            let pointer = platform.ns_window().cast::<objc2_app_kit::NSWindow>();
            let region = unsafe { pointer.as_ref() }
                .ok_or("窗口尺寸不可用")
                .and_then(|window| {
                    let parent = window.contentView().ok_or("窗口内容区域不可用")?;
                    let safe = parent.convertRect_fromView(window.contentLayoutRect(), None);
                    // Match Wry's window_position conversion: native parent frame height,
                    // not the outer NSWindow height or the HTML viewport's CSS origin.
                    let top = if parent.isFlipped() {
                        safe.origin.y
                    } else {
                        parent.frame().size.height - safe.origin.y - safe.size.height
                    };
                    Ok((safe.origin.x, top, safe.size.width, safe.size.height))
                })
                .map_err(str::to_owned);
            let _ = tx.send(region);
        })
        .map_err(|_| "无法读取窗口内容区域")?;
    rx.recv_timeout(Duration::from_secs(2))
        .map_err(|_| "窗口尺寸读取超时")?
}
/// Windows child coordinates start at the client area's top-left, which already
/// excludes the titlebar; report the whole client area in logical pixels.
#[cfg(target_os = "windows")]
fn content_region(app: &tauri::AppHandle) -> Result<(f64, f64, f64, f64), String> {
    let window = app.get_window("main").ok_or("主窗口不可用")?;
    let size = window.inner_size().map_err(|_| "窗口尺寸不可用")?;
    let scale = window.scale_factor().map_err(|_| "缩放系数不可用")?;
    Ok((
        0.,
        0.,
        (size.width as f64 / scale) as f64,
        (size.height as f64 / scale) as f64,
    ))
}
pub fn snapshot(app: &tauri::AppHandle) -> Result<TabSnapshot, String> {
    Ok(app
        .state::<Connections>()
        .tabs
        .lock()
        .map_err(|_| "标签状态不可用")?
        .snapshot())
}
pub fn publish(app: &tauri::AppHandle) {
    if let (Some(shell), Ok(snapshot)) = (app.get_webview("main"), snapshot(app)) {
        let _ = shell.emit("tabs-changed", snapshot);
    }
}
pub fn layout(app: &tauri::AppHandle) {
    if let (Some(window), Ok(region)) = (app.get_window("main"), content_region(app)) {
        let (x, y, w, h) = content_layout(region);
        for view in window
            .webviews()
            .iter()
            .filter(|v| v.label().starts_with("dsh-"))
        {
            let _ = view.set_bounds(tauri::Rect {
                position: tauri::LogicalPosition::new(x, y).into(),
                size: tauri::LogicalSize::new(w, h).into(),
            });
        }
    }
}
pub fn apply_visibility(app: &tauri::AppHandle) -> Result<(), String> {
    let hidden = app
        .state::<Connections>()
        .window_hidden
        .load(Ordering::SeqCst);
    let active = snapshot(app)?.active_id;
    if let Some(window) = app.get_window("main") {
        for view in window.webviews().iter().filter(|v| v.label() != "main") {
            if active
                .as_ref()
                .is_some_and(|id| view.label() == format!("dsh-{id}"))
            {
                view.show().map_err(|_| "无法显示标签")?;
                if !hidden {
                    let _ = view.set_focus();
                }
            } else {
                view.hide().map_err(|_| "无法隐藏标签")?;
            }
        }
        if active.is_none() && !hidden {
            if let Some(shell) = app.get_webview("main") {
                let _ = shell.set_focus();
            }
        }
        if !hidden {
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
    publish(app);
    Ok(())
}
pub fn close(app: &tauri::AppHandle, id: &str) -> Result<(), String> {
    let generation = super::tunnel_generation(app, id);
    app.state::<Connections>()
        .tabs
        .lock()
        .map_err(|_| "标签状态不可用")?
        .close(id);
    // Mark ownership cancelled before closing any native view or pending process.
    if let Some(slot) = app
        .state::<Connections>()
        .window_tunnels
        .lock()
        .map_err(|_| "标签状态不可用")?
        .get(id)
    {
        let _ = close_binding(slot);
    }
    let close_result = if let Some(view) = app.get_webview(&format!("dsh-{id}")) {
        view.close().map_err(|_| "无法关闭标签")
    } else {
        Ok(())
    };
    stop_tunnel(app, id);
    #[cfg(target_os = "macos")]
    {
        let state = app.state::<Connections>();
        let mut targets = state.ssh.lock().map_err(|_| "SSH 状态不可用")?;
        downloads::remove_ssh_target(&mut targets, id);
    }
    app.state::<Connections>()
        .window_tunnels
        .lock()
        .map_err(|_| "标签状态不可用")?
        .remove(id);
    app.state::<Connections>()
        .urls
        .lock()
        .map_err(|_| "标签状态不可用")?
        .remove(id);
    super::emit_shell_event(
        app,
        "connection-status",
        serde_json::json!({"id":id,"state":"disconnected","attempt":0,"generation":generation}),
    );
    let visibility = apply_visibility(app);
    close_result?;
    visibility
}

pub fn begin(app: &tauri::AppHandle, id: &str, name: &str) -> Result<Arc<TabSession>, String> {
    let state = app.state::<Connections>();
    let session = state.tabs.lock().map_err(|_| "标签状态不可用")?.begin(
        id,
        name,
        NEXT_GENERATION.fetch_add(1, Ordering::SeqCst),
    );
    if !state
        .window_tunnels
        .lock()
        .map_err(|_| "标签状态不可用")?
        .contains_key(id)
    {
        state
            .window_tunnels
            .lock()
            .map_err(|_| "标签状态不可用")?
            .insert(
                id.into(),
                Arc::new(Mutex::new(WindowBinding {
                    closed: false,
                    child: None,
                    generation: session.generation.load(Ordering::SeqCst),
                })),
            );
    }
    let _ = apply_visibility(app);
    publish(app);
    Ok(session)
}
pub struct OpenAttempt {
    app: tauri::AppHandle,
    session: Arc<TabSession>,
    generation: u64,
    completed: bool,
}
impl OpenAttempt {
    pub fn new(app: &tauri::AppHandle, session: Arc<TabSession>) -> Self {
        let generation = session.generation.load(Ordering::SeqCst);
        Self {
            app: app.clone(),
            session,
            generation,
            completed: false,
        }
    }
    pub fn success(&mut self) -> Result<(), String> {
        if !self
            .app
            .state::<Connections>()
            .tabs
            .lock()
            .map_err(|_| "标签状态不可用")?
            .finish(&self.session, self.generation, true)
        {
            return Err("标签已关闭".into());
        }
        self.completed = true;
        apply_visibility(&self.app)
    }
}
impl Drop for OpenAttempt {
    fn drop(&mut self) {
        if !self.completed {
            if let Ok(mut registry) = self.app.state::<Connections>().tabs.lock() {
                registry.finish(&self.session, self.generation, false);
            }
            let _ = apply_visibility(&self.app);
            publish(&self.app);
        }
    }
}
fn ensure_active(session: &Arc<TabSession>) -> Result<(), String> {
    if session.cancelled.load(Ordering::SeqCst) {
        Err("标签已关闭".into())
    } else {
        Ok(())
    }
}

pub async fn open_connection(
    app: &tauri::AppHandle,
    record: Connection,
    token: Option<String>,
    session: Arc<TabSession>,
) -> Result<u64, String> {
    ensure_active(&session)?;
    let label = format!("dsh-{}", record.id);
    let existing = app.get_webview(&label);
    let slot = app
        .state::<Connections>()
        .window_tunnels
        .lock()
        .map_err(|_| "标签状态不可用")?
        .get(&record.id)
        .cloned()
        .ok_or("标签已关闭")?;
    #[cfg(target_os = "macos")]
    if record.mode != "ssh-forward" {
        let state = app.state::<Connections>();
        let mut targets = state.ssh.lock().map_err(|_| "SSH 状态不可用")?;
        downloads::remove_ssh_target(&mut targets, &record.id);
    }
    let needs_retry = record.mode == "ssh-forward"
        && app
            .state::<Connections>()
            .tunnels
            .lock()
            .map_err(|_| "SSH 状态不可用")?
            .get(&record.id)
            .map(|t| {
                t.lock()
                    .map(|t| t.stopped || t.exhausted || !t.activated)
                    .unwrap_or(true)
            })
            .unwrap_or(true);
    if let Some(view) = existing.as_ref() {
        if !needs_retry {
            ensure_active(&session)?;
            if token.as_deref().is_some_and(|value| !value.is_empty()) {
                let base = app
                    .state::<Connections>()
                    .urls
                    .lock()
                    .map_err(|_| "连接状态不可用")?
                    .get(&record.id)
                    .cloned()
                    .ok_or("入口状态缺失")?;
                view.navigate(login_url(base, token.as_deref())?)
                    .map_err(|_| "无法重新认证")?;
            }
            app.state::<Connections>()
                .tabs
                .lock()
                .map_err(|_| "标签状态不可用")?
                .activate(Some(&record.id))?;
            apply_visibility(app)?;
            return Ok(tunnel_generation(app, &record.id));
        }
        stop_tunnel(app, &record.id);
    }
    let mut pending: Option<TunnelAttempt> = None;
    #[cfg(target_os = "macos")]
    let mut ssh_target = None;
    let base = match record.mode.as_str() {
        "direct" => direct_url(record.url.as_deref().ok_or("缺少 DSH 地址")?)?,
        "ssh-forward" => {
            #[cfg(target_os = "macos")]
            {
                app.state::<Connections>()
                    .ssh
                    .lock()
                    .map_err(|_| "SSH 状态不可用")?
                    .remove(&record.id);
            }
            let port = local_port(&record.id);
            let reservation =
                TcpListener::bind(("127.0.0.1", port)).map_err(|_| "本地转发端口被占用")?;
            #[cfg(target_os = "macos")]
            let config = downloads::resolve_ssh_config(app, record.ssh_config.as_deref())?;
            // macOS resolves through downloads::resolve_ssh_config; Windows maps the
            // option itself because the download module does not compile there.
            #[cfg(target_os = "windows")]
            let config = match record.ssh_config.as_deref() {
                None | Some("default") => None,
                Some("none") => Some(std::path::PathBuf::from("NUL")),
                Some("fleet") => Some(
                    app.path()
                        .home_dir()
                        .map_err(|_| "无法定位 SSH 配置")?
                        .join(".ssh/dsh-fleet-config"),
                ),
                _ => return Err("SSH 配置选项无效".into()),
            };
            let profile = record.ssh_profile.clone().ok_or("缺少 SSH Host")?;
            let user = record.ssh_user.clone().filter(|u| !u.is_empty());
            let args = ssh_args(
                profile.as_str(),
                user.as_deref(),
                record.remote_port,
                port,
                config.as_ref().and_then(|p| p.to_str()),
            )?;
            #[cfg(target_os = "macos")]
            {
                ssh_target = Some(downloads::SshTarget {
                    profile,
                    user,
                    config,
                });
            }
            let base = tauri::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
            login_url(base.clone(), token.as_deref())?;
            ensure_active(&session)?;
            drop(reservation);
            let mut command = Command::new("ssh");
            command
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = register_tunnel(&app.state::<Connections>(), &record.id, command, port)?;
            let rollback_app = app.clone();
            let id = record.id.clone();
            let expected = child.clone();
            pending = Some(TunnelAttempt {
                rollback: Some(Box::new(move || {
                    stop_tunnel_state(&rollback_app.state::<Connections>(), &id, Some(&expected));
                    #[cfg(target_os = "macos")]
                    if let Ok(mut targets) = rollback_app.state::<Connections>().ssh.lock() {
                        downloads::remove_ssh_target(&mut targets, &id);
                    }
                })),
            });
            bind_pending_slot(&slot, &child)?;
            ensure_active(&session)?;
            tauri::async_runtime::spawn_blocking(move || {
                ssh_ready_with_timeout(child, port, Duration::from_secs(5))
            })
            .await
            .map_err(|_| "SSH 检查失败")??;
            ensure_active(&session)?;
            base
        }
        _ => return Err("连接模式无效".into()),
    };
    let target = login_url(base.clone(), token.as_deref())?;
    ensure_active(&session)?;
    let view = if let Some(view) = existing {
        view.navigate(target).map_err(|_| "无法重新加载标签")?;
        view
    } else {
        let nav_base = base.clone();
        let nav_app = app.clone();
        let popup_app = app.clone();
        let popup_base = base.clone();
        let popup_session = Arc::downgrade(&session);
        let popup_label = label.clone();
        let mut builder = tauri::webview::WebviewBuilder::new(&label, WebviewUrl::External(target))
            .initialization_script(format!(
                "{}\n{}",
                super::diagnostics::file_actions_initialization_script(),
                super::diagnostics::initialization_script()
            ))
            .disable_drag_drop_handler()
            .on_document_title_changed(|_, title| super::diagnostics::diagnose_title(&title))
            .on_page_load(|view, payload| {
                if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                    if payload.url().query_pairs().any(|(key, _)| key == "token") {
                        let _ = view.eval(
                            "history.replaceState(null, '', location.pathname + location.hash)",
                        );
                    }
                    let _ = view.eval(super::diagnostics::file_actions_probe_script());
                    let _ = view.eval(super::diagnostics::page_snapshot_eval_script());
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
                    if popup_session
                        .upgrade()
                        .is_some_and(|s| !s.cancelled.load(Ordering::SeqCst))
                    {
                        if let Some(view) = popup_app.get_webview(&popup_label) {
                            let _ = view.navigate(url);
                        }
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
        #[cfg(target_os = "windows")]
        {
            builder = builder.data_directory(
                app.path()
                    .app_data_dir()
                    .map_err(|_| "无法定位分区目录")?
                    .join("partitions")
                    .join(&record.id),
            );
        }
        let window = app.get_window("main").ok_or("主窗口不可用")?;
        let (x, y, w, h) = content_layout(content_region(app)?);
        let view = window
            .add_child(
                builder,
                tauri::LogicalPosition::new(x, y),
                tauri::LogicalSize::new(w, h),
            )
            .map_err(|_| "无法创建标签内容")?;
        if ensure_active(&session).is_err() {
            let _ = view.close();
            return Err("标签已关闭".into());
        }
        view
    };
    {
        let binding = slot.lock().map_err(|_| "标签状态不可用")?;
        if binding.closed || session.cancelled.load(Ordering::SeqCst) {
            let _ = view.close();
            return Err("标签已关闭".into());
        }
        app.state::<Connections>()
            .urls
            .lock()
            .map_err(|_| "连接状态不可用")?
            .insert(record.id.clone(), base.clone());
        #[cfg(target_os = "macos")]
        if record.mode == "ssh-forward" {
            app.state::<Connections>()
                .ssh
                .lock()
                .map_err(|_| "SSH 状态不可用")?
                .insert(
                    record.id.clone(),
                    ssh_target.take().ok_or("SSH 状态不可用")?,
                );
        }
        if let Some(guard) = pending.as_mut() {
            guard.commit();
        }
    }
    // Re-read the safe region in case the window resized while the child was created.
    layout(app);
    install_recovery_events(app, &record.id, &base);
    app.state::<Connections>()
        .tabs
        .lock()
        .map_err(|_| "标签状态不可用")?
        .activate(Some(&record.id))?;
    apply_visibility(app)?;
    Ok(tunnel_generation(app, &record.id))
}
pub fn delete(app: &tauri::AppHandle, id: &str) -> Result<(), String> {
    let result = (|| {
        if let Some(view) = app.get_webview(&format!("dsh-{id}")) {
            view.clear_all_browsing_data()
                .map_err(|_| "无法清理节点浏览数据")?;
            close(app, id)
        } else {
            // A temporary hidden child requests system clearing for the same per-node data store.
            let window = app.get_window("main").ok_or("主窗口不可用")?;
            let mut builder = tauri::webview::WebviewBuilder::new(
                format!("clear-{id}"),
                WebviewUrl::External("about:blank".parse().unwrap()),
            );
            #[cfg(target_os = "macos")]
            {
                builder = builder.data_store_identifier(partition_id(id));
            }
            // data_store_identifier is a no-op on Windows, so the clear child must
            // target the same per-node data_directory the tab itself uses.
            #[cfg(target_os = "windows")]
            {
                builder = builder.data_directory(
                    app.path()
                        .app_data_dir()
                        .map_err(|_| "无法定位分区目录")?
                        .join("partitions")
                        .join(id),
                );
            }
            let view = window
                .add_child(
                    builder,
                    tauri::LogicalPosition::new(0., 56.),
                    tauri::LogicalSize::new(1., 1.),
                )
                .map_err(|_| "无法打开待清理分区")?;
            let _ = view.hide();
            let cleared = view
                .clear_all_browsing_data()
                .map_err(|_| "无法清理节点浏览数据");
            let _ = view.close();
            cleared?;
            close(app, id)
        }
    })();
    if result.is_ok() {
        super::diagnostics::forget_node(app, id);
    }
    result
}
pub fn mark_transport_failed(app: &tauri::AppHandle, session: &Arc<TabSession>, generation: u64) {
    let marked = app
        .state::<Connections>()
        .tabs
        .lock()
        .map(|mut tabs| tabs.mark_failed(session, generation))
        .unwrap_or(false);
    if marked {
        let _ = apply_visibility(app);
        publish(app);
    }
}
pub fn reveal(app: &tauri::AppHandle) {
    app.state::<Connections>()
        .window_hidden
        .store(false, Ordering::SeqCst);
    let _ = apply_visibility(app);
}
pub fn is_tab_menu_action(action: &str) -> bool {
    matches!(action, "manager" | "new" | "close")
}
pub fn install(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
    #[cfg(target_os = "macos")]
    {
        let manager = MenuItem::with_id(app, "manager", "节点管理", true, Some("CmdOrCtrl+1"))?;
        let new = MenuItem::with_id(app, "new", "新建连接标签", true, Some("CmdOrCtrl+T"))?;
        let close = MenuItem::with_id(app, "close", "关闭当前标签", true, Some("CmdOrCtrl+W"))?;
        let file = Submenu::with_items(app, "文件", true, &[&manager, &new, &close])?;
        let about = PredefinedMenuItem::about(app, None, None)?;
        let quit = PredefinedMenuItem::quit(app, None)?;
        let application = Submenu::with_items(app, "DSH Client", true, &[&about, &quit])?;
        let edit = Submenu::with_items(
            app,
            "编辑",
            true,
            &[
                &PredefinedMenuItem::undo(app, None)?,
                &PredefinedMenuItem::redo(app, None)?,
                &PredefinedMenuItem::cut(app, None)?,
                &PredefinedMenuItem::copy(app, None)?,
                &PredefinedMenuItem::paste(app, None)?,
                &PredefinedMenuItem::select_all(app, None)?,
            ],
        )?;
        app.set_menu(Menu::with_items(app, &[&application, &file, &edit])?)?;
        app.on_menu_event(|app, event| {
            let action = event.id().as_ref();
            if is_tab_menu_action(action) {
                if let Some(shell) = app.get_webview("main") {
                    let _ = shell.emit("tab-action", serde_json::json!({"action":action}));
                }
                reveal(app);
            }
        });
    }
    // Windows has no NSMenu: one 「文件」 submenu carries the tab actions plus
    // quit, all through the same cross-platform tauri::menu items.
    #[cfg(target_os = "windows")]
    {
        let manager = MenuItem::with_id(app, "manager", "节点管理", true, Some("CmdOrCtrl+1"))?;
        let new = MenuItem::with_id(app, "new", "新建连接标签", true, Some("CmdOrCtrl+T"))?;
        let close = MenuItem::with_id(app, "close", "关闭当前标签", true, Some("CmdOrCtrl+W"))?;
        let separator = PredefinedMenuItem::separator(app)?;
        let quit = MenuItem::with_id(app, "quit", "退出", true, Some("CmdOrCtrl+Q"))?;
        let file = Submenu::with_items(
            app,
            "文件",
            true,
            &[&manager, &new, &close, &separator, &quit],
        )?;
        app.set_menu(Menu::with_items(app, &[&file])?)?;
        app.on_menu_event(|app, event| {
            let action = event.id().as_ref();
            if is_tab_menu_action(action) {
                if let Some(shell) = app.get_webview("main") {
                    let _ = shell.emit("tab-action", serde_json::json!({"action":action}));
                }
                reveal(app);
            } else if action == "quit" {
                app.exit(0);
            }
        });
    }
    if let Some(window) = app.get_window("main") {
        let handle = app.handle().clone();
        let owned = window.clone();
        window.on_window_event(move |event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                handle
                    .state::<Connections>()
                    .window_hidden
                    .store(true, Ordering::SeqCst);
                let _ = owned.hide();
            }
            tauri::WindowEvent::Resized(_) | tauri::WindowEvent::ScaleFactorChanged { .. } => {
                layout(&handle)
            }
            _ => {}
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tabs_keep_identity_choose_neighbor_and_cancel_pending_on_close() {
        let mut tabs = TabRegistry::default();
        let a = tabs.begin("a", "A", 10);
        let b = tabs.begin("b", "B", 11);
        assert_eq!(
            tabs.begin("a", "A", 12).generation.load(Ordering::SeqCst),
            10
        );
        tabs.activate(Some("b")).unwrap();
        let closed = tabs.close("b").unwrap();
        assert!(closed.cancelled.load(Ordering::SeqCst));
        assert_eq!(tabs.snapshot().active_id.as_deref(), Some("a"));
        tabs.close("a");
        assert!(a.cancelled.load(Ordering::SeqCst));
        assert!(tabs.snapshot().active_id.is_none());
        assert!(b.cancelled.load(Ordering::SeqCst));
    }
    #[test]
    fn stale_completion_cannot_restore_closed_or_replaced_tab() {
        let mut tabs = TabRegistry::default();
        let a = tabs.begin("a", "A", 1);
        tabs.close("a");
        let b = tabs.begin("a", "A", 2);
        assert!(!tabs.finish(&a, 1, true));
        assert!(tabs.finish(&b, 2, true));
        assert_eq!(tabs.snapshot().tabs[0].generation, 2);
        assert_eq!(tabs.snapshot().tabs[0].state, "ready");
    }
    #[test]
    fn failed_tabs_reopen_on_the_same_webview_session_with_a_new_generation() {
        let mut tabs = TabRegistry::default();
        let first = tabs.begin("a", "A", 1);
        assert!(tabs.finish(&first, 1, true));
        assert!(tabs.mark_failed(&first, 1));
        assert_eq!(tabs.snapshot().active_id, None);
        let retry = tabs.begin("a", "A", 2);
        assert_eq!(retry.state.lock().unwrap().as_str(), "opening");
        assert_eq!(retry.generation.load(Ordering::SeqCst), 2);
        assert!(Arc::ptr_eq(&first, &retry));
        assert!(!tabs.finish(&first, 1, true));
        assert_eq!(tabs.snapshot().tabs[0].state, "opening");
        assert!(ensure_active(&retry).is_ok());
        assert!(!tabs.mark_failed(&retry, 1));
        tabs.close("a");
        assert!(ensure_active(&retry).is_err());
    }
    #[test]
    fn menu_action_routes_to_reveal() {
        assert!(is_tab_menu_action("manager"));
        assert!(is_tab_menu_action("new"));
        assert!(is_tab_menu_action("close"));
        assert!(!is_tab_menu_action("quit"));
        assert!(!is_tab_menu_action(""));
        assert!(!is_tab_menu_action("Manager"));
    }
    #[test]
    fn layout_reserves_the_tabbar_below_the_system_titlebar() {
        // macOS visible titlebar: full-size native parent, safe HTML viewport starts 33pt down.
        assert_eq!(
            content_layout((0., 33., 1180., 747.)),
            (0., 89., 1180., 691.)
        );
        // Fullscreen has no titlebar inset; logical coordinates are independent of backing scale.
        assert_eq!(
            content_layout((0., 0., 1512., 982.)),
            (0., 56., 1512., 926.)
        );
        assert_eq!(content_layout((8., 28., 900., 500.)), (8., 84., 900., 444.));
    }
    #[test]
    fn layout_keeps_header_constant_across_retina_and_small_window() {
        assert_eq!(
            content_layout((0., 0., 1440., 900.)),
            (0., 56., 1440., 844.)
        );
        assert_eq!(content_layout((0., 0., 500., 40.)), (0., 56., 500., 0.));
    }
}
