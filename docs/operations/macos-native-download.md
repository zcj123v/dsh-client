# macOS 经 SSH 远端文件下载 Runbook

适用对象：DSH Client macOS 版，安装在 `.13`（`zcj123vdeMacBook-Air.local`，arm64）。目标是在 `.13` 连接 `.6` 的 DSH 时，把远端文件保存到本机。官方菜单项随文件类型变化：有桌面桥接时 `canSaveAs=true`，图片文件卡额外暴露「下载」（`download` 模式，直接落系统下载目录并自动避让重名），非图片文件卡只暴露「另存为…」（`saveAs` 模式，走系统保存对话框）。`download` 与 `saveAs` 模式均已实机验收（见 v2 记录）；v3 又实测了含空格路径读取和传输中关闭标签后的子进程/临时文件回收（见 §5.7）。

> 本能力只覆盖 macOS 客户端与 SSH 转发连接。直接模式（非 SSH 转发）连接不支持下载，返回明确错误。全程不修改任何 DSH 官方文件，`.6` 侧无需任何配合改动。

## 1. 实现边界与源码位置

客户端源码：

- `src-tauri/src/downloads.rs`
  - `remote_path_from_url`：从 `api/file?path=<绝对路径>` 解析远端路径，空值或相对路径报「远端路径无效」。
  - `ssh_read_args`：构造 `ssh [-F config] -o BatchMode=yes -o StrictHostKeyChecking=yes [-l user] <profile> -- cat -- '<quoted path>'`；`profile`/`user` 镜像 `policy::ssh_args` 的 safe 校验规则（未直接复用）。路径按 POSIX 单引号规则转义，因为 OpenSSH 会把远端参数拼成 shell 命令。
  - `stream_ssh_to_file`：spawn `ssh`，stdout 以固定大小缓冲显式读写到本地临时文件，并由 owner watchdog 在标签关闭/替换时杀死进程；读写失败时 kill + wait 回收；stderr 旁路线程通过 `io::copy` 排空到 sink，不积攒内容；远端非零退出报「远端读取失败」。
  - 保存对话框、下载目录、重名避让（不覆盖既有文件）、同目录 `.dsh-download-*` 临时文件、`sync_all` 后原子提交：macOS `renamex_np`，`download` 模式带 `RENAME_EXCL` 杜绝覆盖，`saveAs` 模式在系统对话框确认替换后普通重命名覆盖；失败或取消时临时文件随 `NamedTempFile` 析构删除。
  - IPC ACL：`save_download` 只接受已注册节点 WebView 的调用（origin、窗口、generation 校验）；标签关闭、替换、应用退出或新 generation 使 pending 保存失效，watchdog 终止并回收 SSH 子进程。
- `src/file-actions.ts`：节点 WebView 的 `window.dshDesktop.fileActions` 桥接，及对官方 UI 包的挂钩（见 §2）。
- `src-tauri/src/tabs.rs`、`src-tauri/src/lib.rs`：`Connections` 仅在 SSH tunnel ready 且内容 WebView 已创建/登记后记录 `SshTarget { profile, user, config }`；失败回滚、direct 模式与关闭时移除；WebView 注入与标签生命周期。
- 测试：`tests/file-actions.test.ts`（桥接与挂钩行为）、`src-tauri/src/downloads.rs` `mod tests`（路径解析、SSH 参数、流式写入与非零退出、原子提交与 owner 失效）。

信任模型（用户裁定，2026-11-25）：用户自用内部工具，安全目标是「从外部足够安全」，不在客户端内部假设网页或客户端自身被攻破。因此不做 `realpath` 往返、路径白名单、命令名白名单或工作区根目录限制；SSH 调用固定为参数数组加 `cat -- <path>`，不提供任意命令接口。外部边界保留：SSH 隧道仍绑定回环、DSH 侧登录认证不变、`.6` 的 `authorized_keys` 不因本能力改动。

直接模式（无 SSH 转发）连接发起保存时报「当前连接不是 SSH 转发，无法下载」。

## 2. 与官方包的衔接

`.6` 的官方 `@deepseek-ai/dsh-client-ui-file-actions` 保持未修改。官方 `save` 的固有行为是先把文件 `source.read` 成 Blob，超过 `/api/file` 的 50 MB 上限会在这一步失败——客户端挂钩的作用就是绕过这次预读：

- 桥接初始化脚本在节点 WebView 里把 `window.__ModuleLoader__` 属性替换为 accessor：页面脚本在桥接之后才安装 loader 时，赋进来的 loader 会先被包装再收下；安装时已存在的 loader 直接包装。
- 包装只对 `record.id === '@deepseek-ai/dsh-client-ui-file-actions'` 的注册记录生效：把该记录的 `factory` 包一层——原 `factory` 照常产出 exports；`exports.apply` 再包一层：先拦截 `ctx.provide('fileActions', …)` 拿到官方 actions，原 `apply` 照常执行（菜单、图标、locale 等副作用全部保留），然后就地把官方 `save` 换成「把原始 `url`、`name`、`mode` 直接交给 `save_download` IPC、不调用 `source.read`」的版本。官方 `apply` 把同一个 actions 对象交给菜单闭包，就地替换同时改写「注册进容器的服务」和「菜单闭包实际调用的入口」。
- **不得对同一服务名二次 `provide`**：Cordis 对重复注册同名服务直接抛错，会使整页插件加载失败（2026-11-25 在 `.13` 实机暴露：`service fileActions has been registered`，已回滚修复）。挂钩只做就地替换，不重新注册服务。
- `loader.load` 本身也用 accessor 包装：页面模块系统 `create()` 会整体替换 `target.load`（队列模式切实时模式），后替换进来的函数同样被包装；同一条注册记录只包一次。
- **失效退回**：挂钩依赖的官方形态只有两点——`factory` 返回 `{apply}`，`apply` 经 `ctx.provide('fileActions', …)` 注册含 `save` 的对象。DSH 升级后若这两点变化，挂钩静默让位，下载退回官方行为；官方预读仍会先将文件读成 Blob，之后原生桥接拒绝 blob: URL，因此下载也可能失败（不保证小文件可用），页面其他功能不受影响。挂钩逻辑集中在 `src/file-actions.ts` 一处，官方形态变化时只改这一处；不需要在任何机器上重放补丁。

## 3. 构建与离线验证

```bash
export PATH="$HOME/.cargo/bin:$PATH"   # cargo 不在默认 PATH
pnpm test && pnpm typecheck
cargo test --manifest-path src-tauri/Cargo.toml --lib
pnpm tauri build --bundles app
ditto -c -k --sequesterRsrc --keepParent "src-tauri/target/release/bundle/macos/DSH Client.app" "DSH-Client-<版本>-<标签>-arm64.zip"
shasum -a 256 "DSH-Client-<版本>-<标签>-arm64.zip" \
  "src-tauri/target/release/bundle/macos/DSH Client.app/Contents/MacOS/dsh-client"
```

- 同时记录 ZIP 与 `Contents/MacOS/dsh-client` 两个 SHA-256；发布的是未签名 adhoc 测试包，必须写明版本、架构与两个哈希，不得声称签名/公证。
- **安装前门禁（2026-11-25 事故后新增）**：用 `.6` runtime 的真实官方 `lib/client.js` 跑一次「Cordis 一致」探针——mock 的 `ctx.provide` 必须对重复服务名抛错（与真实容器一致），经 Rust 注入变换执行当前 `src/file-actions.ts`，确认：官方 `factory` 被包装、`apply` 不抛错、`fileActions` 恰好注册一次、菜单入口实际调用 `save_download` 且 `source.read` 零调用。探针抛错或出现二次注册即停止，不得安装。单测与宽松 mock 探针拦不住这类容器约束（本轮实机教训）。
- 构建前确认 `.6` 上用于验收的源文件存在并实测哈希（APK 重建后哈希会变，以验收当下为准）。
- **构建树口径**：本轮 v2 二进制构建于提交 `45de60a` 的工作树，同工作区还含随后以 `0d21192` 单独入库的「JSON 节点配置导入导出」工作线（构建当时其 `config_io.rs`、`tauri-plugin-clipboard-manager` 等改动尚未提交）。因此只检出 ssh-read 的提交序列（`4e2c17a…45de60a`）不等于完整发布树；复现或再次发布必须以分支完整树构建，并在干净检出上重跑一次构建门禁后再安装。

## 4. 备份与安装（`.13`）

1. 只读核实目标主机：`ssh -F ~/.ssh/dsh-fleet-config dsh-air 'hostname; uname -m'`，必须返回 `zcj123vdeMacBook-Air.local` / `arm64`，不符即停。
2. 传包：`scp -F ~/.ssh/dsh-fleet-config <zip> dsh-air:/tmp/`，远端 `shasum -a 256` 与本地一致才继续。
3. 正常退出旧客户端：`osascript -e 'tell application "DSH Client" to quit'`，轮询 `pgrep -x dsh-client` 直到进程退出（SSH 转发随之回收）。
4. 备份旧 APP：`mv ~/Applications/"DSH Client.app" ~/Applications/"DSH Client-0.4.1-before-ssh-read-<YYYYMMDD>.app"`；同日再次安装时加 `-v2`、`-v3` 序号，不得复用已占用的备份名。
5. 解压安装：`ditto -x -k --sequesterRsrc /tmp/<zip> ~/Applications/`。
6. 核对安装哈希：`shasum -a 256 ~/Applications/"DSH Client.app/Contents/MacOS/dsh-client"` 与构建记录一致，不一致即停。
7. 启动（直接运行二进制，stderr 落诊断日志）：

   ```bash
   nohup ~/Applications/"DSH Client.app/Contents/MacOS/dsh-client" >/dev/null 2>/tmp/dsh-download-diagnostic.log &
   ```

   日志行形如 `[dsh-download] <stage>`，阶段名为固定集合，不含 URL、Cookie、token、文件内容或路径。
8. 不注册自启；不重启、不干预 `.13` 上任何 DSH worker；不使用 `launchctl submit`。

当前安装记录（2026-11-25，v3；下方 v2 记录保留为历史）：

```text
ZIP:   DSH-Client-0.4.1-macos-ssh-read-v3-arm64.zip
ZIP SHA-256:        45e4c5b3f01469b6a82209a894d83f71c0f6daa09e73912a449fa844ee79b728
二进制 SHA-256:      9f11e0cb799429e0e01600021ee42c9bcdfd384f3ba53b620ec5101aafdd10bf
（版本 0.4.1，arm64，adhoc 未签名；构建提交 32b6751；ZIP 与安装二进制哈希均已核对）
安装主机：           zcj123vdeMacBook-Air.local（arm64）
运行 PID：           30080（安装验收时）
回滚备份：           ~/Applications/DSH Client-0.4.1-before-ssh-read-v3-20261125.app
旧版二进制 SHA-256： d225b14177b3b3de4307224217dce73471436bde0c7baf85696b4f77767b8f00
诊断日志：           /tmp/dsh-download-diagnostic.log
```

v2 安装记录（历史）：

```text
ZIP:   DSH-Client-0.4.1-macos-ssh-read-v2-arm64.zip
ZIP SHA-256:        95e233aad63683eb9d8a7e537f42ace60914215c6af3210e471cae37bfb1d3b7
二进制 SHA-256:      d225b14177b3b3de4307224217dce73471436bde0c7baf85696b4f77767b8f00
（版本 0.4.1，arm64，adhoc 未签名；含 45de60a 二次 provide 修复）
回滚备份:           ~/Applications/DSH Client-0.4.1-before-ssh-read-v2-20261125.app（0.4.1 cookie-fix 版，83ad219…）
历史:               v1 构建（490e8cf2…，ZIP f76c825f…）因二次 provide 破坏整页启动，已停放在
                     ~/Applications/DSH Client-0.4.1-ssh-read-broken-20261125.app，勿再安装；
                     v1 备份 DSH Client-0.4.1-before-ssh-read-20261125.app 与 v2 备份内容相同
更早备份链:         DSH Client-0.4.1-before-cookie-fix-20261124.app 等
```

## 5. 实机验收

在 `.13` 连接真实 `.6` DSH，不用公开网页或编译结果替代：

1. 打开节点页面后确认日志出现 `[dsh-download] bridge-installed`；没有该记录不得声称原生链路可用。该阶段可能重复出现（安装脚本 + 探针多次上报），重复本身不算异常；同时留意 `bridge-existing` / `bridge-install` 是安装期上报、`bridge-missing` / `ipc-unavailable` 才是失败。
2. 菜单项因文件类型而异（2026-11-25 实测；有桌面桥接时官方 `canSaveAs=true`）。与保存相关的菜单项：
   - 图片文件卡：同时暴露「复制图片」「下载」「另存为…」。
   - 非图片文件卡：只有「另存为…」。
   「下载」走 `download` 模式（不弹系统对话框，直接落 `~/Downloads`）；「另存为…」走 `saveAs` 模式（系统保存对话框）。
3. `download` 模式实测（本轮用 1x1 PNG 冒烟图）：点「下载」，日志阶段为
   `command-start` → `identity-accepted` → `save-start` → `download-directory-ready` →
   `transfer-start` → `save-ipc-start` → `commit-complete` → `command-saved` → `save-ipc-saved`。
   该分支没有 `dialog-start` / `dialog-selected`（不经系统对话框）。落盘 `~/Downloads/dsh-download-smoke.png`，
   **68 字节**，SHA-256 `431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460`，与 `.6` 源图
   `/private/tmp/dsh-download-smoke.png`（68 字节、同哈希、PNG 1x1 8-bit gray+alpha）逐字节一致。
   `save-ipc-start` 出现在 `transfer-start` 之后属 `document.title` 回显滞后特性，不算乱序。
4. `saveAs` 模式实测（本轮用 257 MB debug APK）：点「另存为…」，系统对话框选「下载」目录保存，日志阶段为
   `command-start` → `identity-accepted` → `save-start` → `dialog-start` → `save-ipc-start` →
   `dialog-selected` → `transfer-start` → `commit-complete` → `command-saved` → `save-ipc-saved`。
   网页侧阶段经 `document.title` 通道由 Rust 轮询回显，`save-ipc-start` 位置会滞后、`save-request` 常被下一个阶段覆盖而缺失，均属通道特性、不算乱序错误。
   落盘核对：`~/Downloads/app-universal-debug.apk`，**269164865 字节**，SHA-256
   `344daffbe1884d22399f64ebc6e34e643c91a652227b79a5240bbcc563e631b0`，与 `.6` 源文件
   `src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk`（同字节数、同哈希）一致。
   源文件重建后哈希会变：`56a3ec6e…` 是 11-23 旧 APK 的记录，11-24 重建后为 `344daffb…`；每轮以验收当下实测为准。
5. 取消测试（`saveAs` 分支）：再点一次「另存为…」并取消。取消发生在系统对话框阶段、先于 `transfer-start` 与 `NamedTempFile` 创建，实测阶段链为
   `command-start` → `identity-accepted` → `save-start` → `dialog-start` → `save-ipc-start` → `dialog-cancelled` → `command-cancelled` → `save-ipc-cancelled`，
   无 `transfer-start`。残留核对必须在 `.13` 本机终端用**锚定**命令（临时文件名形如 `.dsh-download-*`，以点开头）：
   `ls -a ~/Downloads | grep '^\.dsh-download-'; echo "temp_residue=$?"` → 无匹配、`temp_residue=1`（grep 退出码 1 = 无临时残留）。
   注意不能用未加锚点的 `grep dsh-download`：它会匹配已保存的 `dsh-download-smoke.png` 文件名本身，不能作为临时残留证据。
   覆盖语义分模式：`download` 模式同名自动加序号、从不覆盖既有文件；`saveAs` 模式尊重系统对话框的替换确认——确认替换后整体替换既有文件（2026-11-25 实测：同名确认替换了 11-18 的旧 APK）。
6. TCC 注意：SSH 会话对 `~/Downloads` 的目录列举被 macOS TCC 拒绝（`ls` / `find` 报 Operation not permitted），但按路径直接读文件可用（2026-11-25 实测：SSH 会话内 `shasum -a 256 ~/Downloads/<文件名>` 成功）。落盘哈希可在 SSH 会话直接算；残留核对需目录列举，请在 `.13` 本机终端执行 §5.5 的锚定 grep（本轮即如此取得权威结论），或先在系统设置为 sshd 授予「下载文件夹」访问。

阶段排障：

- `bridge-missing` / `ipc-unavailable`：节点 WebView 桥接未安装或 IPC 不可用。
- `identity-window-rejected` / `identity-cancelled` / `identity-origin-mismatch` / `identity-label-rejected` / `identity-unregistered` / `identity-id-rejected`：窗口、generation、origin 或节点注册校验失败。
- `command-error`（含「远端读取失败」）：远端 `cat` 非零退出——文件不存在、权限不足、SSH 配置或网络问题；错误信息不透出远端 stderr。
- `command-identity-rejected` / `save-ipc-acl-rejected`：IPC ACL 拒绝（调用方不是已注册节点 WebView）。
- 「当前连接不是 SSH 转发，无法下载」：直接模式连接发起的保存。
- `dialog-cancelled` / `command-cancelled`：用户在系统对话框取消（预期路径，仅 `saveAs` 分支）。
- `download-directory-ready`：`download` 模式的正常阶段（已定位系统下载目录），该分支没有 `dialog-start`/`dialog-selected`。
- `owner-stale` / `owner-origin-changed` / `owner-origin-missing`：标签关闭、替换或入口 origin 变化后旧请求失效（预期保护，不应再落盘）。
- `save-ipc-invalid` / `save-ipc-error` / `command-task-error`：IPC 返回异常或后台任务未完成，需结合 Rust 侧 stderr 排查。

历史验收记录（2026-11-25，v2 实机；v3 更新见 §5.7）：**完成**。

- 安装：v2 包/安装记录见 §4；`.13` 主机按 §4.1 只读核对为 `zcj123vdeMacBook-Air.local` / arm64，当前二进制 `d225b141…`、客户端进程 PID 57897，哈希与 v2 ZIP 内二进制一致（本机由 ZIP 独立解包复核）。v1（`490e8cf2…`）因二次 provide 破坏整页启动已隔离，禁止再安装。
- 下载（`download` 模式分支）：图片文件卡点「下载」→ 落盘 `~/Downloads/dsh-download-smoke.png`，68 字节、SHA-256 `431ced…`，与 `.6` 源图 `/private/tmp/dsh-download-smoke.png`（68 字节、同哈希）一致；阶段链见 §5.3（无对话框阶段）。
- 保存（`saveAs` 模式分支）：非图片文件卡点「另存为…」→ 系统对话框选 `~/Downloads` → 落盘 `app-universal-debug.apk`，269164865 字节、SHA-256 `344daffb…`，与 `.6` 源文件一致；阶段链见 §5.4。
- 取消：§5.5 阶段链无 `transfer-start`；`.13` 本机终端锚定核对 `ls -a ~/Downloads | grep '^\.dsh-download-'; echo "temp_residue=$?"` → `temp_residue=1`（grep 退出码 1 = 无临时残留），为权威结论。
- 覆盖：`saveAs` 同名保存经系统对话框确认后整体替换既有文件（§5.5）。
- 回归：`pnpm test` 70/70（12 个测试文件，`file-actions` 24/24）、`pnpm typecheck` 通过、`pnpm build` 通过、`cargo test --manifest-path src-tauri/Cargo.toml --lib` 为 49 passed / 2 ignored（2 个 ignored 为原有 opt-in 用例）。
- 口径：以上为 v2 实机验收；`download` 与 `saveAs` 两个分支均已覆盖，编译与测试通过仍不等于验收通过（见 §7）。构建树对应关系见 §3「构建树口径」。

### 5.7 v3 实机验收：SSH 路径引用与关闭取消

在 `.13` 安装 v3（构建提交 `32b6751`）后，按实际 source-of-truth 验证路径 quoting 和中途关闭清理：

- **含空格路径保存**：远端 `/tmp/dsh download smoke space.txt` 经「另存为…」保存到 `.13`，落盘 **26 字节**，SHA-256 `694ec2849f03e13098948030e0e93d8e79bb5cb35dc348f69b47cf5346435dfc`。实际远端命令读取了完整路径，证明空格路径 quoting 生效。
- **有效的中途关闭测试**：用户开始大 APK 的 `saveAs` 传输后，点击 Mac Mini 对应节点标签的关闭 `×`，并非仅切换到另一个标签。最终诊断阶段：
  `command-start` → `identity-accepted` → `save-start` → `dialog-start` → `save-ipc-start` → `dialog-selected` → `transfer-start` → `owner-stale` → `transfer-error` → `command-error`。
- 客户端侧核验：`pgrep -fl 'ssh.*cat --'` 无匹配；`.dsh-download-*` 临时文件已移除；客户端无打开的临时文件。用户在 `.13` 本机终端运行锚定检查：`ls -a ~/Downloads | grep '^\.dsh-download-'; echo "temp_residue=$?"`，无匹配且 `temp_residue=1`，确认无残留。
- **无效的早期观察**：更早一次检查时用户仅切换标签，没有关闭正在传输的节点标签；该下载随后正常完成，不能当作取消/回收测试证据。上面的关闭 `×` 实测才是有效关闭取消验收。
- 本次 v3 接受记录：ZIP SHA-256 `45e4c5b3f01469b6a82209a894d83f71c0f6daa09e73912a449fa844ee79b728`；安装二进制 SHA-256 `9f11e0cb799429e0e01600021ee42c9bcdfd384f3ba53b620ec5101aafdd10bf`；主机 `.13` arm64；验收 PID `30080`。客户端诊断日志 `/tmp/dsh-download-diagnostic.log`。
- v3 全量回归：`pnpm test` 70/70；`pnpm typecheck` 通过；`pnpm build` 通过；`cargo test --manifest-path src-tauri/Cargo.toml --lib` 为 55 passed / 2 ignored。最终产品代码审核：scoped re-review PASS。

## 6. 回滚

1. 正常退出客户端（同 §4.3）。先把当前版本整体移开留档——`mv` 到已存在的 `DSH Client.app` 目录内会变成嵌套，必须先移开：
   `mv ~/Applications/"DSH Client.app" ~/Applications/"DSH Client-0.4.1-ssh-read-v3-rolled-back-<YYYYMMDD>.app"`。
2. 换回备份：`mv ~/Applications/"DSH Client-0.4.1-before-ssh-read-v3-20261125.app" ~/Applications/"DSH Client.app"`。
   旧版备份 `DSH Client-0.4.1-before-ssh-read-v2-20261125.app` 与早期 `DSH Client-0.4.1-before-ssh-read-20261125.app` 内容相同，可作为历史替代备份；本次 v3 专用备份 SHA-256 见 §4。`DSH Client-0.4.1-ssh-read-broken-20261125.app` 是破坏页面启动的 v1 构建，不得用于回滚或安装。
3. 启动旧版并核对 `Contents/MacOS/dsh-client` 的 SHA-256 与该备份的构建记录一致；不删除用户节点存储或 DSH 凭据。
4. 用户已裁定 `.13` 不回滚到 stable 旧版：保留当前预览，直至下一个构建替换。

## 7. 升级与退役注意

- DSH 升级后官方 UI 包形态若变化，挂钩按 §2 自动退回官方行为，页面其余功能不受影响；只需检查 `src/file-actions.ts` 一处。
- 上游若原生支持桌面大文件流式保存，优先采用上游实现并移除挂钩。
- 诊断日志与本文档均不得固化 token、Cookie 值、私钥路径或生产密钥。
- 编译与测试通过不等于验收通过：每次发布以 §5 实机验收的落盘哈希核对为准。
