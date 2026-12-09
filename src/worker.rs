//! 后台修正线程（v0.2.2 重写了判定逻辑）：
//!
//! 旧版一读到变化就立刻判定，遇到两类机器会失效：
//! 1）亮度是“渐变”过去的（驱动/EC 在几百毫秒内一格格爬，如 50→52→55→58→60），
//!    每次小步都不是系统步长的整数倍，被误判为“非按键变化”而放行；
//! 2）写入后驱动回报有延迟，旧值被当成新变化。
//! 新版改为“等变化稳定下来再判定”：值停止变化 150ms 后，用总变化量判定；
//! 写入后会读回验证，没生效就换备用通道（dxva2）再写，并把全过程写进日志。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::panel::{open_panels, Panel};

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
    pub current: i32,
    pub device_label: String,
    pub last_event: String,
    pub error: Option<String>,
}

pub enum Command {
    SetBrightness(u32),
    SetConfig(Config),
    Quit,
}

/// 正在进行中的一次外部变化（可能还在渐变）
struct Candidate {
    from: i32,
    latest: i32,
    started_at: Instant,
    last_change_at: Instant,
}

/// 我们刚写入、等它生效的目标
#[derive(Clone, Copy)]
struct Pending {
    target: i32,
    since: Instant,
    tried_fallback: bool,
}

/// 修正完成后的守护期：固件若在 1.2 秒内把值又推回系统值附近，重新写回目标
#[derive(Clone, Copy)]
struct Guard {
    base: i32,
    target: i32,
    expires: Instant,
    attempts: u32,
}

pub fn run(shared: Arc<Mutex<SharedState>>, mut cfg: Config, rx: std::sync::mpsc::Receiver<Command>) {
    crate::log_line(format!(
        "worker 启动：step={} system_step={} poll={}ms",
        cfg.step, cfg.system_step, cfg.poll_ms
    ));

    let panels = match open_panels() {
        Ok(p) => p,
        Err(e) => {
            crate::log_line(format!("打开亮度设备失败：{e}"));
            shared.lock().unwrap().error = Some(e);
            return;
        }
    };
    let (primary, fallbacks) = panels.split_first().unwrap();
    crate::log_line(format!(
        "主通道：{} · {}；备用通道 {} 个",
        primary.backend(),
        primary.name(),
        fallbacks.len()
    ));
    shared.lock().unwrap().device_label = format!("{} · {}", primary.backend(), primary.name());

    let mut stable: i32 = match primary.get() {
        Ok(v) => {
            crate::log_line(format!("初始亮度：{v}"));
            shared.lock().unwrap().current = v as i32;
            v as i32
        }
        Err(e) => {
            crate::log_line(format!("读取初始亮度失败：{e}"));
            shared.lock().unwrap().error = Some(format!("读取亮度失败：{e}"));
            return;
        }
    };

    let mut candidate: Option<Candidate> = None;
    let mut pending: Option<Pending> = None;
    let mut guard: Option<Guard> = None;

    'main: loop {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Command::Quit => break 'main,
                Command::SetConfig(c) => {
                    cfg = c;
                    crate::log_line(format!(
                        "收到新配置：step={} system_step={} enabled={}",
                        cfg.step, cfg.system_step, cfg.enabled
                    ));
                }
                Command::SetBrightness(v) => {
                    let v = v.min(100);
                    match primary.set(v) {
                        Ok(()) => {
                            crate::log_line(format!("界面滑杆设置亮度为 {v}"));
                            pending = Some(Pending { target: v as i32, since: Instant::now(), tried_fallback: true });
                            candidate = None;
                        }
                        Err(e) => crate::log_line(format!("界面滑杆设置失败：{e}")),
                    }
                    shared.lock().unwrap().current = v as i32;
                }
            }
        }

        std::thread::sleep(Duration::from_millis(cfg.poll_ms));

        let cur = match primary.get() {
            Ok(v) => v as i32,
            Err(_) => continue,
        };
        shared.lock().unwrap().current = cur;
        let now = Instant::now();

        // ---- 我们写入的值：等生效 / 验证 ----
        if let Some(p) = pending {
            if cur == p.target {
                stable = cur;
                pending = None;
                continue;
            }
            if p.since.elapsed() < Duration::from_millis(500) {
                continue; // 宽限期
            }
            // 500ms 还没生效：先换备用通道写一次
            if !p.tried_fallback && !fallbacks.is_empty() {
                let target = p.target;
                let mut ok = false;
                for f in fallbacks {
                    if f.set(target as u32).is_ok() {
                        crate::log_line(format!("主通道写入未生效，改用备用通道 {} 写入 {target}", f.backend()));
                        ok = true;
                        break;
                    }
                }
                pending = Some(Pending { target, since: Instant::now(), tried_fallback: true });
                if ok {
                    continue;
                }
            }
            // 备用也无效：如实记录（多半是固件只接受离散档位，如只能 0/10/20…，
            // 或驱动拒绝外部写入），界面和日志都能看到
            let target = p.target;
            crate::log_line(format!(
                "写入 {target} 未生效：500ms 后读回仍是 {cur}（可能固件只支持离散亮度档位）"
            ));
            shared.lock().unwrap().last_event =
                format!("修正未生效：想写 {target}%，读回仍是 {cur}%（详见日志）");
            stable = cur;
            pending = None;
            continue;
        }

        // ---- 守护期：固件把值推回去就再写一次 ----
        if let Some(g) = guard {
            if now > g.expires {
                guard = None;
            } else if cur != g.target && candidate.is_none() {
                let delta = cur - g.base;
                if cfg.system_step > 0 && delta % cfg.system_step == 0 && delta != 0 && g.attempts < 3 {
                    crate::log_line(format!("守护期发现值被推回 {cur}，重新写回 {}", g.target));
                    if primary.set(g.target as u32).is_ok() {
                        pending = Some(Pending { target: g.target, since: Instant::now(), tried_fallback: false });
                        guard = Some(Guard { attempts: g.attempts + 1, ..g });
                        continue;
                    }
                }
            }
        }

        // ---- 外部变化：先攒着，等稳定 ----
        match &mut candidate {
            None => {
                if cur != stable {
                    candidate = Some(Candidate {
                        from: stable,
                        latest: cur,
                        started_at: now,
                        last_change_at: now,
                    });
                }
            }
            Some(c) => {
                if cur != c.latest {
                    c.latest = cur;
                    c.last_change_at = now;
                }
                let settled = c.last_change_at.elapsed() >= Duration::from_millis(150);
                let too_long = c.started_at.elapsed() >= Duration::from_millis(900);
                if settled || too_long {
                    let from = c.from;
                    let total = c.latest - from;
                    let latest = c.latest;
                    candidate = None;

                    if total == 0 {
                        stable = latest;
                        continue;
                    }
                    if cfg.enabled && cfg.system_step > 0 && total % cfg.system_step == 0 {
                        let presses = total / cfg.system_step;
                        let corrected = (from + presses * cfg.step).clamp(0, 100);
                        if corrected != latest {
                            match primary.set(corrected as u32) {
                                Ok(()) => {
                                    crate::log_line(format!(
                                        "变化 {from} → {latest}（Δ{total}），修正为 {corrected}"
                                    ));
                                    shared.lock().unwrap().last_event =
                                        format!("系统 {from} → {latest}，已修正为 {corrected}");
                                    pending = Some(Pending {
                                        target: corrected,
                                        since: Instant::now(),
                                        tried_fallback: false,
                                    });
                                    guard = Some(Guard {
                                        base: from,
                                        target: corrected,
                                        expires: Instant::now() + Duration::from_millis(1200),
                                        attempts: 0,
                                    });
                                    stable = corrected;
                                }
                                Err(e) => {
                                    crate::log_line(format!(
                                        "变化 {from} → {latest}，写入修正值 {corrected} 失败：{e}"
                                    ));
                                    shared.lock().unwrap().last_event =
                                        format!("修正失败：{e}（详见日志）");
                                    stable = latest;
                                }
                            }
                        } else {
                            stable = latest;
                        }
                    } else {
                        crate::log_line(format!(
                            "变化 {from} → {latest}（Δ{total}），不是系统步长 {} 的整数倍，不干预",
                            cfg.system_step
                        ));
                        stable = latest;
                    }
                }
            }
        }
    }

    crate::log_line("worker 退出".into());
}

/// 供 panel 模块的类型引用（保持 trait 对象签名简洁）
#[allow(dead_code)]
type DynPanel = dyn Panel;
