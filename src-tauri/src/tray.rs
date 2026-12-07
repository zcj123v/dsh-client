//! Windows 生命周期：系统托盘与孤儿 ssh 转发的启动清理。
//!
//! Windows 上红色 × 只是 `hide`（`tabs::install` 的共用窗口事件处理器），
//! 任务栏图标随之消失且没有 Dock 可回，托盘是唯一入口；强杀客户端后
//! `ssh.exe -L` 会留在后台占住每节点的转发端口，启动时只清理“我们的”孤儿。

/// 判断一条 `ssh` 命令行是否是我们遗留的孤儿转发。
///
/// 纯函数，全部平台编译：命令行首 token（剥掉包裹的双引号后）是
/// `ssh`、含 `-L 127.0.0.1:<port>:`、`<port>` 落在 `port_range` 段内、
/// 且父进程**确认已死**（`parent_alive == Some(false)`）才返回
/// `Some(port)`。首 token 要兼容两种形态：手工命令行是裸 `ssh`，而
/// 本客户端自己 spawn 的进程是 `"ssh"`——Rust 在 Windows 上构造
/// 命令行（`make_command_line`）**总是给 argv[0] 加引号**，真实
/// 隧道的命令行以 `"ssh"` 开头，只认裸形态会让清理永远漏掉自己的
/// 转发。`Some(true)`（父进程活着）与 `None`（探测结果未知——
/// 拒绝访问等）一律 `None`：宁可漏杀，不可误杀。生产调用方只有
/// Windows 的 `cleanup_orphan_forwarders`，测试在所有桌面平台运行，
/// 所以非 Windows 的非测试构建里没有调用方。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn is_our_orphan_forwarder(
    command_line: &str,
    parent_alive: Option<bool>,
    port_range: (u16, u16),
) -> Option<u16> {
    if parent_alive != Some(false) {
        return None;
    }
    // `Command::new("ssh")` 在 Windows 上落成 `"ssh"`（argv[0] 恒被
    // 引号包裹），别的进程的命令行两种形态都可能有：剥掉首 token
    // 两侧的双引号再比较，其余条件不变。
    if !command_line
        .split_whitespace()
        .next()
        .is_some_and(|token| token.trim_matches('"') == "ssh")
    {
        return None;
    }
    let forward = command_line.split("-L 127.0.0.1:").nth(1)?;
    let port = forward.split(':').next()?.parse::<u16>().ok()?;
    (port_range.0..=port_range.1).contains(&port).then_some(port)
}

/// 非 Windows 平台没有遗留 `ssh.exe`，清理恒为 0；保留同一签名，
/// `run()` 的启动路径在所有平台统一调用。
#[cfg(not(windows))]
pub fn cleanup_orphan_forwarders() -> usize {
    0
}

/// PowerShell 父进程探测的三态字符串 → 存活结论。
/// 只有精确的 `'yes'`/`'no'` 是已知态；其余（含 `'unknown'` 和意外值）
/// 都是 `None`，调用方按「未知」处理，不进杀伤名单。
#[cfg(any(windows, test))]
fn liveness(state: &str) -> Option<bool> {
    match state {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// 枚举脚本输出的一行；`ParentAlive` 是三态字符串。
#[cfg(any(windows, test))]
#[derive(serde::Deserialize)]
struct ForwarderRecord {
    #[serde(rename = "ProcessId")]
    process_id: u32,
    #[serde(rename = "ParentAlive")]
    parent_alive: String,
    #[serde(rename = "CommandLine")]
    command_line: Option<String>,
}

/// 一轮枚举的原始产出（退出是否成功 + stdout 文本）→ 孤儿 pid 名单。
///
/// 两个 fail-closed 闸门：非零退出时整体丢弃——查询半途而废的输出
/// 哪怕看起来完整也一行都不算数；单行 JSON 解析失败只跳过该行。
/// 最终只有「父进程确认已死 + 命令行是我们的转发」的记录在名单里。
#[cfg(any(windows, test))]
fn orphan_pids(exit_ok: bool, output: &str, port_range: (u16, u16)) -> Vec<u32> {
    if !exit_ok {
        return Vec::new();
    }
    output
        .lines()
        .filter_map(|line| serde_json::from_str::<ForwarderRecord>(line).ok())
        .filter(|record| {
            is_our_orphan_forwarder(
                record.command_line.as_deref().unwrap_or_default(),
                liveness(&record.parent_alive),
                port_range,
            )
            .is_some()
        })
        .map(|record| record.process_id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_matches_only_orphaned_forwarders_in_our_port_range() {
        let r = (40000, 59999);
        assert_eq!(
            is_our_orphan_forwarder(
                "ssh -N -T -o BatchMode=yes -L 127.0.0.1:45499:127.0.0.1:3080 u@h",
                Some(false),
                r
            ),
            Some(45499)
        );
        assert_eq!(
            is_our_orphan_forwarder(
                "ssh -N -T -L 127.0.0.1:45499:127.0.0.1:3080 u@h",
                Some(true),
                r
            ),
            None,
            "parent alive: not an orphan"
        );
        assert_eq!(
            is_our_orphan_forwarder(
                "ssh -N -T -L 127.0.0.1:22:127.0.0.1:3080 u@h",
                Some(false),
                r
            ),
            None,
            "port outside our range"
        );
        assert_eq!(
            is_our_orphan_forwarder("ssh user@host", Some(false), r),
            None,
            "not a forwarder"
        );
        assert_eq!(
            is_our_orphan_forwarder("codex app-server proxy", Some(false), r),
            None,
            "not ssh"
        );
    }

    #[test]
    fn quoted_argv0_from_a_real_client_spawn_still_matches() {
        let r = (40000, 59999);
        // Rust's Windows make_command_line always quotes argv[0], so the
        // command line of a tunnel the client itself spawned starts with
        // `"ssh"`; the options mirror policy::ssh_args output verbatim.
        let quoted = concat!(
            "\"ssh\" -N -T -o BatchMode=yes -o StrictHostKeyChecking=yes ",
            "-o ExitOnForwardFailure=yes -o ConnectTimeout=8 ",
            "-o ServerAliveInterval=15 -o ServerAliveCountMax=3 ",
            "-L 127.0.0.1:45499:127.0.0.1:3080 zhangchengjie@192.168.110.226"
        );
        assert_eq!(
            is_our_orphan_forwarder(quoted, Some(false), r),
            Some(45499),
            "quoted argv[0] is how the client really spawns ssh on Windows"
        );
        assert_eq!(
            is_our_orphan_forwarder(quoted, Some(true), r),
            None,
            "quoted form with a live parent is not an orphan"
        );
        assert_eq!(
            is_our_orphan_forwarder(
                "\"scp\" -L 127.0.0.1:45499:127.0.0.1:3080 u@h",
                Some(false),
                r
            ),
            None,
            "quote stripping must not loosen the executable check"
        );
    }

    #[test]
    fn unknown_parent_liveness_never_reaches_the_killer() {
        let r = (40000, 59999);
        let forwarder = "ssh -N -T -o BatchMode=yes -L 127.0.0.1:45499:127.0.0.1:3080 u@h";
        // 探测结果未知：即使命令行完全匹配也不是孤儿。
        assert_eq!(
            is_our_orphan_forwarder(forwarder, None, r),
            None,
            "unknown liveness is not a confirmed-dead parent"
        );
        assert_eq!(liveness("yes"), Some(true));
        assert_eq!(liveness("no"), Some(false));
        assert_eq!(liveness("unknown"), None, "probe error must not read as dead");
        assert_eq!(liveness(""), None);
        assert_eq!(liveness("YES"), None, "only the exact probe states are known");
        assert_eq!(
            orphan_pids(
                true,
                "{\"ProcessId\":100,\"ParentProcessId\":7,\"ParentAlive\":\"unknown\",\"CommandLine\":\"ssh -N -T -L 127.0.0.1:45499:127.0.0.1:3080 u@h\"}",
                r
            ),
            Vec::<u32>::new(),
            "a record whose probe failed must be skipped, not killed"
        );
    }

    #[test]
    fn a_failed_enumeration_is_discarded_whole() {
        let r = (40000, 59999);
        // 非零退出：哪怕 stdout 里已有看似完整的 JSON 行，也一行都不算数。
        let output = "{\"ProcessId\":100,\"ParentProcessId\":7,\"ParentAlive\":\"no\",\"CommandLine\":\"ssh -N -T -L 127.0.0.1:45499:127.0.0.1:3080 u@h\"}";
        assert_eq!(orphan_pids(false, output, r), Vec::<u32>::new());
        assert_eq!(orphan_pids(false, "", r), Vec::<u32>::new());
    }

    #[test]
    fn only_confirmed_dead_orphans_make_the_kill_list() {
        let r = (40000, 59999);
        let output = concat!(
            "{\"ProcessId\":100,\"ParentProcessId\":7,\"ParentAlive\":\"no\",\"CommandLine\":\"ssh -N -T -o BatchMode=yes -L 127.0.0.1:45499:127.0.0.1:3080 u@h\"}\n",
            "{\"ProcessId\":101,\"ParentProcessId\":7,\"ParentAlive\":\"yes\",\"CommandLine\":\"ssh -N -T -L 127.0.0.1:45499:127.0.0.1:3080 u@h\"}\n",
            "{\"ProcessId\":102,\"ParentProcessId\":7,\"ParentAlive\":\"unknown\",\"CommandLine\":\"ssh -N -T -L 127.0.0.1:45450:127.0.0.1:3080 u@h\"}\n",
            "{\"ProcessId\":103,\"ParentProcessId\":7,\"ParentAlive\":\"no\",\"CommandLine\":\"ssh -N -T -L 127.0.0.1:22:127.0.0.1:3080 u@h\"}\n",
            "not json at all\n"
        );
        assert_eq!(orphan_pids(true, output, r), vec![100]);
    }
}

/// 每节点转发端口的分配段：`policy::local_port` 是 `40000 + hash % 20000`。
#[cfg(windows)]
const FORWARD_PORT_RANGE: (u16, u16) = (40000, 59999);

/// 枚举脚本：每个 `ssh.exe` 输出一行压缩 JSON（`ProcessId`、
/// `ParentProcessId`、`ParentAlive`、`CommandLine`）。父进程存活用
/// `Get-Process -Id` 三态探测，**只有** `NoProcessFoundForGivenId` 这个
/// 错误 id 才算确认已死：`ProcessCommandException` 这个异常类是
/// Get-Process 一整族错误（含对存活进程的 PermissionDenied，例如
/// `CouldnotEnumerateModules`）的公共包装，凭异常类分类会把活父进程
/// 误判成死；凭 `FullyQualifiedErrorId` 精确到「找不到」这一个错误。
/// 任何其他结果（别的错误 id、别的异常、拒绝访问）一律 `unknown`，
/// 调用方按未知处理、绝不当成死。不假设父 pid 为 0 就代表已死。
/// 脚本只用单引号，经 `Command` 传参不会被二次转义破坏。
#[cfg(windows)]
const ENUMERATE_SCRIPT: &str = "Get-CimInstance Win32_Process -Filter 'Name=''ssh.exe''' | ForEach-Object { $pp = $_.ParentProcessId; try { $null = Get-Process -Id $pp -ErrorAction Stop; $alive = 'yes' } catch [Microsoft.PowerShell.Commands.ProcessCommandException] { if ($_.FullyQualifiedErrorId -like 'NoProcessFoundForGivenId*') { $alive = 'no' } else { $alive = 'unknown' } } catch { $alive = 'unknown' }; [PSCustomObject]@{ ProcessId = $_.ProcessId; ParentProcessId = $pp; ParentAlive = $alive; CommandLine = $_.CommandLine } | ConvertTo-Json -Compress }";

/// 结束遗留的孤儿转发并返回杀掉的进程数。
///
/// 清理绝不能挡住启动：PowerShell 不可用、查询失败（非零退出）、
/// 输出无法解析或超时一律返回 0，只有 `taskkill /PID <pid> /F`
/// 成功才计数。两个子进程都经过 `quiet_console`，不弹黑窗。
#[cfg(windows)]
pub fn cleanup_orphan_forwarders() -> usize {
    let Some((exit_ok, output)) = enumerate_forwarders() else {
        return 0;
    };
    orphan_pids(exit_ok, &output, FORWARD_PORT_RANGE)
        .into_iter()
        .filter(|pid| kill_forwarder(*pid))
        .count()
}

/// 跑枚举脚本并取回（退出是否成功, stdout）；spawn 失败或超过时限
/// 返回 `None`。非零退出的输出照样带回，由 `orphan_pids` 整体丢弃。
#[cfg(windows)]
fn enumerate_forwarders() -> Option<(bool, String)> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", ENUMERATE_SCRIPT])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::quiet_console(&mut command);
    let mut child = command.spawn().ok()?;
    // WMI 偶发卡住时到点放弃，避免清理挡住启动；枚举输出很小，
    // 不会撑爆管道，真撑爆也会在这里超时退出。
    let deadline = Instant::now() + Duration::from_secs(10);
    let exit_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut output = String::new();
    child.stdout.take()?.read_to_string(&mut output).ok()?;
    Some((exit_ok, output))
}

/// `taskkill /PID <pid> /F`，返回是否真的结束了一个进程。
#[cfg(windows)]
fn kill_forwarder(pid: u32) -> bool {
    use std::process::{Command, Stdio};

    let mut command = Command::new("taskkill");
    command
        .arg("/PID")
        .arg(pid.to_string())
        .arg("/F")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::quiet_console(&mut command);
    command
        .output()
        .is_ok_and(|result| result.status.success())
}

/// 托盘唤回主窗口：先 `unminimize` 再走共享的 `reveal`。
///
/// `apply_visibility`（`tabs::reveal` 的落点）只 `show` + `set_focus`；
/// 从最小化状态出发，Tao 拒绝 `set_focus`、`show` 也不会还原最小化，
/// 托盘点击就「什么都没发生」。托盘的两个入口（左键单击与「显示窗口」
/// 菜单项）都走这里，先清掉最小化状态再唤回。macOS 没有 Windows 式
/// 托盘（Dock 负责唤回），不经过此路径，行为不变。
#[cfg(windows)]
fn reveal_from_tray(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_window("main") {
        let _ = window.unminimize();
    }
    super::tabs::reveal(app);
}

/// 建系统托盘：图标用应用默认图标，菜单「显示窗口」「退出」，左键单击
/// 唤回主窗口（`reveal`），右键弹菜单。托盘由 Tauri 的资源表持有，
/// `build` 返回的句柄可以直接丢弃。
#[cfg(windows)]
pub fn install(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let show = MenuItem::with_id(app, "show", "显示窗口", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, Some("CmdOrCtrl+Q"))?;
    let menu = Menu::with_items(app, &[&show, &separator, &quit])?;

    TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().cloned().ok_or("应用图标不可用")?)
        .menu(&menu)
        // 左键单击留给「唤回窗口」，菜单只由右键弹出。
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => reveal_from_tray(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                reveal_from_tray(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}
