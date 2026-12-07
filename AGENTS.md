# DSH Client 维护规范

- 纯客户端边界：不得引入 DSH Host/Node 执行体或修改节点监听、Profile、执行配置。
- 默认文档中文；新能力必须写明实际支持平台，架构目标不能写成实现完成。
- URL/认证/SSH/IPC/分区改动必须补真实行为回归测试；凭据不得进入测试真实值、日志、Git 或连接配置。
- 原生安全必须在 Rust 独立校验，不能只依赖前端。
- 连接窗口关闭、失败和退出均需回收已启动及 pending SSH；禁止任意命令接口。
- 验证：pnpm test、pnpm typecheck、pnpm build、cargo test --manifest-path src-tauri/Cargo.toml --lib；平台 APP 需真实运行验收。
- 发布未签名测试包必须说明版本/哈希/架构；不把 HTTP 401 当作业务健康，不把编译通过当作登录/流式通过。
- 用户级安装可回滚，不注册自启，不重启目标 DSH。
- 注入 DSH 页面的脚本只能观察，不得给 Cordis 上下文属性直接赋值（`ctx.provide = fn`、`ctx.reflect.provide = fn` 等）。这些属性经 mixin accessor 写到**共享的 ReflectService** 上，会把后续所有模块的服务注册绑到挂钩所在的 fiber。需要替换时用 `Object.defineProperty` 在当前上下文上定义 own property；挂钩改动必须跑 `tests/file-actions-cordis.test.ts`（依赖本机 DSH runtime 的真实 Cordis）。
- `add_child` 在 Windows 上不得在同步命令或事件处理器里调用（Tauri 已知死锁，wry#583）；标签的 WebView 创建保持 `async fn`。
- Windows 启动清理只结束「命令行以 ssh 开头 + 回环转发 + 端口 40000–59999 + 父进程确认不存在」的进程；父进程状态不确定一律跳过，不得 fail-open（探测必须按 `FullyQualifiedErrorId` 区分「确实不存在」与其他错误）。
- 页面功能在客户端失效而浏览器正常时，先用「节点管理 → 诊断」取页面错误和模块阶段，不要靠猜。
- macOS 通知依赖两件事：`src-tauri/Info.plist` 的 `NSPrincipalClass`（删掉后 app 不再出现在系统通知设置里，`UNUserNotificationCenter` 直接拒绝且不弹授权框）；以及构建后必须重签 `codesign --force --deep --sign - --identifier com.zcj.dshclient`（Tauri 默认 adhoc 签名用 crate 名 `dsh_client`，identifier 一变已授予的通知权限就丢）。新装版本首次需在「系统设置 → 通知」手动打开 DSH Client，系统不自动弹框。
