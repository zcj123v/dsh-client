# 架构

本地 React 壳负责连接列表、一次性认证输入、连接元数据、入口链编辑和打开状态，macOS 上还渲染原生标签栏。Rust command 负责校验来源、系统 OpenSSH、就绪探测、入口探测回退和 WebView 生命周期（macOS 为子 WebView 标签）。目标节点提供全部 DSH Web、RPC、WebSocket、会话和执行环境。

## 连接与原生边界

持久化字段采用白名单：id/name/mode/url、sshProfile/sshUser/sshConfig、remotePort、partition、createdAt/lastOpenedAt。认证正文不属于连接记录；无效或含凭据的历史记录在恢复时丢弃。

仅本地 main 窗口拥有静态 capability（`capabilities/default.json` 只授权 `main`）。原生 command 再检查调用窗口 label 和 origin。远端 dsh-* 窗口 / 子 WebView 不能导航到本地壳 origin；macOS 节点子 WebView 例外地获得三个运行时授权的只读 / 下载命令（`save_download`、`report_page_error`、`report_page_snapshot`，授权细节见安全文档），其余命令对远端来源一律拒绝。

## 窗口与存储

macOS 14+ 使用连接 ID SHA-256 的前 16 字节作为 WKWebView data store 标识；Windows/Linux 使用独立 data directory。不同连接拥有不同 Cookie/LocalStorage 容器。退出保留数据；删除连接请求系统异步清理，随后废弃 ID。系统清理 API 无同步完成保证。

Android 使用原生普通 Activity + WebViewCompat.setProfile，在任何设置/导航前选定连接 Profile；不使用 Tauri 的桌面分区选项，也不向远端注入 IPC。系统 WebView 不支持 MULTI_PROFILE 时拒绝打开。删除已加载 Profile 用持久墓碑，下次进程启动、尚未加载时清理；详见 Android 操作文档。0.4.1 arm64 debug APK 已构建，配置 JSON 导入导出在 API36 模拟器验证；个人真机与真实 DSH 业务仍待验收。

## SSH 转发

Rust 独立校验 Host/用户/端口；系统 ssh 使用参数数组、BatchMode、StrictHostKeyChecking、ExitOnForwardFailure 和保活。配置选择只允许系统默认、~/.ssh/dsh-fleet-config 或显式不读取配置（Unix /dev/null、Windows NUL）。目标始终为远端 loopback。

端口按 ID 稳定选取，先检查可绑定再启动 ssh；绑定移交存在 OS/OpenSSH 固有的极短竞争窗口，转发失败会回收子进程，不降级到其他服务。HTTP 就绪探测只是传输可达性，预登录 401/403 不等于认证成功；404/502 等不能通过探测。

SSH 在 spawn 时就进入待清理注册表。窗口销毁、删除连接、打开失败和最终退出均 kill/wait。连接期间退出同样清理 pending 进程。0.2.1 起首次传输就绪后监督 SSH 进程退出，以 1/2/4 秒退避重建，总计最多 3 次；反复掉线共享本次打开的预算，避免无限重启。恢复时仍使用原端口/分区，导航到无 token 的根 URL；认证 Cookie 复用，DSH RPC/WS 恢复依赖上游。耗尽后点击打开 / 重试可在原窗口创建新隧道会话。任务实例、窗口清理 slot 和 UI generation 避免旧回调影响替换任务。

## 认证与导航

一次性 token 只参与本次根 URL 导航，加载完成后移除当前历史项中的 token 查询参数。不保存到连接记录、不输出到日志。已有 Cookie 用于后续打开。HTTPS 依赖系统 WebView 的信任链和名称校验，不绕过自签名/过期/不匹配证书，不提供自定义证书 pinning。

主导航限制为当前 origin；外链通过系统浏览器，含明显凭据参数或非 HTTP(S) 的跳转拒绝。相同 origin 的 popup 转到当前窗口，复杂 OAuth/popup 流程仍需实机兼容验证。

## 原生标签与子 WebView（macOS、Windows）

0.4.0 起 macOS 每个节点不再是独立窗口，而是主窗口内的子 WebView（label `dsh-<节点ID>`，`src-tauri/src/tabs.rs`）。标签注册表 `TabRegistry` 是唯一事实源，维护每个标签的 id / name / state / generation；状态机为 `opening → ready | failed`，只有 `ready` 标签可直接切换（不重载页面），`failed` 必须经 `open_node` 重试（复用同一 WebView 会话与新 generation）而非当作可切换标签；关闭先把会话标记 `cancelled`，使在途打开与下载失效。

标签栏由壳页面 HTML 渲染（`src/TabShell.tsx`），固定 56 CSS px；子 WebView 的布局在 Rust 侧计算：用 AppKit 公开 API `NSWindow.contentLayoutRect` 取未被系统标题栏遮挡的内容区域，经 `contentView.convertRect_fromView` 换算成父视图坐标，再在安全区顶部预留 56 pt（`content_layout`）。初次创建、创建后复核、窗口 Resized / ScaleFactorChanged 事件共用同一布局，不写死标题栏高度，与 backing scale 无关。标签可见性按 `activeId` 切换 show/hide，非激活子 WebView 隐藏但保留。

前端 `use-native-tabs` 只收全量快照（初始化 `list_tabs`、后续 `tabs-changed` 事件或命令结果），快照替换本地状态；单调 ticket + “事件永远赢”的失效规则防止陈旧异步回退；同步失败显示固定提示并用 `list_tabs` 重试。菜单事件（⌘1/⌘T/⌘W）经 `tab-action` 事件驱动壳页面；红色关闭按钮只隐藏窗口（`window_hidden`），Dock 重开 `reveal`。

Windows（0.4.1，`a10465d`…`c741246`）走同一套模型：`TabRegistry`、会话代际、SSH 生命周期、`apply_visibility` 全部复用，`cfg` 门控为 `any(macos, windows)`。差异只在四处：内容区域直接取 `inner_size()`/`scale_factor()`（Windows 没有标题栏遮挡问题，不需要 AppKit）；每节点分区用 `data_directory(app_data_dir/partitions/<id>)`（`data_store_identifier` 在 Windows 不受支持，目录结构与此前每连接窗口一致，已登录节点不用重粘 token）；菜单用跨平台 `tauri::menu`（`CmdOrCtrl+1/T/W/Q`）而非 NSMenu；另有 Windows 专属的系统托盘（`src-tauri/src/tray.rs`，红色 × 只隐藏、左键托盘 `reveal`、菜单「退出」走 `app.exit(0)`）和启动清理（只结束「命令行以 ssh 开头 + 回环转发 + 端口 40000–59999 + 父进程经 `FullyQualifiedErrorId NoProcessFoundForGivenId` 确认不存在」的 `ssh.exe`，状态不确定一律跳过）。`tabs::delete()` 的临时清理 WebView 同样按平台分分区。

Linux：`tabs_api` 三个命令返回“当前平台尚未提供标签预览”，节点仍是每连接独立 `WebviewWindow`（`src-tauri/src/lib.rs` 的 `open_connection` Linux 分支），无标签栏与子 WebView。

## 节点入口链

连接记录新增 `endpoints` 数组（1–8 条），每条含 `label`（≤40 字符）、`mode`（direct / ssh-forward）及对应 url 或 SSH 字段；无 `endpoints` 的旧单入口记录读取为“默认入口”。前端校验在 `src/connection-model.ts`，Rust 侧 `endpoints.rs::validate_entries` 独立重验（含每条入口的 URL/SSH 参数校验、注入拒绝），且在任何传输副作用之前全部完成；token 在探测期间不发送（先校验 `login_url` 合法性）。

打开时 `try_in_order` 按保存顺序尝试：direct 入口用 `probe_url` 探测（3 秒超时、不跟随重定向、无代理；200–3xx 与 401/403 视为入口可用，404/502 等拒绝——预登录 401 只是传输可达，不等于认证成功）；ssh-forward 入口不做 HTTP 预探测，直接建立隧道并以就绪探测判定。首个成功即停止并记入 `selected_entries`；已打开的标签 / 窗口重开时沿用已选入口（保持 origin 与分区），关闭后重开重新按序选择；全部失败报“所有入口均未连接成功……”。每次尝试通过 `node-attempt` 事件回显（“正在尝试入口 N：label…”）。

Android 从原始有序入口列表选择：跳过 SSH 与 loopback HTTP、保持原顺序与原始索引，至少需要一条 HTTPS 入口，否则拒绝打开（不回退改写为 HTTP）。

## SSH 文件下载链路（macOS）

节点隧道就绪且子 WebView 登记后，`Connections.ssh` 记录该节点的 `SshTarget { profile, user, config }`（`downloads.rs`）；失败回滚、direct 模式与关闭时移除。这是下载复用的唯一通道来源。

节点页文件卡的保存动作经注入的 `fileActions` 桥接（`src/file-actions.ts`）进入 IPC `save_download`。命令先做身份校验（`require_node_content`）：调用 WebView 的 label 必须是已注册的 `dsh-<节点ID>` 且会话未取消，页面当前 origin 与登记 origin 完全一致；之后传输全程由 owner 守卫复查（关闭、替换、退出或 generation 变化即失效）。

数据面：从下载 URL 的 `path=<绝对路径>` 查询参数取远端路径，构造 `ssh [-F config] -o BatchMode=yes -o StrictHostKeyChecking=yes [-l user] <profile> -- cat -- '<POSIX 引号路径>'`，stdout 以 64 KiB 缓冲写入目标目录的 `.dsh-download-*` 临时文件，stderr 由旁路线程排空不积攒；远端非零退出报“远端读取失败”，不透出远端 stderr。提交：`sync_all` 后 macOS `renamex_np` 原子重命名——`download` 模式带 `RENAME_EXCL` 从不覆盖（重名自动加序号），`saveAs` 模式经系统对话框确认后整体替换。失败 / 取消时临时文件随 `NamedTempFile` 析构删除；传输中关闭标签由 watchdog 杀掉 ssh 子进程并回收。仅 SSH 转发连接支持；直连模式返回“当前连接不是 SSH 转发，无法下载”。

## 模块挂钩与页面注入（macOS）

`src/file-actions.ts` 由 Rust 在节点子 WebView 以 document-start 初始化脚本注入（`file_actions_initialization_script`，去掉 export 后原样执行，保证被测代码即注入代码）。注入方式是把 `window.__ModuleLoader__` 变成 accessor：页面脚本随后安装 loader 时，赋进来的 loader 先被包装再收下；loader 的 `load` 同样 accessor 化，因为页面模块系统 `create()` 会整体替换 `target.load`（队列模式切实时模式）；同一条注册记录只包一次。

对三个官方模块的观察（按注册 id 匹配）：

- `@deepseek-ai/dsh-client-ui-file-actions`：包装其 `factory` / `apply`，经 `ctx.provide('fileActions', …)` 拿到官方 actions 对象（观察方式见下），官方 `apply` 照常执行（菜单、图标、locale 副作用保留），然后就地替换 `save` 为“把原始 url / name / mode 直接交给 `save_download`、不做官方 blob 预读”的版本。**不得对同一服务名二次 provide**——Cordis 拒绝重复注册，整页插件会加载失败。
- `@deepseek-ai/dsh-client-ui-sidebar-right`：观察 `ctx.provide('sidebarRightTabs', …)`，在 `window.__dshSidebarTabsForDiagnostics` 放一个只读 facade 暴露已注册标签页类型，供诊断快照读取；官方注册原样通过。
- `@deepseek-ai/dsh-client-ui-sidebar-documentpreview`：只记录生命周期阶段（`registered → materialized → apply-started → apply-returned / apply-threw`，挂在 `window.__dshDocumentPreviewState`）并上报 apply 异常；完全不触碰 `provide`。

**为什么只能观察、不能直接赋值**：Cordis 的 `provide` 是 ReflectService 上的 mixin accessor，`ctx.provide = fn` 这类赋值会被 `Reflect.set(service, key, value)` 路由到**共享的** ReflectService 实例并绑到挂钩所在 fiber，之后所有模块的服务注册都落在错误 fiber——首个受害者是紧随 sidebar 加载的 documentpreview（其 inject 依赖）：读自己的 `ctx.documentPreviews` 抛 `cannot get property "documentPreviews" without inject`，异常被模块系统吞掉，页面无任何报错，`text` 标签页类型从未注册，文件预览整体失效（工作区文件灰显、链接报 `no registered tab type claims "dsh-resource://file/..."`）。该问题与 WKWebView 无关，Node 下同一份 Cordis 可复现。挂钩因此一律用 `defineContextOverride`（`Object.defineProperty` 在当前上下文定义 own property）遮蔽 accessor，只作用于该对象；官方 provide 原样透传。回归测试 `tests/file-actions-cordis.test.ts` 从本机 DSH runtime 加载真实 Cordis、按页面顺序驱动。排查弯路：`6dc5d53` 曾以“把 documentPreviews 钉到上下文”的 workaround 恢复预览，`fbe8faa` 找到真根因后删除。

挂钩依赖的官方形态只有两点：`factory` 返回 `{apply}`，`apply` 经 `ctx.provide('fileActions', …)` 注册含 `save` 的对象。DSH 升级后形态漂移时挂钩静默退位，下载退回官方行为，页面其余功能不受影响。

## 节点页面诊断数据流

发布版无 devtools，诊断（`src-tauri/src/diagnostics.rs` + `src/page-diagnostics.ts`）是查看页面为何静默失败的手段，仅注入 macOS 节点子 WebView：

- document start 初始化脚本安装 `window.onerror` 与 `unhandledrejection` 监听，经 IPC `report_page_error` 上报（页面侧先打码）；页面加载完成后再 eval 快照脚本，经 `report_page_snapshot` 上报已注册标签页类型（来自 sidebar 挂钩 facade）、启动模块清单（`window.__DSH_BOOT__.entries`）、loader 是否被发现、documentpreview 生命周期阶段与修订号。
- Rust 侧 `mask_message` 独立重打码并截断 400 字符；`script_basename` 只保留脚本文件名；每节点 50 条错误环形缓冲 + 最新一份快照（列表排序去重截断：标签页类型 40、启动模块 200）；节点删除时 `forget` 清除。
- 读取：壳页面每节点“诊断”按钮调用 `node_diagnostics`（仅本地壳可调用）——清空快照、向节点页面重新 eval 快照脚本、最多等 2 秒取新结果，返回错误列表 + 快照。
