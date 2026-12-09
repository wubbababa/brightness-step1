//! brightness-step1 — 把 Windows 每次 ±5 的亮度变化强制改成 ±1
//!
//! 双击运行即打开图形界面（关窗最小化到托盘继续运行）。
//! 命令行用法（可选）：
//!   brightness-step1.exe                  打开界面
//!   brightness-step1.exe --background     后台启动（只在托盘）
//!   brightness-step1.exe --autostart-on   开启开机自启
//!   brightness-step1.exe --autostart-off  关闭开机自启
//!   brightness-step1.exe --autostart-status 查看自启状态
//!   brightness-step1.exe --get            打印当前亮度后退出（自检）
//!   brightness-step1.exe --set 50         把亮度设为 50 后退出（自检）
//! 参数：--step 1（目标步长） --system-step 10（系统原始步长） --poll-ms 60

#[cfg(windows)]
mod panel;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod worker;

#[cfg(windows)]
use std::sync::{Arc, Mutex};

#[cfg(windows)]
#[cfg(windows)]
use worker::{Config, SharedState};

const APP_NAME: &str = "BrightnessStep1";

/// 诊断日志：写到 exe 同目录的 brightness-step1.log，记录每次亮度变化、
/// 修正动作和写入验证结果。出问题时把这个文件发回来就能定位。
#[cfg(windows)]
pub(crate) fn log_line(msg: String) {
    use std::io::Write;
    use std::sync::OnceLock;
    static LOG: OnceLock<(Mutex<std::fs::File>, std::time::Instant)> = OnceLock::new();
    let (file, start) = LOG.get_or_init(|| {
        let path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("brightness-step1.log")))
            .unwrap_or_else(|| std::path::PathBuf::from("brightness-step1.log"));
        let f = std::fs::OpenOptions::new().create(true).append(true).open(path)
            .expect("打开日志文件失败");
        (Mutex::new(f), std::time::Instant::now())
    });
    let mut f = file.lock().unwrap();
    let _ = writeln!(f, "[{:>8.2}s] {}", start.elapsed().as_secs_f32(), msg);
    let _ = f.flush();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "brightness-step1 — 把每次亮度变化从 ±10 强制改成 ±1\n\n\
             双击直接运行打开界面。命令行：\n\
             \x20 --background 后台启动（托盘）\n\
             \x20 --autostart-on / --autostart-off / --autostart-status 开机自启管理\n\
             \x20 --get 查看当前亮度，--set 50 设置亮度\n\
             \x20 --step 1 --system-step 10 --poll-ms 60 可调参数"
        );
        return;
    }

    #[cfg(not(windows))]
    {
        eprintln!("本程序只能在 Windows 10/11 上运行。");
        std::process::exit(2);
    }

    #[cfg(windows)]
    {
        if let Err(e) = run_windows(&args) {
            eprintln!("错误：{e}");
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
fn run_windows(args: &[String]) -> Result<(), String> {
    // ---- 一次性命令 ----
    if args.iter().any(|a| a == "--autostart-on") {
        autostart_set(true)?;
        println!("已开启开机自启。");
        return Ok(());
    }
    if args.iter().any(|a| a == "--autostart-off") {
        autostart_set(false)?;
        println!("已关闭开机自启。");
        return Ok(());
    }
    if args.iter().any(|a| a == "--autostart-status") {
        match autostart_get()? {
            Some(cmd) => println!("自启状态：已开启\n启动命令：{cmd}"),
            None => println!("自启状态：未开启"),
        }
        return Ok(());
    }
    if args.iter().any(|a| a == "--get") {
        for p in panel::open_panels()? {
            println!("{}（{}）：{}%", p.name(), p.backend(), p.get()?);
        }
        return Ok(());
    }
    if let Some(pos) = args.iter().position(|a| a == "--set") {
        let value: u32 = args
            .get(pos + 1)
            .and_then(|v| v.parse().ok())
            .ok_or("--set 后面需要一个 0-100 的数字")?;
        for p in panel::open_panels()? {
            p.set(value.min(100))?;
        }
        println!("已把亮度设为 {}%", value.min(100));
        return Ok(());
    }

    // ---- 图形界面模式 ----
    let cfg = Config {
        step: parse_arg(args, "--step").unwrap_or(1),
        system_step: parse_arg(args, "--system-step").unwrap_or(10),
        poll_ms: parse_arg(args, "--poll-ms").unwrap_or(60),
        enabled: true,
    };

    let _mutex = SingleInstance::acquire()?;
    if _mutex.is_none() {
        // 已经在运行：明确弹窗提示，避免用户以为新版没生效——
        // 实际在跑的可能还是托盘里的旧版本
        if !args.iter().any(|a| a == "--background") {
            show_message_box(
                "brightness-step1 已经在运行（在系统托盘里）。\n\n\
                 如果你刚下载的是新版本，请先在托盘图标上右键 → 退出，把旧版关掉，再启动新版。",
            );
        }
        return Ok(());
    }

    log_line(format!("==== brightness-step1 v{} 启动 ====", env!("CARGO_PKG_VERSION")));

    let background = args.iter().any(|a| a == "--background");
    if background || launched_by_double_click() {
        hide_console_window();
    }

    let shared = Arc::new(Mutex::new(SharedState { current: -1, ..Default::default() }));
    let (tx, rx) = std::sync::mpsc::channel();
    let worker_shared = Arc::clone(&shared);
    std::thread::spawn(move || worker::run(worker_shared, cfg, rx));

    ui::run(background, shared, tx, cfg);
    Ok(())
}

#[cfg(windows)]
fn parse_arg<T: std::str::FromStr>(args: &[String], name: &str) -> Option<T> {
    args.iter()
        .position(|a| a == name)
        .and_then(|pos| args.get(pos + 1))
        .and_then(|v| v.parse().ok())
}

// ---------------- 开机自启（当前用户注册表 Run 项，免管理员） ----------------

#[cfg(windows)]
pub(crate) fn autostart_set(enable: bool) -> Result<(), String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
        .map_err(|e| e.to_string())?;

    if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = format!("\"{}\" --background", exe.display());
        key.set_value(APP_NAME, &cmd).map_err(|e| e.to_string())?;
    } else {
        let _ = key.delete_value(APP_NAME);
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn autostart_get() -> Result<Option<String>, String> {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
        .map_err(|e| e.to_string())?;
    match key.get_value::<String, _>(APP_NAME) {
        Ok(v) => Ok(Some(v)),
        Err(_) => Ok(None),
    }
}

// ---------------- 单实例 & 控制台处理 ----------------

#[cfg(windows)]
#[allow(dead_code)]
struct SingleInstance(usize);

#[cfg(windows)]
impl SingleInstance {
    fn acquire() -> Result<Option<Self>, String> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name: Vec<u16> = "Local\\BrightnessStep1_SingleInstance\0".encode_utf16().collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
        if handle.is_null() {
            return Err("创建单实例锁失败".into());
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Ok(None);
        }
        Ok(Some(Self(handle as usize)))
    }
}

#[cfg(windows)]
fn show_message_box(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
    let text_w: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let cap_w: Vec<u16> = "亮度步长1\0".encode_utf16().collect();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text_w.as_ptr(), cap_w.as_ptr(), MB_OK | MB_ICONINFORMATION);
    }
}

/// 双击启动时控制台是为本进程新建的（进程列表只有自己），命令行启动则不止一个。
#[cfg(windows)]
fn launched_by_double_click() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleProcessList;
    let mut pids = [0u32; 4];
    let n = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), 4) };
    n == 1
}

#[cfg(windows)]
fn hide_console_window() {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};

    unsafe {
        let hwnd = GetConsoleWindow();
        if !hwnd.is_null() {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}
