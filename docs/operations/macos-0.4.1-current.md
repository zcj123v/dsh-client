# DSH Client 0.4.1 macOS 当前主线发布说明

本文是 `.13` 上当前主线版本（提交 `fbe8faa`）的入口文档。0.3 → 0.4.1 的分阶段预览与验收记录保留为历史文档，本文串起它们的结论并补充最新状态：

- [macos-0.3-preview.md](macos-0.3-preview.md)：0.3.0 节点入口链（LAN → WG）与本机快捷入口预览验收。
- [macos-0.4-tabs-preview.md](macos-0.4-tabs-preview.md)：0.4.0 原生多标签预览与 `.13` 首次实机安装。
- [macos-0.4.1-tabs-layout-fix.md](macos-0.4.1-tabs-layout-fix.md)：0.4.1 标签栏避让标题栏修复、用户实机确认与资源监控基线。
- [macos-native-download.md](macos-native-download.md)：SSH 文件下载 Runbook，v2 / v3 实机验收与安装回滚流程（本文安装、回滚步骤沿用其 §4 / §6）。

## 1. 适用范围

- macOS 14+ Apple Silicon（arm64）；未签名、未公证的 adhoc 测试包，Gatekeeper 拦截时对受信任包用 Finder 右键打开。
- 参考安装机：`.13`（`zcj123vdeMacBook-Air.local`，arm64）。纯客户端：不启动、不重启、不修改任何 DSH Host / worker / Profile。
- 0.4.1 起 `src-tauri/src/tabs.rs` 不再是 macOS 专属模块：Windows 走同一标签模型（`a10465d`…`c741246`），并新增 Windows 专属的系统托盘与启动清理（`4a77181`…`93ae8c2`，见 §2）；Linux 仍是每连接独立窗口。SSH 文件下载（`downloads.rs`）、页面诊断读取与会话通知仍仅 macOS：诊断/通知的上报 IPC 远程授权已随标签注入放宽到 Windows（`4a77181`），但 `save_download` 通道、诊断读取命令与通知投递都只落在 macOS。Android 是 HTTPS-only 的独立实现，不支持 SSH。

## 2. 包含能力

| 能力 | 引入 | 平台 | 说明 |
| --- | --- | --- | --- |
| 原生标签栏 | 0.4.0（`3b84cd0`），布局修复 0.4.1（`66fcdb2`） | macOS + Windows（0.4.1，`a10465d`…`c741246`） | 每节点是主窗口内的子 WebView，不再开独立窗口；标签栏固定 56 CSS px，子 WebView 用 AppKit `contentLayoutRect` 避让系统标题栏；菜单 ⌘1 / ⌘T / ⌘W；红色关闭按钮只隐藏窗口，Dock 图标恢复。Windows 差异（`cc19a1a`…`c741246`）：每标签的子 WebView 经 `add_child` 挂到主窗口，内容区直接取 `inner_size` 客户区（已不含标题栏、无需避让），每节点数据分区用 `data_directory`，菜单为跨平台 `Menu`/`Submenu`（`Ctrl+1` / `Ctrl+T` / `Ctrl+W` / `Ctrl+Q`）而非 NSMenu |
| 节点入口链 | 0.3.0（`c925426`） | 桌面（Android 只读 HTTPS 入口） | 每节点 1–8 个入口（LAN HTTPS / WG 域名 / SSH 转发），打开时从上到下依次探测、失败自动回退；管理页显示尝试过程与当前入口 |
| SSH 文件下载 | 0.4.1（`3c78f70`…`32b6751`） | 仅 macOS | 节点页文件卡的「下载」/「另存为…」经该节点既有 SSH 转发执行 `cat -- <path>` 流式写入本地，不经 HTTP；`download` 模式直接落系统下载目录并自动避让重名、从不覆盖；`saveAs` 走系统保存对话框；仅 SSH 转发连接支持，直连模式返回明确错误 |
| 配置 JSON 导入导出 | `0d21192` | 桌面 + Android | 节点配置导出 / 导入 / 编辑 JSON；桌面用原生保存对话框与系统剪贴板，Android 走 SAF；导入前预览并确认 |
| 节点页面诊断 | `6dc5d53` | 仅 macOS | 「节点管理」里每个节点的「诊断」按钮按需读取该节点页面的脚本错误、未处理 rejection、已注册侧栏标签页类型、模块加载阶段与 documentpreview 生命周期 |
| 模块挂钩 + provide-scope 修复 | `118bde5`…`fbe8faa` | 仅 macOS | 注入节点 WebView、包装 DSH 的 `__ModuleLoader__.load`，对三个官方模块做观察（见 §2.1 事故记录） |
| 会话通知 | `dd4ae76`、`522857b` | 仅 macOS | 后台会话完成 / 需要确认 / 出错时发系统通知；只读订阅官方 `uiSession.sessionStatus` 与 `api-session/error`，正在看的会话不通知；按（节点, 会话, 事件）5 秒去重并限速；经 `UNUserNotificationCenter` 投递，被拒时降级 `osascript`（显示为脚本编辑器） |
| 系统托盘与启动清理 | 0.4.1（`4a77181`…`93ae8c2`） | 仅 Windows | 窗口红色 × 只隐藏窗口（任务栏图标随之消失且没有 Dock），托盘是恢复入口：左键单击与菜单「显示窗口」都经 `tabs::reveal` 唤回主窗口，菜单「退出」完全退出并回收全部 SSH。启动时清理强杀客户端遗留的孤儿 `ssh.exe -L` 转发，只结束同时满足四条件的进程——命令行以 ssh 开头、转发目标为回环、本地端口 40000–59999、父进程经 PowerShell 探测确认不存在（仅 `FullyQualifiedErrorId NoProcessFoundForGivenId` 算确认）；父进程状态不确定一律跳过，PowerShell 非零退出时整体丢弃其输出，宁可漏杀不可误杀 |

### 2.1 事故记录：文件预览失效与共享 Cordis provide 污染（最终结论）

**症状**（2026-11-27，`.13`）：文件预览在客户端失效——工作区文件全部灰显，点文件链接报 `no registered tab type claims "dsh-resource://file/..."`；同一 Host 在浏览器里正常。

**根因是客户端自己的挂钩，与 WKWebView 无关**（Node 下用同一份 Cordis 可复现）。早期挂钩写法是 `ctx.provide = function ...`。在 Cordis 里 `provide` 是 ReflectService 上的 mixin accessor，这个赋值被 `Reflect.set(service, key, value)` 路由到**共享的** ReflectService 实例并绑定到挂钩所在的 fiber。之后所有模块的服务注册都被绑到错误的 fiber——首当其冲是官方 `documentpreview` 插件（它是 sidebar 的 inject 依赖，紧随 sidebar 加载）：它在错误 fiber 上注册服务后读自己的 `ctx.documentPreviews` 抛 `cannot get property "documentPreviews" without inject`；该异常被模块系统吞掉，页面没有任何报错，`text` 标签页类型因此从未注册。

**修复**（`fbe8faa`）：挂钩改为 `Object.defineProperty` 在当前上下文定义 own property（`defineContextOverride`），遮蔽 mixin accessor、只作用于该对象，共享 ReflectService 不受影响；`documentpreview` 包装器完全不触碰 `provide`。回归测试 `tests/file-actions-cordis.test.ts` 从本机 DSH runtime 加载真实 Cordis、按页面真实顺序驱动挂钩（恢复旧赋值写法两个用例即红）。

**弯路教训**：排查中先加了「把 documentPreviews 钉到上下文」的 workaround（`6dc5d53`），后来才定位到真根因并在 `fbe8faa` 删除——先固定现象再找根因可以，但 workaround 不能留作修法。

## 3. 构建与产物哈希

- 当前主线构建：提交 `fbe8faa`（2026-11-28）。
- ZIP：`DSH-Client-0.4.1-macos-provide-scope-fix-final-arm64.zip`，SHA-256
  `8707c168a70fa6be1fec2bca5d1cf4f3c9b2e1c6d89ae488c50054900e3458d1`
- APP 二进制（`Contents/MacOS/dsh-client`）：SHA-256
  `b60760644cea1755b5270da3af3ee6d844798839f2943d95e4ab0d6c7f21622b`
- 版本 0.4.1、arm64、adhoc 未签名；ZIP 与包内二进制哈希均已核对。
- 回归（提交 `fbe8faa` 工作树实测）：前端 `pnpm test` 15 个文件 86 项通过（含 `tests/file-actions-cordis.test.ts` 2 项，基于真实 Cordis）；`cargo test --manifest-path src-tauri/Cargo.toml --lib` 63 通过、2 忽略（原有 opt-in live-SSH / HTTP fixture 用例）；`pnpm typecheck`、`pnpm build` 通过。
- 验收链路上的历史二进制：SSH 下载 v3 `9f11e0cb…`（提交 `32b6751`）；预览修复 + 诊断 `b55392d3…`（提交 `6dc5d53`）；根因 A/B 去 workaround `e3d71b57…`。完整记录见 [macos-native-download.md](macos-native-download.md) §4。
- 构建命令与安装前门禁（含用 `.6` runtime 真实 `lib/client.js` 跑「Cordis 一致」探针）沿用 [macos-native-download.md](macos-native-download.md) §3。

## 4. 安装到 `.13`

流程与 [macos-native-download.md](macos-native-download.md) §4 完全一致，摘要：

1. 只读核实目标主机：`ssh -F ~/.ssh/dsh-fleet-config dsh-air 'hostname; uname -m'` 必须返回 `zcj123vdeMacBook-Air.local` / `arm64`，不符即停。
2. `scp -F ~/.ssh/dsh-fleet-config <zip> dsh-air:/tmp/`，远端 `shasum -a 256` 与本地一致才继续。
3. 正常退出旧客户端（`osascript … quit`，轮询 `pgrep -x dsh-client` 退出）。
4. 备份旧 APP：`mv ~/Applications/"DSH Client.app" ~/Applications/"DSH Client-0.4.1-before-provide-scope-fix-final-20261128.app"`。
5. `ditto -x -k --sequesterRsrc /tmp/<zip> ~/Applications/`，核对安装后二进制 SHA-256 与 §3 一致，不一致即停。
6. 启动：`nohup ~/Applications/"DSH Client.app/Contents/MacOS/dsh-client" >/dev/null 2>/tmp/dsh-download-diagnostic.log &`；日志行形如 `[dsh-download] <stage>` / `[dsh-diagnostics] …`，阶段名为固定集合，不含 URL、Cookie、token、文件内容或路径。
7. 不注册自启；不重启、不干预 `.13` 上任何 DSH worker；不使用 `launchctl submit`。

当前安装记录（2026-11-28）：`.13` 安装二进制 SHA-256 `b60760644cea1755b5270da3af3ee6d844798839f2943d95e4ab0d6c7f21622b`（对应提交 `fbe8faa`）；回滚备份 `~/Applications/DSH Client-0.4.1-before-provide-scope-fix-final-20261128.app`。

## 5. 验收清单（证据）

| 项 | 结论 | 证据 |
| --- | --- | --- |
| 原生标签栏 | 通过 | 0.4.0 实装、`.13` 实机安装（[macos-0.4-tabs-preview.md](macos-0.4-tabs-preview.md)）；0.4.1 布局修复后 2026-11-17 19:48 用户实机确认「上述操作都正常」——标签栏完整可点击、＋选择与节点切换、红色关闭后 Dock 恢复（[macos-0.4.1-tabs-layout-fix.md](macos-0.4.1-tabs-layout-fix.md)） |
| 入口链 LAN → WG | 通过（本机模拟） | 0.3.0 预览：LAN 不可达回退 WG、恢复后重开重新优先 LAN，管理页显示当前入口（[macos-0.3-preview.md](macos-0.3-preview.md)）。注意是本地模拟线路故障，不等于物理 LAN/WG 网络质量验证 |
| 标签资源基线 | 已采样 | 2026-11-17 对 `.13` 0.4.1 客户端树 180 次 / 每 10 秒采样：RSS 平均约 2.53 GiB、峰值 2.93 GiB；主要来自保留多标签的 WebContent（最高单条平均约 932 MiB）。作为后续「后台标签冻结 / 按需重建」优化基线（[macos-0.4.1-tabs-layout-fix.md](macos-0.4.1-tabs-layout-fix.md)） |
| SSH 文件下载 | 通过 | v3 实机（二进制 `9f11e0cb…`，提交 `32b6751`）：257 MB debug APK `saveAs` 落盘 269164865 字节、SHA-256 `344daffbe1884d22399f64ebc6e34e643c91a652227b79a5240bbcc563e631b0` 与 `.6` 源文件一致；含空格远端路径 26 字节文件哈希一致；传输中关闭标签 → SSH 子进程退出、`pgrep -fl 'ssh.*cat --'` 无匹配、无 `.dsh-download-*` 残留（[macos-native-download.md](macos-native-download.md) §5、§5.7） |
| 文件预览修复 + 诊断 | 通过 | 二进制 `b55392d3…`（提交 `6dc5d53`）：`.13` 实机确认 `.md` 可预览；诊断显示 `text` 已注册、`previewState: apply-returned`、无页面错误 |
| 根因修复 A/B | 通过 | 去掉 workaround 后（二进制 `e3d71b57…`）`.13` 实机确认预览仍正常，证明根因就是共享服务污染（提交 `fbe8faa` 记录） |
| 当前安装 | 已核对 | `.13` 二进制 SHA-256 `b6076064…`（`fbe8faa`），ZIP 与包内二进制哈希一致（§3）；回滚备份就位（§4） |
| 回归测试 | 通过 | 见 §3：前端 15 文件 86 项、Rust 63 通过 2 忽略、typecheck / build 通过 |

## 6. 回滚

沿用 [macos-native-download.md](macos-native-download.md) §6 流程：

1. 正常退出客户端；先把当前版本整体 `mv` 移开留档（移进已存在的 APP 目录会嵌套，必须先移出）。
2. 换回本次备份：`mv ~/Applications/"DSH Client-0.4.1-before-provide-scope-fix-final-20261128.app" ~/Applications/"DSH Client.app"`。
3. 启动旧版并核对 `Contents/MacOS/dsh-client` 的 SHA-256 与该备份的构建记录一致；不删除用户节点存储或 DSH 凭据。
4. 更早备份链（ssh-read v1–v3、cookie-fix 等）与「勿再安装」的破坏版清单见 [macos-native-download.md](macos-native-download.md) §4；`DSH Client-0.4.1-ssh-read-broken-20261125.app` 不得用于回滚或安装。

## 7. 已知限制

- **下载仅 SSH 转发连接**：直连（HTTPS / 本机 loopback）连接发起保存返回「当前连接不是 SSH 转发，无法下载」。
- **通知依赖 `NSPrincipalClass` 与签名 identifier**：`src-tauri/Info.plist` 提供 `NSPrincipalClass`，Tauri 默认 Info.plist 没有它——缺了 app 就不出现在「系统设置 → 通知」，`UNUserNotificationCenter` 直接拒绝且不弹授权框。构建后必须重签 `codesign --force --deep --sign - --identifier com.zcj.dshclient`；Tauri 默认 adhoc 签名用 crate 名 `dsh_client`，identifier 变了已授予的通知权限就丢。新装版本首次需手动在系统设置里打开通知。
- **挂钩依赖官方模块形态**：`src/file-actions.ts` 挂钩依赖的官方形态只有两点（`factory` 返回 `{apply}`；`apply` 经 `ctx.provide('fileActions', …)` 注册含 `save` 的对象）。DSH 升级后若形态漂移，挂钩静默退位、下载退回官方行为（官方 blob 预读可能失败），页面其余功能不受影响；只需改这一处。
- **未单独验收项**：0.4.1 用户确认不含全屏切换；入口链未做物理 LAN/WG 网络质量测试；SSH 下载错误分支（远端文件不存在等）只有测试覆盖与统一「远端读取失败」提示，未逐一实机复现。
- **Windows / Linux**：Windows 0.4.1 起走标签模型并带系统托盘与启动清理（§2，`a10465d`…`93ae8c2`），已在 Windows 11 25H2 实机验收（标签、关到托盘、托盘恢复、窗口缩放、快捷键、登录保持均通过、无失败项）；SSH 文件下载与会话通知在 Windows 仍是 macOS 专属实现、暂不支持。Linux 仍保留每连接独立窗口形态（无标签栏），用户桌面连接验收待做。CI：0.3–0.4.1 的提交直到 2026-12-01 才推送到 `main`（此前仅 preview 分支、不触发 CI），此后每次提交都在 `main` 上、四平台 CI 均会运行；0.4.1 的 Windows/Linux 首次编译并通过即当天（desktop run `46438922850`，链接见 README 时间线）；Android CI 曾自 `04c74b1` 红到 `c741246`（非 Windows `quiet_console` 引用了 Android 未导入的 `Command`），`4a77181` 起恢复绿。
- **Android**：0.4.1 arm64 debug APK 已构建（`56a3ec6e…`，见 [android.md](android.md)）；HTTPS + 一次性 token 连接，不支持 SSH、不需要密钥功能；个人真机与真实 DSH 业务待验。
- **诊断打码是纵深防御**：页面侧与 Rust 侧双重打码并截断，不承诺可证明的内存擦除。
- **多标签资源占用**：约 2.5 GiB 级（§5 基线）；后台标签冻结 / 按需重建是后续优化方向，当前未实现。
- 包未签名 / 未公证；不注册自启；不重启目标 DSH。
