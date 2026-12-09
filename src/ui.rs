//! Win32 图形界面（用 windows 库直接写，不引入 GUI 框架，保证单 exe、体积小）：
//! 主窗口显示当前亮度、滑杆、步长设置、自启开关；关窗最小化到托盘继续后台修正，
//! 托盘右键可打开界面或彻底退出。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT, HFONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, ICC_BAR_CLASSES, INITCOMMONCONTROLSEX, TB_ENDTRACK,
    TB_THUMBPOSITION, TB_THUMBTRACK, TBM_SETPOS, TBM_SETRANGE,
};

/// windows 0.61 的绑定里漏了 TBM_GETPOS，其值就是 WM_USER + 0
const TBM_GETPOS: u32 = 1024;
use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, NIF_ICON, NIF_MESSAGE, NIF_TIP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::worker::{Command, Config, SharedState};

const WM_TRAY: u32 = WM_APP + 2;

const ID_SLIDER: usize = 1001;
const ID_CHK_AUTOSTART: usize = 1002;
const ID_CHK_ENABLE: usize = 1003;
const ID_EDIT_STEP: usize = 1004;
const ID_EDIT_SYS_STEP: usize = 1005;
const ID_BTN_APPLY: usize = 1006;
const ID_LBL_DEVICE: usize = 1007;
const ID_LBL_CURRENT: usize = 1008;
const ID_LBL_EVENT: usize = 1009;
const ID_LBL_ERROR: usize = 1010;
const ID_TRAY_OPEN: usize = 2001;
const ID_TRAY_EXIT: usize = 2002;

static SHARED: OnceLock<Arc<Mutex<SharedState>>> = OnceLock::new();
static CMD_TX: OnceLock<Mutex<std::sync::mpsc::Sender<Command>>> = OnceLock::new();
static INIT_CFG: OnceLock<Config> = OnceLock::new();
static QUITTING: AtomicBool = AtomicBool::new(false);
static DRAGGING: AtomicBool = AtomicBool::new(false);

static H_DEVICE: AtomicUsize = AtomicUsize::new(0);
static H_CURRENT: AtomicUsize = AtomicUsize::new(0);
static H_EVENT: AtomicUsize = AtomicUsize::new(0);
static H_ERROR: AtomicUsize = AtomicUsize::new(0);
static H_SLIDER: AtomicUsize = AtomicUsize::new(0);
static H_MAIN: AtomicUsize = AtomicUsize::new(0);

fn hwnd_of(v: usize) -> HWND {
    HWND(v as *mut core::ffi::c_void)
}
fn store(slot: &AtomicUsize, h: HWND) {
    slot.store(h.0 as usize, Ordering::SeqCst);
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
unsafe fn set_text(h: HWND, s: &str) {
    let buf = wide(s);
    let _ = SetWindowTextW(h, PCWSTR(buf.as_ptr()));
}
unsafe fn get_text(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = GetWindowTextW(h, &mut buf);
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}
fn send_cmd(cmd: Command) {
    if let Some(tx) = CMD_TX.get() {
        let _ = tx.lock().unwrap().send(cmd);
    }
}
fn current_cfg_from_ui() -> Config {
    let base = *INIT_CFG.get().unwrap_or(&Config::default());
    unsafe {
        let main = hwnd_of(H_MAIN.load(Ordering::SeqCst));
        let step_txt = get_text(GetDlgItem(Some(main), ID_EDIT_STEP as i32).unwrap_or_default());
        let sys_txt = get_text(GetDlgItem(Some(main), ID_EDIT_SYS_STEP as i32).unwrap_or_default());
        let enabled = SendMessageW(
            GetDlgItem(Some(main), ID_CHK_ENABLE as i32).unwrap_or_default(),
            BM_GETCHECK,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
        .0 as u32
            == BST_CHECKED.0;
        Config {
            step: step_txt.parse().unwrap_or(base.step).clamp(1, 50),
            system_step: sys_txt.parse().unwrap_or(base.system_step).clamp(1, 50),
            enabled,
            ..base
        }
    }
}

pub fn run(start_hidden: bool, shared: Arc<Mutex<SharedState>>, tx: std::sync::mpsc::Sender<Command>, cfg: Config) {
    let _ = SHARED.set(shared);
    let _ = CMD_TX.set(Mutex::new(tx));
    let _ = INIT_CFG.set(cfg);

    unsafe {
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        });
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("BrightnessStep1Window");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title = wide(&format!("亮度步长1 v{} — 每次只调 1", env!("CARGO_PKG_VERSION")));
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            470,
            380,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .unwrap_or_default();
        store(&H_MAIN, hwnd);

        if !start_hidden {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn add_control(parent: HWND, class: PCWSTR, text: &str, style: WINDOW_STYLE, x: i32, y: i32, wdt: i32, hgt: i32, id: usize) -> HWND {
    let hinstance = GetModuleHandleW(None).unwrap_or_default();
    let h = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        class,
        PCWSTR(wide(text).as_ptr()),
        style | WS_CHILD | WS_VISIBLE,
        x,
        y,
        wdt,
        hgt,
        Some(parent),
        Some(HMENU(id as *mut core::ffi::c_void)),
        Some(hinstance.into()),
        None,
    )
    .unwrap_or_default();
    let font = HFONT(GetStockObject(DEFAULT_GUI_FONT).0);
    SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
    h
}

unsafe fn tray_add(hwnd: HWND) {
    let mut tip = [0u16; 128];
    for (i, u) in "亮度步长1 — 运行中".encode_utf16().enumerate() {
        if i < 127 {
            tip[i] = u;
        }
    }
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        szTip: tip,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_ADD, &data);
}

unsafe fn tray_remove(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &data);
}

unsafe fn show_main(hwnd: HWND) {
    let _ = ShowWindow(hwnd, SW_RESTORE);
    let _ = SetForegroundWindow(hwnd);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            store(&H_DEVICE, add_control(hwnd, w!("STATIC"), "正在连接亮度设备…", WS_CHILD, 16, 12, 420, 20, ID_LBL_DEVICE));
            store(&H_CURRENT, add_control(hwnd, w!("STATIC"), "当前亮度：--%", WS_CHILD, 16, 38, 420, 24, ID_LBL_CURRENT));
            store(&H_SLIDER, add_control(hwnd, w!("msctls_trackbar32"), "", WS_CHILD, 16, 68, 420, 32, ID_SLIDER));
            let slider = hwnd_of(H_SLIDER.load(Ordering::SeqCst));
            SendMessageW(slider, TBM_SETRANGE, Some(WPARAM(1)), Some(LPARAM(((100) << 16 | 0) as isize)));
            store(&H_EVENT, add_control(hwnd, w!("STATIC"), "", WS_CHILD, 16, 104, 420, 20, ID_LBL_EVENT));

            let cfg = *INIT_CFG.get().unwrap_or(&Config::default());
            let chk_enable = add_control(hwnd, w!("BUTTON"), "启用步长修正（把每次 ±10 改成 ±1）", WINDOW_STYLE(BS_AUTOCHECKBOX as u32), 16, 132, 420, 22, ID_CHK_ENABLE);
            if cfg.enabled {
                SendMessageW(chk_enable, BM_SETCHECK, Some(WPARAM(BST_CHECKED.0 as usize)), Some(LPARAM(0)));
            }
            add_control(hwnd, w!("STATIC"), "系统步长", WS_CHILD, 16, 164, 64, 22, 0);
            add_control(hwnd, w!("EDIT"), &cfg.system_step.to_string(), WINDOW_STYLE(WS_BORDER.0 | ES_NUMBER as u32), 84, 162, 52, 24, ID_EDIT_SYS_STEP);
            add_control(hwnd, w!("STATIC"), "目标步长", WS_CHILD, 152, 164, 64, 22, 0);
            add_control(hwnd, w!("EDIT"), &cfg.step.to_string(), WINDOW_STYLE(WS_BORDER.0 | ES_NUMBER as u32), 220, 162, 52, 24, ID_EDIT_STEP);
            add_control(hwnd, w!("BUTTON"), "应用设置", WS_CHILD, 292, 160, 90, 28, ID_BTN_APPLY);

            let chk_auto = add_control(hwnd, w!("BUTTON"), "开机自启（登录后自动后台运行）", WINDOW_STYLE(BS_AUTOCHECKBOX as u32), 16, 200, 420, 22, ID_CHK_AUTOSTART);
            if matches!(crate::autostart_get(), Ok(Some(_))) {
                SendMessageW(chk_auto, BM_SETCHECK, Some(WPARAM(BST_CHECKED.0 as usize)), Some(LPARAM(0)));
            }
            add_control(hwnd, w!("STATIC"), "提示：关闭窗口会最小化到托盘继续运行；托盘图标右键可以退出。", WS_CHILD, 16, 232, 420, 36, 0);
            store(&H_ERROR, add_control(hwnd, w!("STATIC"), "", WS_CHILD, 16, 272, 420, 52, ID_LBL_ERROR));

            tray_add(hwnd);
            let _ = SetTimer(Some(hwnd), 1, 400, None);
            LRESULT(0)
        }
        WM_TIMER => {
            refresh_ui();
            LRESULT(0)
        }
        WM_HSCROLL => {
            let code = (wparam.0 & 0xffff) as u32;
            if code == TB_THUMBTRACK {
                DRAGGING.store(true, Ordering::SeqCst);
            }
            if code == TB_ENDTRACK || code == TB_THUMBPOSITION {
                DRAGGING.store(false, Ordering::SeqCst);
                let slider = hwnd_of(H_SLIDER.load(Ordering::SeqCst));
                let pos = SendMessageW(slider, TBM_GETPOS, Some(WPARAM(0)), Some(LPARAM(0))).0 as u32;
                send_cmd(Command::SetBrightness(pos));
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xffff;
            match id {
                ID_BTN_APPLY | ID_CHK_ENABLE => {
                    send_cmd(Command::SetConfig(current_cfg_from_ui()));
                }
                ID_CHK_AUTOSTART => {
                    let chk = GetDlgItem(Some(hwnd), ID_CHK_AUTOSTART as i32).unwrap_or_default();
                    let checked = SendMessageW(chk, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))).0 as u32 == BST_CHECKED.0;
                    if let Err(e) = crate::autostart_set(checked) {
                        set_text(hwnd_of(H_ERROR.load(Ordering::SeqCst)), &format!("设置自启失败：{e}"));
                    }
                }
                ID_TRAY_OPEN => show_main(hwnd),
                ID_TRAY_EXIT => {
                    QUITTING.store(true, Ordering::SeqCst);
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let event = lparam.0 as u32;
            if event == WM_LBUTTONDBLCLK {
                show_main(hwnd);
            } else if event == WM_RBUTTONUP {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let menu = CreatePopupMenu().unwrap_or_default();
                let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_OPEN, w!("打开主界面"));
                let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_EXIT, w!("退出"));
                let _ = SetForegroundWindow(hwnd);
                let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None);
                let _ = DestroyMenu(menu);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if QUITTING.load(Ordering::SeqCst) {
                let _ = DestroyWindow(hwnd);
            } else {
                let _ = ShowWindow(hwnd, SW_HIDE); // 关窗 = 去托盘继续运行
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            tray_remove(hwnd);
            send_cmd(Command::Quit);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn refresh_ui() {
    let Some(shared) = SHARED.get() else { return };
    let (current, device, event, error) = {
        let st = shared.lock().unwrap();
        (st.current, st.device_label.clone(), st.last_event.clone(), st.error.clone())
    };
    if !device.is_empty() {
        set_text(hwnd_of(H_DEVICE.load(Ordering::SeqCst)), &format!("设备：{device}"));
    }
    if current >= 0 {
        set_text(hwnd_of(H_CURRENT.load(Ordering::SeqCst)), &format!("当前亮度：{current}%"));
        if !DRAGGING.load(Ordering::SeqCst) {
            let slider = hwnd_of(H_SLIDER.load(Ordering::SeqCst));
            SendMessageW(slider, TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(current as isize)));
        }
    }
    if !event.is_empty() {
        set_text(hwnd_of(H_EVENT.load(Ordering::SeqCst)), &format!("最近修正：{event}"));
    }
    if let Some(e) = error {
        set_text(hwnd_of(H_ERROR.load(Ordering::SeqCst)), &format!("⚠ {e}"));
    }
}
