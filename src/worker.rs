//! 后台修正线程：轮询亮度，发现系统步进（默认 ±10 的整数倍）就改写成目标步长（默认 ±1）。
//! 与界面之间通过 SharedState（读状态）和 mpsc 命令通道（写命令）通信，互不阻塞。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::panel::open_panels;

#[derive(Clone, Copy)]
pub struct Config {
    pub step: i32,
    pub system_step: i32,
    pub poll_ms: u64,
    pub enabled: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { step: 1, system_step: 10, poll_ms: 60, enabled: true }
    }
}

#[derive(Default)]
pub struct SharedState {
    /// 当前亮度，-1 表示还没读到
    pub current: i32,
    /// 设备说明，如 "WMI · DISPLAY\...."
    pub device_label: String,
    /// 最近一次修正的说明文字
    pub last_event: String,
    /// 启动/运行错误（界面会显示出来，不再静默退出）
    pub error: Option<String>,
}

pub enum Command {
    /// 界面滑杆手动设置亮度
    SetBrightness(u32),
    /// 界面改了参数
    SetConfig(Config),
    Quit,
}

struct DevState {
    last: i32,
    pending: Option<(i32, Instant)>,
}

pub fn run(shared: Arc<Mutex<SharedState>>, mut cfg: Config, rx: std::sync::mpsc::Receiver<Command>) {
    let panels = match open_panels() {
        Ok(p) => p,
        Err(e) => {
            shared.lock().unwrap().error = Some(e);
            return;
        }
    };

    {
        let mut st = shared.lock().unwrap();
        if let Some(first) = panels.first() {
            st.device_label = format!("{} · {}", first.backend(), first.name());
        }
    }

    let mut states: Vec<DevState> = Vec::new();
    for p in &panels {
        match p.get() {
            Ok(v) => states.push(DevState { last: v as i32, pending: None }),
            Err(e) => {
                shared.lock().unwrap().error = Some(format!("读取亮度失败：{e}"));
                return;
            }
        }
    }
    if let Some(first) = states.first() {
        shared.lock().unwrap().current = first.last;
    }

    'main: loop {
        // 处理界面命令（非阻塞）
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Command::Quit => break 'main,
                Command::SetConfig(c) => cfg = c,
                Command::SetBrightness(v) => {
                    for (p, st) in panels.iter().zip(states.iter_mut()) {
                        if p.set(v).is_ok() {
                            st.last = v as i32;
                            st.pending = Some((v as i32, Instant::now()));
                        }
                    }
                    shared.lock().unwrap().current = v as i32;
                }
            }
        }

        std::thread::sleep(Duration::from_millis(cfg.poll_ms));

        for (idx, (p, st)) in panels.iter().zip(states.iter_mut()).enumerate() {
            let cur = match p.get() {
                Ok(v) => v as i32,
                Err(_) => continue,
            };
            if idx == 0 {
                shared.lock().unwrap().current = cur;
            }

            if let Some((target, _)) = st.pending {
                if cur == target {
                    st.pending = None;
                    st.last = cur;
                    continue;
                }
            }
            if let Some((_, since)) = st.pending {
                if since.elapsed() < Duration::from_millis(400) {
                    continue; // 驱动回报延迟，宽限期内忽略旧值
                }
                st.pending = None;
                st.last = cur;
                continue;
            }

            if cur == st.last {
                continue;
            }

            let delta = cur - st.last;
            if cfg.enabled && cfg.system_step > 0 && delta % cfg.system_step == 0 {
                let presses = delta / cfg.system_step;
                let corrected = (st.last + presses * cfg.step).clamp(0, 100);
                if corrected != cur && p.set(corrected as u32).is_ok() {
                    shared.lock().unwrap().last_event =
                        format!("系统 {} → {}，已修正为 {}", st.last, cur, corrected);
                    st.pending = Some((corrected, Instant::now()));
                    st.last = corrected;
                    if idx == 0 {
                        shared.lock().unwrap().current = corrected;
                    }
                } else {
                    st.last = cur;
                }
            } else {
                // 不是系统步长引起的变化（拖滑杆、自适应亮度等），不干预
                st.last = cur;
            }
        }
    }
}
