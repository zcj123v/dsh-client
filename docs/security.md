# 安全边界与已知限制

- 客户端不运行 DSH Host，不改任何节点监听、Profile、LaunchAgent 或执行配置。
- 远程 direct 仅 HTTPS；HTTP 只允许 loopback。节点默认 loopback，通过现有 HTTPS 网关或 SSH 进入。
- URL 禁止 userinfo、查询参数、片段和子路径；token 必须用独立瞬态输入。配置按白名单持久化并校验恢复数据。
- 原生 command 接收连接字段，不接受任意进程参数。前端和 Rust 两层校验，来源必须为本地 main。
- SSH 使用系统配置/密钥/known_hosts，BatchMode=yes、StrictHostKeyChecking=yes；客户端不读取私钥、不自动接受未知主机指纹。
- per-connection WebView 与 origin 导航守卫隔离远端页面；静态 capability 只授予本地 main（`capabilities/default.json`）。macOS 节点子 WebView 例外地可调用三个运行时授权的命令（`save_download`、`report_page_error`、`report_page_snapshot`），每个命令内有独立身份收紧（见「节点页面 IPC 授权」）；其余任何命令对远端来源一律拒绝，该 ACL 有单元测试回归（`remote_node_content_can_invoke_only_the_download_command`）。
- token 加载完即从当前导航历史项移除。WebView 内部瞬态网络请求/缓存由平台处理；不承诺可证明的内存擦除或对系统诊断隐藏。
- 删除连接请求异步浏览数据清理，系统 API 不提供完成回调；UI 明确为“请求清理”，旧分区 ID 不复用。严格同步擦除仍需平台实现与独立验收。
- 外链过滤不是远端页面的完整数据防泄露沙箱；只有受信任的个人 DSH 入口应加入连接列表。
- macOS 分区最低要求系统 14；Android 以独立命名 Profile 隔离，不支持特性时拒绝打开；Windows/Linux 保留独立窗口形态，0.3–0.4.1 提交未推送到 `main`、未跑过这些版本的远端 CI（最近一次三平台 CI 全绿覆盖 0.2.2 时代代码），用户桌面仍待验证。
- TLS 仅使用系统信任链，不静默忽略证书错误；证书指纹 pinning、自签名例外、Android SSH 都尚未实现。
- 运行态不得打印 token、Cookie、Authorization、Basic Auth 或私钥。单元测试只使用假值。

- Android 远端容器不是 TauriActivity，无 JavaScript interface。Activity 不导出、备份关闭、token 不进入 Intent/恢复 Bundle；HTTPS-only、混合内容拒绝，内容页截屏受 FLAG_SECURE 保护。已加载的 Profile 删除使用持久墓碑，下次进程启动时处理，不能承诺本次调用已完成磁盘擦除。

- Android0.2.2保持主导航认证/网络/TLS错误直到下一次导航，不由onPageFinished覆盖。真实自签名loopbackTLS探针已验证系统证书拒绝、失败提示保留且页面不执行；未导入测试证书，不放宽信任链。系统可信证书/SAN路径属于当前支持范围，可选pinning及自签名例外仍不支持。

## 节点页面 IPC 授权（macOS）

- 启动时通过 `RuntimeAuthority` 仅对三个命令放行 Remote 来源（`http{s}?://*:*/*`）：`save_download`（`downloads.rs::authorize_save_download`）、`report_page_error` 与 `report_page_snapshot`（`diagnostics.rs::authorize_diagnostics`）。节点 origin 是运行时数据，静态 ACL 无法预知，因此远程授权收窄到命令级，身份校验下沉到命令内部。
- `save_download` 的命令内校验（`require_node_content`）：调用 WebView 的 label 必须是 `dsh-<节点ID>` 且已在标签注册表登记、会话未取消，页面当前 origin 与登记 origin 完全一致，否则拒绝且不做任何 I/O。请求体 `deny_unknown_fields`（不接受 path/token/cookie 等额外字段）；下载 URL 只允许 http/https、无 userinfo、无片段。传输与最终提交期间持续复查所有权（标签注册表锁 + generation + Arc 身份比对）；标签关闭、替换、应用退出或新 generation 使在途保存失效并终止 SSH 子进程。
- `report_page_error` / `report_page_snapshot`：命令内仅接受 `dsh-<节点ID>` 标签的上报；`report_page_error` 的 kind 只允许 `error` / `rejection`，其余拒绝。
- `node_diagnostics`（读取诊断）仅本地壳页面可调用（`require_shell`：main webview + 本地 origin）。
- 壳命令（`open_node`、`open_connection`、`close_connection`、`delete_connection`、`list_tabs`、`switch_tab`、`close_tab`、`node_diagnostics`、`save_config_file`、`copy_config_text`、`open_config_source`）全部要求 `require_shell`；配置导出无任意路径过 IPC（桌面路径只来自 OS 对话框，Android 走 SAF，来源站点是固定常量），导出文本有 1 MiB 上限且从不写日志。

## 诊断数据边界

- 每节点最多保留 50 条错误记录（环形缓冲，旧的先丢弃）+ 最新一份快照；删除节点时诊断记录随之清除（`forget`）。
- 消息打码规则（页面侧先打码，Rust 侧 `mask_message` 独立重打码，纵深防御）：`Bearer`、`token=`、`api_key=`、`api-key=`、`authorization=` 前缀后的值一律 `<masked>`；长度 ≥24 且字母数字混合的连续串视为 token 形态打码（纯哈希 / 纯数字放行）；消息截断 400 字符。
- `source` 只保留脚本 URL 的文件名 basename（≤120 字符），不保存完整 URL 或查询串（查询可能带凭据）。快照列表排序、去重、截断：标签页类型 ≤40、启动模块 ≤200、preview 字段 ≤80 字符。
- 诊断 eprintln 日志只含固定阶段名与节点 ID，不含页面内容、Cookie 或查询串。快照上报前页面侧同样先打码。

## 模块挂钩约束与共享 provide 事故

- 注入节点页面的脚本（`src/file-actions.ts`）只能观察：对三个官方模块（`ui-file-actions`、`ui-sidebar-right`、`ui-sidebar-documentpreview`）只包装 factory / apply、读 `provide` 参数、就地替换官方 `save` 实现；不得给 Cordis 上下文属性直接赋值（`ctx.provide = fn`、`ctx.reflect.provide = fn` 等）。这些属性是 ReflectService 上的 mixin accessor，赋值经 `Reflect.set(service, key, value)` 写到**共享的** ReflectService 实例并绑到挂钩所在 fiber，后续所有模块（首个是 inject sidebar 的 documentpreview）都会在错误 fiber 注册服务：它读自己的 `ctx.documentPreviews` 抛 `cannot get property "documentPreviews" without inject`，异常被模块系统吞掉、页面无任何报错，`text` 标签页类型未注册，文件预览整体失效（工作区文件灰显、链接报 `no registered tab type claims "dsh-resource://file/..."`，浏览器同一 Host 正常）。该问题与 WKWebView 无关，Node 下同一份 Cordis 可复现。
- 需要替换时用 `Object.defineProperty` 在当前上下文定义 own property（`defineContextOverride`），只遮蔽该对象的 accessor、不影响共享服务；官方 provide 原样透传，且不得对同一服务名二次 provide（Cordis 拒绝重复注册，会使整页插件加载失败）。
- 挂钩改动必须跑 `tests/file-actions-cordis.test.ts`：从本机 DSH runtime 加载真实 Cordis、按页面真实顺序驱动挂钩；恢复旧的直接赋值写法测试即红。
- 事故排查教训（2026-11-27~28）：先以“把 documentPreviews 钉到上下文”的 workaround（`6dc5d53`）恢复现象，后在 `fbe8faa` 定位真根因（共享服务污染）并删除 workaround；A/B 实测去 workaround 后预览仍正常。文档与代码只保留根因结论；页面功能失效时先用「节点管理 → 诊断」取错误与模块阶段，不靠猜。
