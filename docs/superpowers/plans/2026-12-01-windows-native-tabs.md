# Windows 原生多标签 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Windows 上和 macOS 一样：一个主窗口承载多个节点标签，红色 × 收到系统托盘、节点 SSH 不断，启动时清理上一轮遗留的孤儿转发进程。

**Architecture:** 复用 `tabs.rs` 已验证的注册表 / 会话代际 / SSH 生命周期 / 可见性切换，把 `cfg(macos)` 放宽到 `any(macos, windows)`；只为 Windows 新写「读内容区域」「菜单」「托盘 + 启动清理」。`tabs.rs` 依赖的三个页面注入函数先从 macOS-only 的 `downloads.rs` 挪到跨平台的 `diagnostics.rs`，否则标签模块在 Windows 编译不过。Windows 的每连接独立窗口（`WebviewWindowBuilder`）被标签模型取代；Linux 不动。

**Tech Stack:** Rust, Tauri 2.12.5（`unstable` feature 提供 `add_child`；内置 `tauri::tray`），TypeScript/Vitest。

**Spec:** `docs/superpowers/specs/2026-12-01-windows-native-tabs-design.md`

## Global Constraints

- 不修改任何 DSH 官方文件；不改服务端。
- SSH 文件下载（`downloads.rs` 的 `save_download`）**保持 macOS-only**；`Connections.ssh` 与 `SshTarget` 保持 `#[cfg(target_os = "macos")]`。
- Windows 上 `add_child` **不得在同步命令或事件处理器里调用**（Tauri 文档 Known issues）；`open_connection` 是 `async fn`，保持。
- Windows 数据分区用 `data_directory(app_data_dir/partitions/<id>)`，**不用** `data_store_identifier`（Windows 不支持）。
- 标签栏固定 56 logical px；不用 `auto_resize`。
- 放宽门控写 `cfg(any(target_os = "macos", target_os = "windows"))`，**不写** `not(android)`；Linux 的窗口分支用 `cfg(not(any(target_os = "macos", target_os = "windows")))` 保留。
- macOS 现有行为不得改变：每个任务结束时 macOS 的 `cargo test --lib` 与 `pnpm test` 必须全过。
- 本机无法交叉检查 Windows（`tauri-build` 在 macOS 上对 Windows 目标 panic），Windows 编译只能靠 CI。
- 维护者通过 SSH 操作 Windows（session 0，无桌面），看不到 GUI；可见行为由用户目视验收。

## Review Focus

1. **托盘「退出」后 `ssh.exe` 必须全部结束** —— Task 4 测试 `tray_exit_requests_app_exit` 断言退出走 `app.exit(0)`（触发 `RunEvent::Exit` → `stop_all`），不是 `window.close()`。
2. **红色 × 之后节点 SSH 转发进程必须仍在** —— Task 3 测试 `close_requested_hides_without_stopping_tunnels` 断言 `CloseRequested` 处理器不触碰 `Connections.tunnels`。
3. **启动清理只杀本客户端的孤儿，不碰用户自己开的 ssh** —— Task 4 测试 `cleanup_matches_only_orphaned_forwarders_in_our_port_range` 覆盖：非 `-L` 命令行、端口在段外、父进程仍活着，三种都不匹配。
4. **升级后已登录节点不用重新粘 token** —— Windows 沿用 `data_directory`，实机验收第 10 项；无自动化测试。
5. **缩放时标签栏高度不变** —— Task 2 测试 `content_layout` 已覆盖纯函数；Task 3 的 `Resized → layout` 两平台共用，实机验收第 7 项。

---

### Task 1: 把页面注入函数从 downloads 挪到 diagnostics

`tabs.rs` 在 Windows 上要编译，就不能依赖 macOS-only 的 `downloads`。它只借用了三个与下载无关的东西：桥接初始化脚本、页面加载探针、标题诊断。挪到已是跨平台的 `diagnostics.rs`。纯重构，macOS 上完整可验证，行为不变。

**Files:**
- Modify: `src-tauri/src/diagnostics.rs`（接收 5 个项 + 3 个测试）
- Modify: `src-tauri/src/downloads.rs:20-59, 236-258, 752-806`（移出，加一行 `use`）
- Modify: `src-tauri/src/tabs.rs:480,485,493`（调用点改前缀）
- Test: `src-tauri/src/diagnostics.rs` 的 `mod tests`

**Interfaces:**
- Produces（都在 `diagnostics`，供 Task 2/3 使用）:
  - `pub(crate) fn diagnostic(stage: &'static str)` — 打印 `[dsh-download] <stage>`，固定文案
  - `pub fn diagnose_title(title: &str)`
  - `pub fn file_actions_initialization_script() -> String`
  - `pub fn file_actions_probe_script() -> &'static str`

- [ ] **Step 1: 先让测试跟着走 —— 把 downloads.rs 的三个测试原样剪切到 diagnostics.rs 的 `mod tests`**

移动 `diagnostics_are_fixed_bounded_stage_messages`、`javascript_title_diagnostics_accept_only_recognized_fixed_stages`、`generated_page_load_probe_checks_only_booleans_and_restores_title`。此时它们引用的符号在 `diagnostics` 里不存在。

- [ ] **Step 2: 运行确认先失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml diagnostics:: --lib`
Expected: 编译失败，`cannot find function diagnostic_title_stage` / `file_actions_probe_script` 等。

- [ ] **Step 3: 把实现剪到 diagnostics.rs（放在 `initialization_script` 旁边）**

从 downloads.rs 剪切：`diagnostic`、`diagnostic_title_stage`（含其 `STAGES` 数组）、`diagnose_title`、`file_actions_initialization_script`、`file_actions_probe_script`。可见性：`diagnostic` 改 `pub(crate)`，其余保持。`diagnostic_title_stage` 保持私有。

- [ ] **Step 4: downloads.rs 顶部加 `use super::diagnostics::diagnostic;`**

downloads.rs 里十几处 `diagnostic("…")` 调用不动。`noted()` 留在 downloads.rs 不动。

- [ ] **Step 5: tabs.rs 三处调用改前缀**

`downloads::file_actions_initialization_script()` → `super::diagnostics::file_actions_initialization_script()`；`downloads::diagnose_title` → `super::diagnostics::diagnose_title`；`downloads::file_actions_probe_script` → `super::diagnostics::file_actions_probe_script`。

- [ ] **Step 6: macOS 全量验证**

Run: `cargo test --manifest-path src-tauri/Cargo.toml --lib && cargo build --manifest-path src-tauri/Cargo.toml`
Expected: 与移动前相同的测试数（73 passed / 2 ignored），`build` 零 warning（downloads.rs 不再有未使用的函数）。

- [ ] **Step 7: Commit**

```bash
git add src-tauri/src/diagnostics.rs src-tauri/src/downloads.rs src-tauri/src/tabs.rs
git commit -m "refactor(macos): move page-injection helpers out of the macOS-only download module

tabs.rs needs them on Windows too, where downloads does not compile."
```

---

### Task 2: 让标签模块在 Windows 上编译，前端启用标签 UI

放宽 `mod tabs`、`unstable` feature 和 `tabs.rs` 内部的门控；`content_region` 按 `cfg` 分；`SshTarget` 相关 5 处保持 macOS。此任务结束时 Windows 上标签模块**编译通过但尚未接线**（`lib.rs` 的命令仍走旧窗口路径），可见行为不变。前端门控同一步改，否则 Task 3 接线后前端仍渲染旧 UI。

**Files:**
- Modify: `src-tauri/Cargo.toml:27-31`（`unstable` 到 Windows）
- Modify: `src-tauri/src/lib.rs:14-15`（`mod tabs` 门控）
- Modify: `src-tauri/src/tabs.rs:120-153, 236-244, 356-366, 398-456`（`content_region` 分平台；5 处 SSH 目标门控）
- Modify: `src/native-tabs.ts:16-18`
- Test: `tests/native-tabs-contract.test.ts`，`src-tauri/src/tabs.rs` 的 `mod tests`

**Interfaces:**
- Consumes: Task 1 的 `super::diagnostics::{file_actions_initialization_script, diagnose_title, file_actions_probe_script}`。
- Produces:
  - `pub fn content_layout(region: (f64,f64,f64,f64)) -> (f64,f64,f64,f64)` — 不变，两平台共用
  - `fn content_region(app: &AppHandle) -> Result<(f64,f64,f64,f64), String>` — macOS 实现不变；Windows 返回 `(0., 0., w, h)`，`w/h` 来自 `window.inner_size()` 按 `scale_factor` 换成 logical

- [ ] **Step 1: 改前端测试先红**

`tests/native-tabs-contract.test.ts` 第 5 行的用例改名 `enables native tabs for macOS and Windows user agents`，把第 8 行 Windows 的期望改成 `true`，并新增一行 `expect(supportsNativeTabs('Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/131.0.0.0')).toBe(true)`（原来就是 false，直接改期望即可）。

- [ ] **Step 2: 运行确认先失败**

Run: `pnpm exec vitest run tests/native-tabs-contract.test.ts`
Expected: 1 failed，Windows UA 返回 `false`。

- [ ] **Step 3: `supportsNativeTabs` 加 Windows**

`src/native-tabs.ts:17` 正则改为 `/Macintosh|Mac OS X|Windows/i`。

- [ ] **Step 4: 运行确认通过**

Run: `pnpm exec vitest run tests/native-tabs-contract.test.ts`
Expected: 全部通过。

- [ ] **Step 5: `unstable` feature 到 Windows**

`src-tauri/Cargo.toml`：`[target.'cfg(target_os = "macos")'.dependencies]` 里的 `tauri = { version = "2", features = ["unstable"] }` 保持；新增 `[target.'cfg(target_os = "windows")'.dependencies]` 段，同样一行 `tauri = { version = "2", features = ["unstable"] }`。`objc2-app-kit`、`tempfile` 不动。

- [ ] **Step 6: `lib.rs` 的 `mod tabs` 放宽**

`lib.rs:14-15` 的 `#[cfg(target_os = "macos")] mod tabs;` 改为 `#[cfg(any(target_os = "macos", target_os = "windows"))]`。**其余 cfg 不动**——此时 Windows 上 tabs 的函数未被调用，是 dead_code，可接受（下一步接线）。

- [ ] **Step 7: `content_region` 分平台**

把 tabs.rs 现有 `content_region` 整体包进 `#[cfg(target_os = "macos")]`，新增 `#[cfg(target_os = "windows")] fn content_region(app: &AppHandle) -> Result<(f64,f64,f64,f64), String>`：取 `app.get_window("main")`，`window.inner_size()` 得 `PhysicalSize`，`window.scale_factor()` 得 `f64`，返回 `(0., 0., (w/sf) as f64, (h/sf) as f64)`；窗口不存在时 `Err("主窗口不可用")`。

- [ ] **Step 8: `open_connection` 的 WebView 分区按平台分**

builder 里现在是单独一行 `.data_store_identifier(partition_id(&record.id))`（约 tabs.rs:479）。改成 `let mut builder = WebviewBuilder::new(...)`，然后：
- `#[cfg(target_os = "macos")] { builder = builder.data_store_identifier(partition_id(&record.id)); }`
- `#[cfg(target_os = "windows")] { builder = builder.data_directory(app.path().app_data_dir().map_err(|_| "无法定位分区目录")?.join("partitions").join(&record.id)); }`

与 `lib.rs` 现有 Windows 窗口路径（681-689 行）的目录结构**完全一致**，这样已登录节点的 Cookie 原地保留。

- [ ] **Step 9: 5 处 SSH 目标代码加 macOS 门控**

- `close()` 第 238-242 行的 `{ let state = …; downloads::remove_ssh_target(…) }` 块：整体 `#[cfg(target_os = "macos")]`
- `delete()` 第 361-365 行同样处理
- `open_connection()`：`let mut ssh_target = None;`、`resolve_ssh_config` 调用、`ssh_target = Some(SshTarget{…})`、回滚里的 `remove_ssh_target`、以及最后把 `ssh_target` 插入 `Connections.ssh` 的那段——全部 `#[cfg(target_os = "macos")]`。Windows 上 `ssh_target` 变量不存在。`ssh_args(...)` 调用本身跨平台，不动。

- [ ] **Step 10: macOS 全量验证**

Run: `cargo test --manifest-path src-tauri/Cargo.toml --lib && pnpm test && cargo build --manifest-path src-tauri/Cargo.toml 2>&1 | grep -c warning`
Expected: 73 passed / 2 ignored；前端全部通过（含改过的契约测试）；warning 数为 0。

- [ ] **Step 11: Commit 并推送，让 CI 验证 Windows 编译**

```bash
git add src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/src/lib.rs src-tauri/src/tabs.rs src/native-tabs.ts tests/native-tabs-contract.test.ts
git commit -m "feat(windows): compile the tab module on Windows and enable the tab UI

Door still opens the old per-connection window until the next task wires
the commands through tabs::."
git push origin main
```
Run: `gh run watch <id> --repo zcj123v/dsh-client --exit-status`
Expected: Windows x64 success（Linux、macOS 也应 success）。若 Windows 报 dead_code warning 之外的错误，按错误修。

---

### Task 3: 接线 —— Windows 走标签模型，删掉每连接窗口

放宽 `lib.rs` 剩余的 8 处门控，删除 Windows 的 `WebviewWindowBuilder` 分支（Linux 保留），`install` 拆成「平台菜单 + 共用窗口事件」。此任务结束时 Windows 上**标签可用**：一个窗口、多个标签、× 隐藏（但还没有托盘，隐藏后需从任务栏找回——Task 4 补）。

**Files:**
- Modify: `src-tauri/src/lib.rs:130-137, 369-376, 492-500, 760-782, 868-875, 898-906, 969-992, 1046-1050, 1063-1068`
- Modify: `src-tauri/src/tabs.rs:623-675`（`install`）
- Test: `src-tauri/src/tabs.rs` 的 `mod tests`

**Interfaces:**
- Consumes: Task 2 的 `content_region`（Windows 实现）。
- Produces:
  - `pub fn install(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>>` — 两平台；内部 `#[cfg(macos)]` 原生菜单、`#[cfg(windows)]` 跨平台菜单，然后共用的 `on_window_event`
  - `pub fn reveal(app: &AppHandle)` — 不变，Task 4 的托盘点击调它

- [ ] **Step 1: 写菜单动作的纯函数测试先红**

在 `tabs.rs` 的 `mod tests` 加：`menu_action_routes_to_reveal` —— 构造 `["manager","new","close"]` 之外的 `"quit"`，断言一个新函数 `menu_action(app, "quit")` 不 panic 且不调 reveal。因为 `menu_action` 需要真实 `AppHandle`，此测试改为验证纯函数 `is_tab_menu_action(action: &str) -> bool`：`"manager"|"new"|"close"` → `true`，`"quit"` 及其他 → `false`。

- [ ] **Step 2: 运行确认先失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml is_tab_menu_action`
Expected: 编译失败 `cannot find function is_tab_menu_action`。

- [ ] **Step 3: 抽出 `is_tab_menu_action` 并重排 `install`**

```rust
pub fn is_tab_menu_action(action: &str) -> bool { matches!(action, "manager" | "new" | "close") }
```

`install` 改为：`#[cfg(macos)]` 块保留现有 NSMenu 构建；`#[cfg(windows)]` 块用 `tauri::menu::{Menu, Submenu, MenuItem, PredefinedMenuItem}` 建「文件」子菜单（节点管理 `CtrlOrCmd+1`、新建标签 `CtrlOrCmd+T`、关闭当前标签 `CtrlOrCmd+W`、分隔线、退出 `CtrlOrCmd+Q`），`app.set_menu(menu)?`，`on_menu_event` 里 `is_tab_menu_action` 为真则 `emit("tab-action") + reveal`，`"quit"` 则 `app.exit(0)`。随后两平台共用的 `window.on_window_event`（`CloseRequested` → `prevent_close` + hide；`Resized | ScaleFactorChanged` → `layout`）移出 cfg 块。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml is_tab_menu_action`
Expected: pass。

- [ ] **Step 5: `lib.rs` 接线（8 处）**

每处把 `cfg(target_os = "macos")` 改成 `cfg(any(target_os = "macos", target_os = "windows"))`，把对应的 `cfg(not(target_os = "macos"))` / `cfg(not(any(android, macos)))` 改成 `cfg(not(any(target_os = "macos", target_os = "windows")))`：
- `Connections.tabs` 字段（`.ssh` 保持 macOS）
- `open_node` 里 `tabs::begin` / `OpenAttempt` / `tabs::open_connection` 分支
- `close_connection`、`delete_connection` 的 `tabs::close/delete` 分支
- `list_tabs` / `switch_tab` / `close_tab` 三个命令及 `tabs_api` 模块
- `setup` 里的 `tabs::install(app)?`
- `RunEvent::Reopen` 的 `tabs::reveal`（Windows 不会收到 Reopen，留着无害）

**删除**：`delete_connection` 里 `#[cfg(not(any(android, macos)))]` 分支中，**仅 Windows 用的** `WebviewWindowBuilder` 创建路径改为 `#[cfg(target_os = "linux")]`，让 Linux 继续用它、Windows 不再编译它。`clear_all_browsing_data` 调用在 `tabs::delete` 里已有，不重复。

- [ ] **Step 6: macOS 全量验证**

Run: `cargo test --manifest-path src-tauri/Cargo.toml --lib && pnpm test && cargo build --manifest-path src-tauri/Cargo.toml 2>&1 | grep -c warning`
Expected: 74 passed / 2 ignored（多了 `is_tab_menu_action`）；warning 0。

- [ ] **Step 7: Commit、推送、CI**

```bash
git add src-tauri/src/lib.rs src-tauri/src/tabs.rs
git commit -m "feat(windows): route connections through the tab model

Each connection is now a child webview of the main window instead of
its own window; the per-connection WebviewWindowBuilder path stays for
Linux only. Close button hides, menu is the cross-platform one on
Windows, and the window-event handling is shared with macOS."
git push origin main
```
Expected: 三平台 CI success。

- [ ] **Step 8: 实机验收（用户）**

装 CI 产物到 Windows（交互式会话启动），用户按设计 §6 第 1、2、3、7、8、9、10 项目视验收并回报。失败项回到对应步骤修。

---

### Task 4: 系统托盘与启动清理

Windows 上隐藏的窗口没有 Dock 可回，需要托盘；强杀后的孤儿 `ssh.exe` 占住端口，启动时要清。两者都是 Windows 生命周期，放新模块 `tray.rs`。

**Files:**
- Create: `src-tauri/src/tray.rs`
- Modify: `src-tauri/src/lib.rs`（`mod tray;`、`setup` 里调用、`quiet_console` 改 `pub(crate)`）
- Test: `src-tauri/src/tray.rs` 的 `mod tests`

**Interfaces:**
- Consumes: Task 3 的 `tabs::reveal(app)`、`tabs::is_tab_menu_action`。
- Produces:
  - `pub fn install(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>>` — 建托盘（图标 `app.default_window_icon().cloned()`，菜单「显示窗口」「退出」），`on_tray_icon_event` 左键 → `reveal`，`on_menu_event` 「show」→ `reveal`、「quit」→ `app.exit(0)`
  - `pub fn cleanup_orphan_forwarders() -> usize` — 返回结束掉的进程数；两平台都编译（非 Windows 返回 0）
  - `pub fn is_our_orphan_forwarder(command_line: &str, parent_alive: bool, port_range: (u16, u16)) -> Option<u16>` — 纯函数：命令行以 `ssh` 开头、含 `-L 127.0.0.1:<port>:`、`<port>` 在段内、`!parent_alive` → `Some(port)`，否则 `None`

- [ ] **Step 1: 写纯函数测试先红**

```rust
#[test]
fn cleanup_matches_only_orphaned_forwarders_in_our_port_range() {
    let r = (40000, 59999);
    assert_eq!(is_our_orphan_forwarder("ssh -N -T -o BatchMode=yes -L 127.0.0.1:45499:127.0.0.1:3080 u@h", false, r), Some(45499));
    assert_eq!(is_our_orphan_forwarder("ssh -N -T -L 127.0.0.1:45499:127.0.0.1:3080 u@h", true, r), None, "parent alive: not an orphan");
    assert_eq!(is_our_orphan_forwarder("ssh -N -T -L 127.0.0.1:22:127.0.0.1:3080 u@h", false, r), None, "port outside our range");
    assert_eq!(is_our_orphan_forwarder("ssh user@host", false, r), None, "not a forwarder");
    assert_eq!(is_our_orphan_forwarder("codex app-server proxy", false, r), None, "not ssh");
}
```

- [ ] **Step 2: 运行确认先失败**

Run: `cargo test --manifest-path src-tauri/Cargo.toml is_our_orphan_forwarder`
Expected: 编译失败 `cannot find function`。

- [ ] **Step 3: 写 `is_our_orphan_forwarder` 与 `cleanup_orphan_forwarders` 的非 Windows 桩**

纯函数按测试实现（`-L 127.0.0.1:<port>:` 用 `split("-L 127.0.0.1:")` 取后段再 `split(':')` 取端口，`parse::<u16>()`；命令行首 token 判断 `ssh`）。`#[cfg(not(windows))] pub fn cleanup_orphan_forwarders() -> usize { 0 }`。

- [ ] **Step 4: 运行确认通过**

Run: `cargo test --manifest-path src-tauri/Cargo.toml is_our_orphan_forwarder`
Expected: pass。

- [ ] **Step 5: Windows 的 `cleanup_orphan_forwarders`**

`#[cfg(windows)]`：用 `windows` crate 已有的进程枚举（项目未依赖 `windows` crate，改用 `std::process::Command::new("powershell")` 跑一段 `Get-CimInstance Win32_Process -Filter "Name='ssh.exe'"` 转 JSON 输出 pid/parentpid/commandline，在 Rust 里对每条调 `is_our_orphan_forwarder`，命中的 `taskkill /PID <pid> /F`）。输出走 `CREATE_NO_WINDOW`（复用 `lib.rs::quiet_console`，需改为 `pub(crate)`）。返回命中数。

- [ ] **Step 6: `install`（托盘）**

`TrayIconBuilder::new("main").icon(...).menu(&menu).show_menu_on_left_click(false).on_menu_event(...).on_tray_icon_event(...).build(app)?`。菜单：`MenuItem::with_id("show","显示窗口",true,None)`、`PredefinedMenuItem::separator()`、`MenuItem::with_id("quit","退出",true,Some("CtrlOrCmd+Q"))`。`TrayIconEvent::Click { button: Left, button_state: Up, .. }` → `reveal`。`app.set_tray_icon`——Tauri 2 的 `TrayIconBuilder::build` 已注册，无需再 set。

- [ ] **Step 7: `lib.rs` 接入**

`mod tray;` 加 `#[cfg(windows)]`（非 Windows 不编译）。`setup` 开头：`#[cfg(windows)] { let _ = tray::cleanup_orphan_forwarders(); }`，在 `tabs::install` 之后：`#[cfg(windows)] tray::install(app)?;`。

- [ ] **Step 8: macOS 全量验证**

Run: `cargo test --manifest-path src-tauri/Cargo.toml --lib && pnpm test`
Expected: 75 passed / 2 ignored（多 1 个）；前端全过。

- [ ] **Step 9: Commit、推送、CI**

```bash
git add src-tauri/src/tray.rs src-tauri/src/lib.rs src-tauri/Cargo.lock
git commit -m "feat(windows): system tray and startup cleanup of orphaned ssh forwarders

Hiding a window on Windows removes it from the taskbar with no way
back, so the close button now parks the app in a tray whose click calls
tabs::reveal. A forced kill leaves ssh.exe -L orphans holding the
per-node forward port; startup now ends only the ones that are ours."
git push origin main
```
Expected: 三平台 CI success。

- [ ] **Step 10: 实机验收（用户）**

装 CI 产物，用户按设计 §6 第 4、5、6 项目视验收：红色 × 后托盘在、`ssh.exe` 仍在；点托盘窗口回来不重载；托盘「退出」后 `ssh.exe` 全部结束。再验一次 Task 3 的项没回归。

---

### Task 5: 文档收口

**Files:**
- Modify: `docs/operations/macos-0.4.1-current.md`（能力表「原生标签栏」平台列、已知限制的 Windows 条）
- Modify: `README.md`（状态表 Windows 行、使用说明的标签/托盘）
- Modify: `docs/architecture.md`（原生标签一节补 Windows 差异：`data_directory`、托盘、启动清理）
- Modify: `AGENTS.md`（Windows 构建后同样需要重签 identifier？否——这是 macOS 的要求；只加一句「Windows 上 `add_child` 不得在同步命令里调用」）

- [ ] **Step 1: 按实机验收结果更新四处文档**

把「Windows / Linux 保留每连接独立窗口形态」改为「Windows 走标签模型（0.4.1，`<commit>`），Linux 仍为独立窗口」。验收未通过的项写进已知限制，不写成已完成。

- [ ] **Step 2: Commit**

```bash
git add docs/operations/macos-0.4.1-current.md README.md docs/architecture.md AGENTS.md
git commit -m "docs: record Windows native tabs, tray and forwarder cleanup"
```
