use crate::config::AppConfig;
use crate::monitor::{get_all_monitors, owning_monitor_index, MonitorInfo, MonitorRect};
use crate::window::{get_target_windows, visible_frame, window_process_id, WindowInfo};
use std::cell::RefCell;
use std::sync::Once;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowRect, IsIconic,
    IsWindowVisible, IsZoomed, KillTimer, RegisterClassW, SetTimer, SetWindowPos, TranslateMessage,
    DBT_DEVNODES_CHANGED, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_TIMER, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

const RECOVERY_TIMER: usize = 1;
const DISPLAY_SETTLE_MS: u32 = 500;
const VERIFY_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DisplayEvent {
    Changed,
    Settled,
}

thread_local! {
    static NOTIFY: RefCell<Option<Box<dyn FnMut(DisplayEvent)>>> = RefCell::new(None);
}

fn notify(event: DisplayEvent) {
    NOTIFY.with(|slot| {
        if let Ok(mut handler) = slot.try_borrow_mut() {
            let Some(handler) = handler.as_mut() else {
                return;
            };
            handler(event);
        }
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DISPLAYCHANGE
        || msg == WM_DEVICECHANGE && wparam.0 == DBT_DEVNODES_CHANGED as usize
    {
        // 同じIDのタイマーを更新し、Windowsの配置変更が落ち着いてから判断する。
        if SetTimer(hwnd, RECOVERY_TIMER, DISPLAY_SETTLE_MS, None) == 0 {
            tracing::warn!("画面変更後のウィンドウ回収タイマーを作成できません");
        }
        if msg == WM_DISPLAYCHANGE {
            notify(DisplayEvent::Changed);
        }
    } else if msg == WM_TIMER
        && wparam.0 == RECOVERY_TIMER
        && KillTimer(hwnd, RECOVERY_TIMER).is_ok()
    {
        notify(DisplayEvent::Settled);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn start_hotplug_listener(app_handle: AppHandle) {
    static START: Once = Once::new();
    START.call_once(move || {
        std::thread::spawn(move || unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let mut previous = get_all_monitors();
            let mut sequence = 0u64;
            let hwnd = listener_window(move |event| match event {
                DisplayEvent::Changed => {
                    let _ = app_handle.emit("display-changed", ());
                }
                DisplayEvent::Settled => {
                    let current = get_all_monitors();
                    sequence += 1;
                    let operation = format!("{}-{sequence}", std::process::id());
                    log_topology(&operation, &previous, &current);
                    if current.is_empty() {
                        return; // 復帰中の一時的な0画面は前回の構成を失わない。
                    }
                    if current.len() < previous.len() {
                        let config = crate::config::load_config_read_only();
                        let moves = plan_recovery(
                            &operation,
                            &previous,
                            &current,
                            &get_target_windows(),
                            &config,
                            crate::pin::is_pinned,
                            |window| {
                                visible_frame(HWND(window.hwnd))
                                    .unwrap_or_else(|| window.rect.clone())
                            },
                        );
                        tracing::info!(
                            operation,
                            event = "recoveryPlan",
                            candidates = moves.len(),
                            "回収候補を確定"
                        );
                        let pending: Vec<_> = moves
                            .into_iter()
                            .filter_map(|movement| movement.submit(&operation))
                            .collect();
                        if !pending.is_empty() {
                            std::thread::spawn(move || {
                                SetThreadDpiAwarenessContext(
                                    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                                );
                                confirm_moves(&operation, pending, VERIFY_TIMEOUT);
                            });
                        }
                    }
                    if current.len() != previous.len() {
                        let _ = app_handle.emit("display-changed", ());
                    }
                    previous = current;
                }
            });
            if hwnd.0 == 0 {
                tracing::warn!("ディスプレイ変更の通知ウィンドウを作成できません");
                return;
            }
            tracing::info!(event = "recoveryListenerReady", "画面変更の回収ログを開始");
            let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    });
}

fn log_topology(operation: &str, previous: &[MonitorInfo], current: &[MonitorInfo]) {
    let summary = |monitors: &[MonitorInfo]| {
        monitors
            .iter()
            .map(|monitor| {
                (
                    monitor.display_number,
                    monitor.is_primary,
                    monitor.monitor_area.clone(),
                    monitor.work_area.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let decision = if current.is_empty() {
        "noActiveMonitor"
    } else if current.len() < previous.len() {
        "recover"
    } else {
        "noMonitorRemoved"
    };
    tracing::info!(operation, event = "displayTopology", decision, before = ?summary(previous), after = ?summary(current), "画面変更を確認");
}

fn listener_window(notify: impl FnMut(DisplayEvent) + 'static) -> HWND {
    use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
    static REGISTER: Once = Once::new();
    let class_name = windows::core::w!("ChuwitchHotplugClass");
    NOTIFY.with_borrow_mut(|handler| *handler = Some(Box::new(notify)));
    unsafe {
        REGISTER.call_once(|| {
            let _ = RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                lpszClassName: class_name,
                ..Default::default()
            });
        });
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            windows::core::w!("ChuwitchHotplug"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            None,
            None,
        )
    }
}

struct RecoveryMove {
    hwnd: isize,
    observed: MonitorRect,
    destination_monitor: u32,
    x: i32,
    y: i32,
}

struct PendingMove {
    hwnd: isize,
    pid: u32,
    expected: MonitorRect,
}

fn read_rectangle(hwnd: HWND) -> Option<MonitorRect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(rect.into())
}

impl RecoveryMove {
    fn submit(self, operation: &str) -> Option<PendingMove> {
        let hwnd = HWND(self.hwnd);
        let pid = window_process_id(hwnd);
        let actual = read_rectangle(hwnd);
        // 計画の後にWindowsや利用者が窓を移動していたら、その位置を優先する。
        let reason = if pid == 0 || actual.is_none() {
            Some("windowUnavailable")
        } else if unsafe {
            !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool()
        } {
            Some("stateChanged")
        } else if actual.as_ref() != Some(&self.observed) {
            Some("positionChangedBeforeRequest")
        } else {
            None
        };
        if let Some(reason) = reason {
            tracing::info!(operation, event = "recoverySkipped", window = self.hwnd, reason, before = ?self.observed, ?actual, "移動要求を見送り");
            return None;
        }
        let result = unsafe {
            SetWindowPos(
                hwnd,
                HWND::default(),
                self.x,
                self.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            )
        };
        let (width, height) = self.observed.size();
        let expected = MonitorRect {
            left: self.x,
            top: self.y,
            right: self.x + width,
            bottom: self.y + height,
        };
        if let Err(error) = result {
            tracing::warn!(operation, event = "recoveryRequestFailed", window = self.hwnd, destination_monitor = self.destination_monitor, before = ?self.observed, ?expected, %error, "移動要求に失敗");
            return None;
        }
        tracing::info!(operation, event = "recoveryRequested", window = self.hwnd, destination_monitor = self.destination_monitor, before = ?self.observed, ?expected, "移動要求を受付");
        Some(PendingMove {
            hwnd: self.hwnd,
            pid,
            expected,
        })
    }
}

fn confirm_moves(operation: &str, mut pending: Vec<PendingMove>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while !pending.is_empty() {
        let expired = Instant::now() >= deadline;
        pending.retain(|movement| {
            let hwnd = HWND(movement.hwnd);
            let same_window = window_process_id(hwnd) == movement.pid;
            let actual = same_window.then(|| read_rectangle(hwnd)).flatten();
            if actual.as_ref() == Some(&movement.expected) {
                tracing::info!(operation, event = "recoveryConfirmed", window = movement.hwnd, ?actual, "移動後の座標を確認");
            } else if !same_window || expired {
                let reason = if !same_window { "windowClosedOrReplaced" } else if actual.is_none() { "positionUnavailable" } else { "placementDiffers" };
                tracing::warn!(operation, event = "recoveryUnconfirmed", window = movement.hwnd, reason, expected = ?movement.expected, ?actual, "予定した移動を確認できません");
            } else {
                return true;
            }
            false
        });
        if !pending.is_empty() {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

fn plan_recovery(
    operation: &str,
    previous: &[MonitorInfo],
    current: &[MonitorInfo],
    windows: &[WindowInfo],
    config: &AppConfig,
    pinned: impl Fn(isize) -> bool,
    frame: impl Fn(&WindowInfo) -> MonitorRect,
) -> Vec<RecoveryMove> {
    if current.is_empty() || current.len() >= previous.len() {
        return Vec::new();
    }
    let destination = current
        .iter()
        .find(|monitor| config.primary_monitor_id.as_ref() == Some(&monitor.name))
        .or_else(|| current.iter().find(|monitor| monitor.is_primary))
        .unwrap_or(&current[0]);
    let dest = &destination.work_area;
    let rules = crate::rule::parse_rules(&config.exclusion_rules);
    windows.iter().filter_map(|window| {
        let skip = |reason: &str| {
            tracing::info!(operation, event = "recoverySkipped", window = window.hwnd, reason, before = ?window.rect, "回収対象外");
            None
        };
        if window.is_minimized { return skip("minimized"); }
        if window.is_maximized { return skip("maximized"); }
        if window.is_fullscreen { return skip("fullscreen"); }
        if pinned(window.hwnd) { return skip("pinned"); }
        if crate::rule::is_excluded(window, &rules) { return skip("excludedRule"); }
        let frame = frame(window);
        if owning_monitor_index(&frame, current).is_some() {
            return skip("visibleOnCurrentMonitor");
        }
        let Some(source) = owning_monitor_index(&frame, previous) else { return skip("outsidePreviousMonitors") };
        let source = &previous[source].work_area;
        let (width, height) = frame.size();
        let left = (dest.left + (frame.left - source.left)).clamp(dest.left, (dest.right - width).max(dest.left));
        let top = (dest.top + (frame.top - source.top)).clamp(dest.top, (dest.bottom - height).max(dest.top));
        Some(RecoveryMove {
            hwnd: window.hwnd,
            observed: window.rect.clone(),
            destination_monitor: destination.display_number,
            x: window.rect.left + (left - frame.left),
            y: window.rect.top + (top - frame.top),
        })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{monitor_1920, rect, test_window, WindowBuilder};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, PeekMessageW, SendMessageW, ShowWindow, MSG, PM_REMOVE, SW_SHOWNOACTIVATE,
        WM_NULL, WS_CAPTION, WS_SYSMENU,
    };

    #[test]
    fn display_change_message_notifies_the_application_without_changing_monitors() {
        let count = Arc::new(AtomicUsize::new(0));
        let listener_count = count.clone();
        let hwnd = listener_window(move |event| {
            if event == DisplayEvent::Changed {
                listener_count.fetch_add(1, Ordering::Relaxed);
            }
        });
        assert_ne!(hwnd.0, 0);
        unsafe { SendMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0)) };
        assert_eq!(count.load(Ordering::Relaxed), 0);
        unsafe { SendMessageW(hwnd, WM_DISPLAYCHANGE, WPARAM(32), LPARAM(0)) };
        unsafe { DestroyWindow(hwnd) }.unwrap();
        NOTIFY.with_borrow_mut(Option::take);
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn display_change_burst_triggers_only_one_recovery() {
        let settled = Arc::new(AtomicUsize::new(0));
        let receiver = settled.clone();
        let hwnd = listener_window(move |event| {
            if event == DisplayEvent::Settled {
                receiver.fetch_add(1, Ordering::Relaxed);
            }
        });
        assert_ne!(hwnd.0, 0);
        unsafe {
            SendMessageW(hwnd, WM_DISPLAYCHANGE, WPARAM(32), LPARAM(0));
            SendMessageW(
                hwnd,
                WM_DEVICECHANGE,
                WPARAM(DBT_DEVNODES_CHANGED as usize),
                LPARAM(0),
            );
            SendMessageW(hwnd, WM_DISPLAYCHANGE, WPARAM(32), LPARAM(0));
        }
        assert_eq!(settled.load(Ordering::Relaxed), 0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut message = MSG::default();
        while settled.load(Ordering::Relaxed) == 0 && std::time::Instant::now() < deadline {
            unsafe {
                if PeekMessageW(&mut message, hwnd, WM_TIMER, WM_TIMER, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        unsafe {
            SendMessageW(hwnd, WM_TIMER, WPARAM(RECOVERY_TIMER), LPARAM(0));
            DestroyWindow(hwnd).unwrap();
        }
        NOTIFY.with_borrow_mut(Option::take);
        assert_eq!(settled.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn disconnect_recovery_moves_only_stranded_windows_and_preserves_fixed_size() {
        let directory =
            std::env::temp_dir().join(format!("chuwitch-recovery-log-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let (writer, guard) = crate::logger::daily_file_writer(&directory);
        let subscriber = tracing_subscriber::fmt()
            .pretty()
            .with_ansi(false)
            .with_writer(writer)
            .finish();
        let operation = "fixture-dock-1";
        tracing::subscriber::with_default(subscriber, || test_recovery(operation));
        drop(guard);
        let contents = std::fs::read_dir(&directory)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let text = std::fs::read_to_string(&path).unwrap();
                std::fs::remove_file(path).unwrap();
                text
            })
            .collect::<String>();
        std::fs::remove_dir(directory).unwrap();
        for marker in [
            "displayTopology",
            "visibleOnCurrentMonitor",
            "pinned",
            "excludedRule",
            "recoveryRequested",
            "recoveryConfirmed",
            "positionChangedBeforeRequest",
            "recoveryUnconfirmed",
            "placementDiffers",
        ] {
            assert!(
                contents
                    .lines()
                    .any(|line| line.contains(marker) && line.contains(operation)),
                "{marker}"
            );
        }
        println!("{contents}");
    }

    fn test_recovery(operation: &str) {
        let fixture = test_window(WS_CAPTION | WS_SYSMENU, -15800, -15850);
        let already_recovered = test_window(WS_CAPTION | WS_SYSMENU, -15700, -15550);
        for hwnd in [fixture.0, already_recovered.0] {
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        }
        let position = |hwnd| {
            let mut bounds = RECT::default();
            unsafe { GetWindowRect(hwnd, &mut bounds) }.unwrap();
            MonitorRect::from(bounds)
        };
        let mut lost = monitor_1920("lost", -16000);
        lost.display_number = 3;
        lost.monitor_area = rect(-16000, -16000, -14500, -15300);
        lost.work_area = lost.monitor_area.clone();
        let mut primary = monitor_1920("primary", -14000);
        primary.display_number = 1;
        primary.monitor_area = rect(-14000, -15000, -13000, -14300);
        primary.work_area = rect(-14000, -14980, -13000, -14300);
        primary.is_primary = true;
        let mut selected = monitor_1920("selected", -12500);
        selected.display_number = 2;
        selected.monitor_area = rect(-12500, -15000, -11600, -14300);
        selected.work_area = selected.monitor_area.clone();
        selected.is_primary = false;
        let current = [primary.clone(), selected.clone()];
        let previous = [primary, selected, lost];
        let before = position(fixture.0);
        let recovery_snapshot = position(already_recovered.0);
        let windows = vec![
            WindowBuilder::new(fixture.0 .0)
                .rect(before.left, before.top, before.right, before.bottom)
                .build(),
            WindowBuilder::new(already_recovered.0 .0)
                .rect(
                    recovery_snapshot.left,
                    recovery_snapshot.top,
                    recovery_snapshot.right,
                    recovery_snapshot.bottom,
                )
                .build(),
            WindowBuilder::new(1)
                .rect(-14510, -14900, -13999, -14500)
                .build(), // 現役画面に一部表示
            WindowBuilder::new(2)
                .rect(-15800, -15850, -15500, -15650)
                .build(), // ピン留め
            WindowBuilder::new(3)
                .rect(-15800, -15850, -15500, -15650)
                .process("blocked.exe")
                .build(),
            WindowBuilder::new(4)
                .rect(-15800, -15850, -15500, -15650)
                .minimized(true)
                .build(),
            WindowBuilder::new(5)
                .rect(-15800, -15850, -15500, -15650)
                .maximized(true)
                .build(),
            WindowBuilder::new(6)
                .rect(-15800, -15850, -15500, -15650)
                .fullscreen(true)
                .build(),
            WindowBuilder::new(7)
                .rect(-4000, -4000, -3700, -3800)
                .build(), // 以前から画面外
        ];
        let mut config = AppConfig {
            primary_monitor_id: Some("selected".into()),
            exclusion_rules: r#"{"type":"rule","conditions":[{"field":"process_name","operator":"equals","value":"blocked.exe"}]}"#.into(),
            ..AppConfig::default()
        };
        let plan = |old: &[MonitorInfo], new: &[MonitorInfo], config: &AppConfig| {
            plan_recovery(
                operation,
                old,
                new,
                &windows,
                config,
                |hwnd| hwnd == 2,
                |window| window.rect.clone(),
            )
        };
        assert!(plan(&previous, &previous, &config).is_empty());
        assert!(plan(&previous, &[], &config).is_empty());
        log_topology(operation, &previous, &current);
        let moves = plan(&previous, &current, &config);
        assert_eq!(
            moves
                .iter()
                .map(|movement| movement.hwnd)
                .collect::<Vec<_>>(),
            [fixture.0 .0, already_recovered.0 .0]
        );
        let mut moves = moves.into_iter();
        let pending = moves.next().unwrap().submit(operation).unwrap();
        confirm_moves(operation, vec![pending], VERIFY_TIMEOUT);
        let after = position(fixture.0);
        assert_eq!((after.left, after.top), (-12300, -14850));
        assert_eq!(after.size(), before.size());

        // 配置計画の後にWindowsが窓を先に戻した場合は、その結果を保つ。
        unsafe {
            SetWindowPos(
                already_recovered.0,
                HWND::default(),
                -13900,
                -14900,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .unwrap();
        }
        assert!(moves.next().unwrap().submit(operation).is_none());
        assert_eq!(position(already_recovered.0).left, -13900);

        confirm_moves(
            operation,
            vec![PendingMove {
                hwnd: already_recovered.0 .0,
                pid: window_process_id(already_recovered.0),
                expected: recovery_snapshot,
            }],
            Duration::ZERO,
        );
        config.primary_monitor_id = Some("lost".into());
        assert_eq!(plan(&previous, &current, &config)[0].x, -13800);
    }
}
