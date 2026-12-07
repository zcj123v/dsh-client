# DSH Client

连接已运行 DSH Web Host 的纯客户端。客户端不安装、启动或托管 DSH，不打包 Node、执行体、Provider 配置或私钥。

## 当前交付状态（0.4.1）

| 平台 | 状态 |
| --- | --- |
| macOS 14+ arm64 | 0.4.1 已实机验收：原生标签栏、节点入口链、SSH 文件下载、文件预览、节点页面诊断。`.13` 当前安装对应提交 `fbe8faa`，带回滚备份；发布说明见 [docs/operations/macos-0.4.1-current.md](docs/operations/macos-0.4.1-current.md) |
| Windows x64 | 已构建 NSIS 安装包；原生标签栏 + 系统托盘已实机验收（Windows 11 25H2）；SSH 下载与通知暂不支持 |
| Linux x64 | CI 通过；仍为每连接独立窗口 |
| Android arm64 | 0.4.1 arm64 debug APK 已构建；仅 HTTPS 入口 + 一次性 token，不支持 SSH、不需要密钥功能；配置 JSON 导入导出已实现并在 API36 模拟器验证；个人真机与真实 DSH 业务待验 |

0.3–0.4.1 期间的新能力中，原生标签已随 0.4.1 扩展到 Windows（连同新增的系统托盘与启动清理，实机验收见状态表）；SSH 下载、页面诊断、模块挂钩仍为 macOS 专属实现，已在该平台实机验收。Linux 仍为每连接独立窗口；Android 不包含这些桌面能力。

## 使用

1. 新建连接，填写名称。
2. 入口链（桌面）：每个节点可保存 1–8 个入口——已有 HTTPS 域名、本机 `127.0.0.1:3080` 或 SSH 转发，建议按 LAN → WG 顺序排列。打开时从上到下依次探测、失败自动回退，界面显示每次尝试的入口与当前入口；已打开的窗口 / 标签保持当前入口，关闭重开时重新按顺序选择。Android 只使用已有 HTTPS 入口。保存地址不能含 token、密码、查询参数、片段或反代子路径；非本机 HTTP 被拒绝。
3. SSH 转发入口（桌面）：选择 `~/.ssh/config`、`~/.ssh/dsh-fleet-config` 或不读取配置，填写 Host 别名、可选用户和目标 DSH 端口（默认 3080）。转发目标固定为远端 `127.0.0.1`。系统 OpenSSH 必须已能通过密钥无交互登录，主机指纹须在终端预先核对。
4. 首次连接，在左侧该连接的“一次性 token”框粘贴 **token 字符串**，然后“打开 / 重试”。不粘贴完整 URL。输入会清空，连接配置不保存 token；系统 WebView 保存认证 Cookie。
5. 之后打开时 token 留空即可。认证失效时重新填 token。编辑后保存会关闭旧连接窗口 / 标签，下一次打开采用新配置。桌面 SSH 掉线后最多自动重试 3 次（1/2/4 秒退避），耗尽后点“打开 / 重试”；列表显示恢复状态，但传输恢复不代表认证成功。
6. 删除连接会关闭窗口 / 标签、停止 SSH，并请求系统异步清除该分区浏览数据；系统 API 不提供同步完成保证，删除后不复用旧分区 ID。
7. macOS 标签栏：顶部固定“节点管理”标签；点 `＋` 可选已保存节点或新增。已就绪（ready）的标签点击直接切换、不重新加载页面；“连接中”不可重复打开；失败的标签点击重试。点标签 `×` 仅关闭该节点标签并回收对应 SSH 转发，保留节点记录与独立浏览数据。红色关闭按钮只隐藏窗口、保留所有连接，从 Dock 恢复；菜单 `⌘1` 节点管理、`⌘T` 新建标签、`⌘W` 关闭当前标签；`⌘Q` 完全退出并回收全部 SSH。
   Windows（0.4.1）同一套标签模型：一个窗口、每节点一个标签，切换不重载。红色 `×` 只把窗口收到系统托盘（任务栏图标消失，节点 SSH 转发保持）；左键点托盘图标恢复、页面不重载；右键托盘「显示窗口」/「退出」，「退出」才回收全部 SSH。快捷键 `Ctrl+1` 节点管理、`Ctrl+T` 新建、`Ctrl+W` 关闭当前标签、`Ctrl+Q` 退出。启动时清理上一轮遗留的孤儿 `ssh.exe -L` 转发进程（仅限本客户端端口段 40000–59999 且父进程确认不存在，状态不确定一律跳过），避免「本地转发端口被占用」。Linux 仍为每连接独立窗口。
8. 文件下载（macOS，SSH 转发连接）：节点页文件卡的“下载”直接落系统下载目录并自动避让重名（从不覆盖既有文件）；“另存为…”走系统保存对话框（确认后替换）。文件内容经该节点既有 SSH 转发以 `cat -- <路径>` 流式传输到本地，不经 HTTP；直连（非 SSH 转发）连接发起保存会返回明确错误。传输中关闭标签会终止远端读取并清理临时文件。详见 [docs/operations/macos-native-download.md](docs/operations/macos-native-download.md)。
9. 配置 JSON 导入导出：“导入 JSON / 编辑 JSON / 导出 JSON”按钮。导出可保存为文件或复制到剪贴板（桌面走原生对话框 / 系统剪贴板，Android 走 SAF）；导入前预览节点与入口变化并确认，入口目标有变化的节点会换用新浏览分区、需要重新登录。导出包含明文 token 时需二次确认；token 只在内存中，不写入连接配置。
10. 诊断按钮（macOS）：每个已保存节点的“诊断”按需读取该节点页面的脚本错误、未处理 rejection、已注册侧栏标签页类型、模块加载阶段与文件预览模块生命周期，可复制 JSON。页面功能在客户端失效而浏览器正常时，先用它取证据，不要靠猜。

SSH 本地端口按连接 ID 稳定分配在 40000–59999，以保留同一 origin 的 LocalStorage；端口占用时拒绝打开，避免加载已有的陌生服务。它不是任意 shell 命令入口，不接受任意 SSH 参数/配置路径。服务专用 key 不一定允许转发；`.13` 已验证“不读取配置 + 10.250.0.13 + zcj123v”的普通用户密钥路径。

## 开发与验证

```bash
pnpm install --frozen-lockfile
pnpm test
pnpm typecheck
pnpm build
source "$HOME/.cargo/env"
cargo test --manifest-path src-tauri/Cargo.toml --lib
pnpm tauri dev
```

前置：Node.js 22+、pnpm、Rust stable；macOS 需要 Xcode Command Line Tools。仅安装 Tauri CLI 不代表已完成 Android/Windows/Linux 工具链和构建。

涉及注入节点页面脚本（`src/file-actions.ts`）的改动必须额外跑 `tests/file-actions-cordis.test.ts`（依赖本机 DSH runtime 的真实 Cordis，缺失时大声跳过）。

## macOS 测试产物

```bash
pnpm tauri build --target aarch64-apple-darwin --bundles app --no-sign
ditto -c -k --sequesterRsrc --keepParent 'src-tauri/target/aarch64-apple-darwin/release/bundle/macos/DSH Client.app' DSH-Client-arm64.zip
shasum -a 256 DSH-Client-arm64.zip
```

测试包未签名/公证，不注册自启。当前系统 Finder AppleScript 打包 DMG 曾超时，APP + ZIP 是本轮可验证分发路径。目标系统实际构建命令和产物须在该平台验证后再发布。

## 文档

- [架构](docs/architecture.md)
- [安全](docs/security.md)
- [macOS 0.4.1 当前主线发布说明](docs/operations/macos-0.4.1-current.md)
- [macOS SSH 原生下载 Runbook](docs/operations/macos-native-download.md)
- [本机 macOS](docs/operations/local-macos.md)
- [MacBook Air .13](docs/operations/macbook-air-13.md)

## 各平台构建

- 桌面 CI：`.github/workflows/desktop.yml`，三平台原生 runner，依次安装依赖、运行测试（`pnpm test` / `typecheck` / `cargo test --lib`）、构建安装包并上传 Actions artifact（14 天）。Windows 需要 WebView2 Runtime、系统 OpenSSH；Linux 需要 WebKitGTK 4.1，发行版依赖见生成 DEB。
- Android CI：`.github/workflows/android.yml`，构建 arm64 debug 主 APK 和设备测试 APK，不自动安装到个人设备；[Android 原生容器与验收](docs/operations/android.md)。
- 注意：CI 触发分支为 `main` 与 `feat/**`；0.3.0–0.4.1 的提交尚未推送到 `main`（仅 11-25 之前的提交另推到了 `preview/macos-node-priority` 分支，该分支不触发 CI），因此这些版本未跑过远端 CI。

## 版本历史

- **0.2.0**（2026-11-16，`ec91d3c` 合入 main）：四平台构建齐备（Android 隔离内容容器 + 三桌面原生 runner CI）。首轮 [CI 43808066571](https://github.com/zcj123v/dsh-client/actions/runs/43808066571)：Windows/Linux 两个 job 成功并已收集产物，macOS 旧 runner 镜像被 GitHub 拒绝后改用 macos-latest；最终 [Android 构建 43815786483](https://github.com/zcj123v/dsh-client/actions/runs/43815786483) 和 [三桌面构建 43815786494](https://github.com/zcj123v/dsh-client/actions/runs/43815786494) 全成功。Android API36 模拟器 3 项仪器测试通过；`.13` 当时保留 0.1.1 现场版本。
- **0.2.1**（`a2c5601`）：桌面 SSH 掉线有限退避重连（1/2/4 秒、最多 3 次）、原窗口手动重试和代际状态过滤，修复旧窗口回调误清新任务的竞争。本机 12 项 Rust 生命周期 / 安全测试、14 项前端测试与真实 `.13` 转发丢失 / 恢复 / 回收通过；[三桌面 CI 43829650070](https://github.com/zcj123v/dsh-client/actions/runs/43829650070) 和 [Android CI 43829655132](https://github.com/zcj123v/dsh-client/actions/runs/43829655132) 全绿。macOS 同 origin 两连接 Cookie/LocalStorage 隔离、重开恢复、远端命令拒绝已实测。
- **0.2.2**（`8272f50`）：修复 Android 认证 / 网络 / TLS 失败提示被页面加载完成事件覆盖的问题，并为状态变化加入读屏 live region。API36 模拟器最终 6 项仪器测试通过，含真实 DNS 失败、自签名证书拒绝与内容未执行。最后一次远端 CI 全绿覆盖此版代码（`d57991d`，2026-11-16，desktop run 9 / Android run 10）；此后代码提交未再触发远端 CI。
- **0.3.0**（2026-11-16，`c925426`…`36a85fe`）：节点入口链——每节点 1–8 个入口按序探测回退（建议 LAN → WG），“添加本机 DSH”快捷入口，SSH pending 重试与窗口关闭取消精确化。macOS 预览包在 `.13` 验收（[macos-0.3-preview.md](docs/operations/macos-0.3-preview.md)）。
- **0.4.0**（2026-11-17，`36cd5ef`…`3b84cd0`）：macOS 原生多标签节点管理器——主窗口内子 WebView、标签栏、注册表状态机、节点选择器、`⌘1`/`⌘T`/`⌘W` 菜单，红色关闭仅隐藏窗口。`.13` 实机安装验收（[macos-0.4-tabs-preview.md](docs/operations/macos-0.4-tabs-preview.md)）。
- **0.4.1 标签布局修复**（2026-11-17，`66fcdb2`）：子 WebView 用 AppKit `contentLayoutRect` 避让系统标题栏，修复远端页面遮住标签栏。用户实机确认；含 180 次采样的资源监控基线（[macos-0.4.1-tabs-layout-fix.md](docs/operations/macos-0.4.1-tabs-layout-fix.md)）。
- **0.4.1 SSH 文件下载**（2026-11-23~25，`3c78f70`…`32b6751`）：节点页“下载 / 另存为…”经既有 SSH 转发 `cat -- <路径>` 流式落盘，不经 HTTP；模块挂钩绕过官方 blob 预读。v2 / v3 实机验收（[macos-native-download.md](docs/operations/macos-native-download.md)）。
- **0.4.1 配置 JSON 导入导出**（2026-11-25，`0d21192`）：节点配置导入 / 导出 / 编辑，桌面 + Android。
- **0.4.1 诊断与文件预览修复**（2026-11-27，`6dc5d53`）：每节点页面诊断（错误、rejection、已注册标签页类型、模块阶段）；文件预览失效先以临时 workaround 恢复。
- **0.4.1 provide-scope 根因修复**（2026-11-28，`fbe8faa`）：删除 workaround，挂钩改用 `Object.defineProperty` 定义 own property，不再污染共享 Cordis `provide`；`tests/file-actions-cordis.test.ts` 用真实 Cordis 回归。
- **0.4.1 会话通知**（2026-11-30，`dd4ae76`、`522857b`）：后台会话完成 / 需要确认 / 出错时发 macOS 系统通知；根因是 Tauri 生成的 Info.plist 缺 `NSPrincipalClass`，补上即可，adhoc 签名足够。
- **0.4.1 Windows 原生标签**（2026-12-01，`e4218f6`…`93ae8c2`，当前主线）：复用 macOS 标签模型到 Windows——同一注册表、会话代际、SSH 生命周期；新增 Windows 专属的系统托盘（红色 × 收到托盘、节点转发不断）与启动清理孤儿转发进程。顺带修复 Android CI 自 `04c74b1` 起的 `quiet_console` 编译错，并把诊断 IPC 的 ACL 放宽到 Windows。首次三平台 + Android CI 全绿；Windows 11 25H2 实机验收通过。发布说明与验收证据见 [docs/operations/macos-0.4.1-current.md](docs/operations/macos-0.4.1-current.md)。
