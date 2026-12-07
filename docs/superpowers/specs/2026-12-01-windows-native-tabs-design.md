# Windows 原生多标签设计

**状态**：已实现并实机验收（`e4218f6`…`3cc13ef`，2026-12-01 实施，2026-12-07 终审修复波次）
**日期**：2026-12-01
**平台**：Windows 10/11 x64（与 macOS 共用同一套标签模型）

## 1. 意图

DSH Client 在 macOS 上已经是一个窗口承载多个节点标签（0.4.0 引入）。Windows 上至今仍是「每个连接一个独立窗口」：打开三个节点就有三个窗口，任务栏三个条目，切换靠 Alt+Tab。用户希望 Windows 和 Mac 一致——**一个窗口、多个标签、点「节点管理」回列表**。

## 2. 目标 / 非目标 / 反目标

**目标**

- Windows 上一个主窗口，每个已打开节点是一个标签，切换只改可见性
- 标签栏、节点管理、关闭、失败重试的行为和 macOS 完全一致
- 复用 macOS 已验证的状态机与 SSH 生命周期，不为 Windows 另起一套
- 点红色 × 收到系统托盘，节点连接不断；托盘点回来恢复（Windows 上「隐藏」等于从任务栏消失，所以必须配托盘，这是和 macOS Dock 的根本差异）

**非目标**

- SSH 文件下载（`downloads.rs`）在 Windows 上**继续不支持**，本设计不动它
- Linux 多标签——同一套代码理论上能跑，但本次不做、不验收、不承诺
- Windows 原生 Snap Layouts / 系统标签页（WinAppSDK 能力，Tauri 不暴露）

**反目标（做成了也算失败）**

- 复制一份 `tabs.rs` 给 Windows 单独维护
- 标签栏高度随窗口大小变化
- 为了多标签改动任何 DSH 官方模块或 `.6` 的服务端
- 破坏 macOS 现有行为（所有 macOS 实机验收必须继续通过）

## 3. 约束

- **不改 DSH 官方文件、不改服务端**（仓库 `AGENTS.md`）
- Tauri 2.12.5，`add_child` 需要 `unstable` feature，目前只在 macOS 启用
- **Windows 上 `add_child` 在同步命令或事件处理器里调用会死锁**（Tauri 文档 Known issues，wry#583）——必须从 async 命令或独立线程调用
- **`data_store_identifier` 在 Windows 上不受支持**（Tauri 文档明示：仅 macOS 14+ / iOS 17+）。Windows 必须用 `data_directory`，这也是它今天的做法；每个节点一个独立目录
- 托盘用 Tauri 内置的 `tauri::tray::TrayIconBuilder`，**不引入新插件**
- 客户端在 Windows 上没有开发者工具；实机验收只能靠用户目视
- 维护者通过 SSH（session 0，无桌面）操作 Windows，**看不到 GUI**，每轮构建需用户确认效果

## 4. 方案

| 方案 | 做法 | 取舍 |
|---|---|---|
| **A. 扩展现有模块（采用）** | 把 `tabs.rs` 的 `cfg(macos)` 放宽到 `any(macos, windows)`，状态机、`open_connection`、`apply_visibility`、`close`/`delete` 全部复用；只为 Windows 新写「读内容区域」和「菜单」两个函数 | 一份代码；Windows 的差异被收敛在两个函数里 |
| B. 复制一份 `windows_tabs.rs` | 全量复制后改 | 两份 700 行的代码各自演化，改一个忘一个 |
| C. 用 `WebviewBuilder::auto_resize` | 子 WebView 按比例跟随窗口 | 省几十行布局代码，但 56px 标签栏会随窗口缩放变大变小（小窗口挤、大窗口松），与 macOS 的固定高度不一致 |

**选 A**。B 的维护成本不可接受；C 违背「标签栏固定高度」这一 macOS 已确定的交互。

## 5. 设计

### 5.1 复用与新增的边界

`tabs.rs` 现有函数按平台相关性分三类：

| 类别 | 函数 | 处理 |
|---|---|---|
| 平台无关，原样复用 | `TabRegistry`、`TabSession`、`OpenAttempt`、`begin`、`open_connection`（入口链、SSH 转发、代际）、`snapshot`、`publish`、`apply_visibility`（show/hide/focus）、`close`、`delete`、`mark_transport_failed`、`reveal`、`content_layout`（纯函数） | `cfg` 放宽，不改逻辑 |
| 平台相关，需要 Windows 实现 | `content_region`（读内容区域）、`install`（菜单/快捷键） | 按 `cfg` 各写一份 |
| 平台相关，仅 macOS | `SshTarget` 记录（供下载用） | 保持 `cfg(macos)`，Windows 不记录 |

### 5.2 内容区域（`content_region`）

- **macOS**：保留现有 AppKit `contentLayoutRect` 逻辑（子 WebView 坐标覆盖含标题栏的 NSView，必须避让）
- **Windows**：`window.inner_size()` 返回的就是客户区大小，不含标题栏和边框；坐标原点即客户区左上角。返回 `(0, 0, w, h)`

`content_layout` 统一在其上预留顶部 56 logical px 给标签栏。

### 5.3 布局（`layout`）

两平台一致：监听主窗口 `Resized` / `ScaleFactorChanged`，对每个 `dsh-*` 子 WebView 调 `set_bounds`。**不使用 `auto_resize`**。首次创建、创建后复核、缩放、最大化/还原都走同一条路径。

### 5.4 WebView 创建（`open_connection`）

`window.add_child(builder, position, size)` 两平台相同。`open_connection` 已是 `async fn`，从 tokio 线程调用，不在主线程——满足 Tauri 对 Windows 的「不能在同步处理器里调用」要求。实现时**必须确认** `add_child` 的调用栈上没有任何 `#[tauri::command]` 同步函数。

**数据分区按平台分**：macOS 用 `data_store_identifier(partition_id)`，Windows 用 `data_directory(app_data_dir/partitions/<id>)`——各自沿用现有做法，`cfg` 分开。这样 Windows 上每个节点已存在的登录 Cookie 和浏览数据**原地保留**，不是迁移。删除节点时 `clear_all_browsing_data` 在子 WebView 上调用，和现有每连接窗口的路径一致，只清该节点自己的目录。

### 5.5 菜单与快捷键（`install`）

- **macOS**：保留原生 NSMenu（应用菜单 + 文件菜单 ⌘1 / ⌘T / ⌘W）
- **Windows**：用 Tauri 跨平台 `Menu`/`Submenu`/`MenuItem` + `on_menu_event` 构建同样的三项：节点管理 `Ctrl+1`、新建标签 `Ctrl+T`、关闭当前标签 `Ctrl+W`。不依赖 AppKit

### 5.5b 系统托盘与关闭语义（仅 Windows）

macOS 的红色 × 是隐藏 + Dock 恢复，由 `RunEvent::Reopen` 兜底。Windows 没有 Dock：`hide()` 会让窗口从任务栏消失，用户无从找回。所以 Windows 配一个系统托盘：

| 动作 | 行为 |
|---|---|
| 点窗口红色 × | `on_window_event` 拦截 `CloseRequested`，`api.prevent_close()`，然后 `window.hide()`。**所有节点 SSH 转发保持** |
| 左键点托盘图标 | `window.show()` + `set_focus()` + `unminimize()` |
| 托盘右键菜单 | 「显示窗口」同上；「退出」调 `app.exit(0)` |
| 托盘图标 | `app.default_window_icon()`，不另做资源 |
| Alt+F4 | 同红色 ×（走同一个 `CloseRequested`） |
| 真正退出 | 托盘「退出」，或菜单「文件 → 退出」（`Ctrl+Q`）。触发 `RunEvent::Exit` → 现有 `stop_all` 回收全部 SSH |

托盘在 `setup` 里创建，`#[cfg(windows)]`。macOS 不建托盘，Dock 行为不变。

### 5.5c 启动时清理上一轮遗留的转发进程（仅 Windows）

托盘只保证「主动退出」能回收 ssh；崩溃、任务管理器强杀、断电之后，`ssh.exe -L` 仍会成为孤儿，占住该节点的固定本地端口，下次打开就是「本地转发端口被占用」（2026-12-01 实机发生过一次）。所以 Windows 上 `setup` 早期扫一遍：命令行形如 `ssh … -L 127.0.0.1:<port>:…` 且 `<port>` 落在本客户端的 40000–59999 端口段、且父进程已不存在的 `ssh.exe`，全部结束掉再继续启动。只杀符合这三个条件的进程，别的 ssh（包括用户自己开的）不碰。

### 5.6 `lib.rs` 门控

需要从 `cfg(target_os = "macos")` 放宽到 `cfg(any(target_os = "macos", target_os = "windows"))` 的位置：

- `mod tabs;`
- `Connections.tabs`、`Connections.ssh`（后者保持 macOS：下载不支持）
- `close_connection`、`delete_connection` 的 macOS 分支
- `list_tabs` / `switch_tab` / `close_tab` 命令及其 `tabs_api` 模块
- `setup` 里的 `tabs::install(app)?` 和 `RunEvent::Reopen` 的 `tabs::reveal`

**删除**：`lib.rs` 里 Windows 现有的 `WebviewWindowBuilder::new(&app, &label, …)` 分支（每连接一个窗口），它被标签模型取代。Linux 保留原样——它仍走那个分支，所以删除的范围要精确到 `cfg(windows)`，不能动 Linux。

**最大化**：有标签后主窗口是唯一窗口，`RunEvent::Ready` 里的 `maximize()` 保留。

### 5.7 前端

`src/native-tabs.ts` 的 `supportsNativeTabs(userAgent)` 加上 Windows：`/Macintosh|Mac OS X|Windows/i`。`TabShell.tsx`、`use-native-tabs.ts`、`App.tsx` 不改——它们本来就是跨平台的。

### 5.8 `SshTarget` 与下载

`open_connection` 里记录 `SshTarget` 到 `Connections.ssh` 的那段保持 `#[cfg(target_os = "macos")]`。Windows 上 `Connections.ssh` 字段不存在，下载相关代码不编译，`save_download` 不注册。**行为与今天一致**：Windows 不支持 SSH 下载。

## 6. 测试

- **单元测试**：`tabs.rs` 现有 6 个测试在 CI 的 Windows job 上首次运行。`content_layout`、`layout_*` 是纯函数，应直接通过；若有 AppKit 依赖需按 `cfg` 隔离
- **新增**：`content_region` 在 Windows 上返回 `(0, 0, w, h)` 的断言（用 `tauri::test::mock_app` 或纯函数抽取）
- **编译门禁**：三平台 CI 全绿
- **实机验收**（用户目视，维护者无法代劳）：
  1. 打开两个节点 → 一个窗口两个标签，切换只改可见内容
  2. 关闭一个标签 → 另一个保持，窗口不消失
  3. 点「节点管理」→ 回列表，窗口不消失
  4. 红色关闭按钮 → 窗口消失、托盘图标在、节点 SSH 转发进程**仍在**
  5. 点托盘图标 → 窗口回来，页面不重载（WebView 没销毁）
  6. 托盘「退出」→ 全部 ssh.exe 结束，进程退出
  7. 缩放/最大化 → 标签栏保持 56px，内容区跟随
  8. Ctrl+1 / Ctrl+T / Ctrl+W 生效
  9. 已打开节点的 SSH 转发在切换标签时不断开
  10. 升级前已登录的节点，升级后打开**不用重新粘 token**（数据分区原地保留）
- **macOS 回归**：现有验收项不变，特别是 SSH 下载和文件预览

## 7. 风险

| 风险 | 应对 |
|---|---|
| `add_child` 在 Windows 上死锁 | 调用链审计：确认全程 async；若仍死锁，改在 `std::thread::spawn` 里调用 |
| WebView2 多实例同 user data dir 冲突 | 每个子 WebView 已用独立 `data_store_identifier`；实测确认 |
| `hide()` 后子 WebView 的焦点/尺寸行为与 WKWebView 不同 | 实机验收第 2、4 项专门覆盖 |
| 维护者看不到 GUI，来回轮次多 | 每轮构建装好后给用户一份明确的验收清单，一次看完 |
| 放宽 `cfg` 时误伤 Linux | 门控写成 `any(macos, windows)`，不写 `not(android)`；Linux 的窗口分支用 `not(any(macos, windows))` 保留 |

## 8. 留给实现者

- Windows 菜单的具体 accelerator 写法（Tauri 的 `CtrlOrCmd+` 跨平台写法可考虑统一两平台）
- `content_region` 在 Windows 上是否需要考虑 DPI：`inner_size` 返回物理像素，`set_bounds` 用 Logical——需按 `scale_factor` 换算
- 子 WebView 创建后「创建后复核」布局的时机（macOS 是下一个 runloop tick）
