use crate::layout::{compute_layout, Size};
use crate::monitor::{MonitorInfo, MonitorRect};
use crate::window::{get_window_frame, WindowFrame, WindowInfo};
use crate::history::HistoryState;
use tauri::Manager;
use tracing::info;
use std::sync::{Mutex, OnceLock};

/// ポップアップ表示時に記憶する「整列対象モニターの hmonitor」
/// show_arrange_window() の呼び出し時点（まだ arrange ウィンドウが最前面でない状態）で設定する。
static LAST_TARGET_HMONITOR: OnceLock<Mutex<Option<isize>>> = OnceLock::new();

fn last_target_hmonitor_lock() -> &'static Mutex<Option<isize>> {
    LAST_TARGET_HMONITOR.get_or_init(|| Mutex::new(None))
}

/// ポップアップ表示時に呼び出し、対象モニターの hmonitor を記憶させる
pub fn set_target_hmonitor(hmonitor: isize) {
    *last_target_hmonitor_lock().lock().unwrap() = Some(hmonitor);
    info!("[arrange] 対象モニターを記憶: hmonitor={}", hmonitor);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArrangeType {
    Grid,
    Vertical,
    Horizontal,
    Cascade,
}

impl ArrangeType {
    /// 整列方法の名前（"Grid" / "grid" など、大文字小文字は問わない）を解釈する
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "grid" => Some(Self::Grid),
            "vertical" => Some(Self::Vertical),
            "horizontal" => Some(Self::Horizontal),
            "cascade" => Some(Self::Cascade),
            _ => None,
        }
    }
}

/// 実測した最小サイズで配置をやり直す最大回数
const MAX_RELAYOUT: usize = 2;
/// 割り当てたサイズより実際のサイズが大きいとみなす誤差（ピクセル）
const SIZE_TOLERANCE: i32 = 2;

/// 自動整列を実行する
pub fn handle_arrange(app: &tauri::AppHandle, arrange_type: ArrangeType) {
    let stored_hmonitor = last_target_hmonitor_lock().lock().unwrap().take();
    arrange_windows(app, arrange_type, stored_hmonitor);
}

pub fn handle_arrange_on_active_monitor(app: &tauri::AppHandle, arrange_type: ArrangeType) {
    arrange_windows(app, arrange_type, None);
}

fn arrange_windows(app: &tauri::AppHandle, arrange_type: ArrangeType, stored_hmonitor: Option<isize>) {
    info!("Exec [handle_arrange]: type={:?}", arrange_type);
    
    let monitors = crate::monitor::get_all_monitors();
    if monitors.is_empty() {
        info!("[arrange] モニターが0件のため終了");
        return;
    }

    // ポップアップ表示時に記憶した hmonitor を優先して使う。
    // 表示後は GetForegroundWindow() が arrange ウィンドウ自身を返してしまうため、
    // その段階で呼ぶと対象モニターの判定が狂う。
    let active_idx = if let Some(hmon) = stored_hmonitor {
        let idx = monitors.iter().position(|m| m.hmonitor == hmon).unwrap_or(0);
        info!("[arrange] 記憶済みhmonitor={} → monitors[{}]={} を対象に決定",
            hmon, idx, monitors[idx].name);
        idx
    } else {
        let idx = crate::monitor::get_active_monitor_index(&monitors).unwrap_or(0);
        info!("[arrange] 記憶なし: GetForegroundWindow() → monitors[{}]={} を対象に決定",
            idx, monitors[idx].name);
        idx
    };
    let target_monitor = &monitors[active_idx];
    info!("[arrange] 対象モニター: name={} work_area=({},{})–({},{})",
        target_monitor.name,
        target_monitor.work_area.left, target_monitor.work_area.top,
        target_monitor.work_area.right, target_monitor.work_area.bottom);
    
    let config = crate::config::load_config();
    let parsed_rules = crate::rule::parse_rules(&config.exclusion_rules);

    // 1. 全ウィンドウを取得
    let all_windows = crate::window::get_target_windows();
    info!("[arrange] get_target_windows() で取得したウィンドウ数: {}", all_windows.len());
    
    let Some((targets, obstacles)) = plan_arrangement(
        all_windows,
        target_monitor,
        &parsed_rules,
        crate::pin::is_pinned,
    ) else {
        return;
    };

    let history_state = app.state::<HistoryState>();
    apply_arrangement(&history_state, &targets, &obstacles, &target_monitor.work_area, arrange_type);
}

fn plan_arrangement(
    all_windows: Vec<WindowInfo>,
    target_monitor: &MonitorInfo,
    rules: &crate::rule::RuleNode,
    pinned: impl Fn(isize) -> bool,
) -> Option<(Vec<WindowInfo>, Vec<WindowInfo>)> {
    // 2. ターゲットモニター上のウィンドウを「固定（障害物）」と「移動対象」に分ける
    let mut obstacles = Vec::new();
    let mut targets = Vec::new();

    for win in all_windows {
        // ターゲットモニター上にあるか？
        let on_target = is_window_on_monitor(&win, target_monitor);
        if !on_target {
            info!("[arrange]   SKIP (別モニター) hwnd={} \"{}\" rect=({},{})–({},{})",
                win.hwnd, win.title,
                win.rect.left, win.rect.top, win.rect.right, win.rect.bottom);
            continue;
        }

        // --- リサイズ可否判定 ---
        // WS_THICKFRAME: サイズ変更枠
        const WS_THICKFRAME: u32 = 0x00040000;
        // WS_MAXIMIZEBOX / WS_MINIMIZEBOX の両方が欠落：ダイアログ等でリサイズ不可
        const WS_MAXIMIZEBOX: u32 = 0x00010000;
        const WS_MINIMIZEBOX: u32 = 0x00020000;

        let is_resizable = (win.style & WS_THICKFRAME) != 0
            || (win.style & WS_MAXIMIZEBOX) != 0
            || (win.style & WS_MINIMIZEBOX) != 0;

        let is_pinned = pinned(win.hwnd);
        let is_excluded = crate::rule::is_excluded(&win, rules);

        if is_pinned || is_excluded || !is_resizable {
            let reason = if is_pinned       { "ピン留め" }
                         else if is_excluded { "除外ルール" }
                         else               { "リサイズ不可" };
            info!("[arrange]   OBSTACLE ({}) hwnd={} \"{}\" rect=({},{})–({},{}) style=0x{:08X}",
                reason, win.hwnd, win.title,
                win.rect.left, win.rect.top, win.rect.right, win.rect.bottom,
                win.style);
            obstacles.push(win);
        } else {
            info!("[arrange]   TARGET hwnd={} \"{}\" rect=({},{})–({},{})",
                win.hwnd, win.title,
                win.rect.left, win.rect.top, win.rect.right, win.rect.bottom);
            targets.push(win);
        }
    }

    info!("[arrange] 分類結果 → obstacles={} 件 / targets={} 件",
        obstacles.len(), targets.len());

    if targets.is_empty() {
        info!("[arrange] 移動対象ウィンドウが0件のため整列を中断");
        return None;
    }

    Some((targets, obstacles))
}

fn apply_arrangement(history: &HistoryState, targets: &[WindowInfo], obstacles: &[WindowInfo], area: &MonitorRect, arrange_type: ArrangeType) {
    // 3. 履歴保存（最大化の解除より前に、操作前の状態を記録する）
    history.push_windows(targets);

    // 最大化したままでは並べた位置に収まらないため、通常表示に戻してから枠の大きさを測る
    for win in targets.iter().filter(|w| w.is_maximized) {
        crate::window::restore_window(win.hwnd);
    }

    // 4. 配置計算は「見た目の枠」で行う（Windows 10/11 の不可視のリサイズ枠のぶん隙間が空かないように）
    let frames: Vec<WindowFrame> = targets.iter().map(|w| get_window_frame(w.hwnd)).collect();
    let obstacle_rects: Vec<MonitorRect> = obstacles.iter().map(|w| get_window_frame(w.hwnd).visible).collect();
    let dpi = targets[0].dpi.max(96);
    let mut mins: Vec<Size> = frames.iter().map(|f| system_min_size(f, dpi)).collect();
    let cascade_offset = cascade_offset(dpi);

    // 5. 配置。ウィンドウ側の最小サイズに阻まれて割り当てより大きくなったものがあれば、
    //    実際の大きさを最小サイズとして配置し直す。
    let mut layout = Vec::new();
    for attempt in 0..=MAX_RELAYOUT {
        layout = compute_layout(area, &obstacle_rects, &mins, arrange_type, cascade_offset);

        // targets は前面から順。背面から順に HWND_TOP で置くことで、元の Z オーダーを保つ
        for (i, win) in targets.iter().enumerate().rev() {
            let visible = &layout[i];
            info!("[arrange]   MOVE hwnd={} \"{}\" → ({},{})–({},{})",
                win.hwnd, win.title, visible.left, visible.top, visible.right, visible.bottom);
            crate::window::set_window_rect(win.hwnd, &frames[i].to_window_rect(visible));
        }

        let mut changed = false;
        for (i, win) in targets.iter().enumerate() {
            let actual = get_window_frame(win.hwnd).visible;
            let (actual_w, actual_h) = (actual.right - actual.left, actual.bottom - actual.top);
            let (planned_w, planned_h) = (layout[i].right - layout[i].left, layout[i].bottom - layout[i].top);
            if actual_w > planned_w + SIZE_TOLERANCE && actual_w > mins[i].w {
                mins[i].w = actual_w;
                changed = true;
            }
            if actual_h > planned_h + SIZE_TOLERANCE && actual_h > mins[i].h {
                mins[i].h = actual_h;
                changed = true;
            }
        }
        if !changed {
            break;
        }
        info!("[arrange] 最小サイズに阻まれたウィンドウがあるため配置し直す (attempt={})", attempt + 1);
    }

    info!("[arrange] 完了: {} 件を整列 / 固定ウィンドウ={} 件 / 配置={:?}",
        targets.len(), obstacle_rects.len(), layout);
}

/// システムが許すウィンドウの最小サイズ（見た目の枠の大きさに換算）。
/// アプリ独自の最小サイズは、実際に配置してから測って反映する。
fn system_min_size(frame: &WindowFrame, dpi: u32) -> Size {
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{SM_CXMINTRACK, SM_CYMINTRACK};
    let (min_w, min_h) = unsafe {
        (GetSystemMetricsForDpi(SM_CXMINTRACK, dpi), GetSystemMetricsForDpi(SM_CYMINTRACK, dpi))
    };
    let (margin_w, margin_h) = frame.margin_size();
    Size { w: (min_w - margin_w).max(0), h: (min_h - margin_h).max(0) }
}

/// 重ねて表示でずらす量。タイトルバーがちょうど見える高さにする。
fn cascade_offset(dpi: u32) -> i32 {
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{SM_CXPADDEDBORDER, SM_CYCAPTION, SM_CYSIZEFRAME};
    let offset = unsafe {
        GetSystemMetricsForDpi(SM_CYCAPTION, dpi)
            + GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
            + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    };
    if offset > 0 { offset } else { 30 }
}

#[cfg(test)]
fn intersect(r1: &MonitorRect, r2: &MonitorRect) -> bool {
    r1.left < r2.right && r1.right > r2.left && r1.top < r2.bottom && r1.bottom > r2.top
}

#[cfg(test)]
fn area(r: &MonitorRect) -> i32 {
    let w = (r.right - r.left).max(0);
    let h = (r.bottom - r.top).max(0);
    w * h
}

fn is_window_on_monitor(win: &WindowInfo, monitor: &MonitorInfo) -> bool {
    let intersect_left = win.rect.left.max(monitor.monitor_area.left);
    let intersect_right = win.rect.right.min(monitor.monitor_area.right);
    let intersect_top = win.rect.top.max(monitor.monitor_area.top);
    let intersect_bottom = win.rect.bottom.min(monitor.monitor_area.bottom);
    
    if intersect_right > intersect_left && intersect_bottom > intersect_top {
        let area = (intersect_right - intersect_left) * (intersect_bottom - intersect_top);
        let win_area = (win.rect.right - win.rect.left) * (win.rect.bottom - win.rect.top);
        if win_area <= 0 { return false; }
        // 半分以上重なっていればそのモニターにあるとみなす
        return area * 2 >= win_area;
    }
    false
}


#[cfg(test)]
fn calculate_layout(targets: &[WindowInfo], area: &MonitorRect, arrange_type: ArrangeType) -> Vec<MonitorRect> {
    compute_layout(area, &[], &vec![Size { w: 1, h: 1 }; targets.len()], arrange_type, 30)
}

#[cfg(test)]
mod tests {
    #[test]
    fn plans_grid_on_selected_sample_display_without_touching_windows() {
        use crate::action::{parse_cli_actions, Action};
        use crate::test_support::{dual_setup, WindowBuilder};

        let mut monitors = dual_setup();
        monitors[1].work_area.bottom = 1040;
        let resizable = 0x00040000;
        let windows = vec![
            WindowBuilder::new(1).rect(2350, 200, 2850, 600).style(resizable).build(),
            WindowBuilder::new(2).rect(100, 100, 600, 500).style(resizable).build(),
            WindowBuilder::new(3).rect(3000, 250, 3500, 650).style(resizable).build(),
            WindowBuilder::new(4).rect(1920, 0, 3840, 140).style(resizable).build(),
            WindowBuilder::new(5).process("blocked.exe").rect(1920, 940, 3840, 1040).style(resizable).build(),
            WindowBuilder::new(6).rect(1920, 140, 2160, 940).build(),
        ];
        let rules = crate::rule::parse_rules(r#"{"type":"rule","conditions":[{"field":"process_name","operator":"equals","value":"blocked.exe"}]}"#);
        let args = ["chuwitchwindow".into(), "--arrange=grid".into()];
        let actions = parse_cli_actions(&args).unwrap();
        let [Action::ArrangeNow(kind)] = actions.as_slice() else {
            panic!("整列コマンドが不正");
        };
        let (targets, obstacles) = plan_arrangement(windows, &monitors[1], &rules, |hwnd| hwnd == 4).unwrap();
        let ids = targets.iter().map(|window| window.hwnd).collect::<Vec<_>>();
        assert_eq!(ids, [1, 3]);
        let obstacles: Vec<_> = obstacles.into_iter().map(|win| win.rect).collect();
        let placement = compute_layout(&monitors[1].work_area, &obstacles, &[Size { w: 1, h: 1 }; 2], *kind, 30);
        assert_eq!(placement, [rect(2160, 140, 3000, 940), rect(3000, 140, 3840, 940)]);
        println!("整列計画（前面から背面） 窓ID {ids:?}、座標 {placement:?}");
    }

    #[test]
    fn all_arrange_modes_apply_expected_rectangles_to_test_windows() {
        use crate::test_support::test_window;
        use windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW;

        let first = test_window(WS_OVERLAPPEDWINDOW, -16000, -16000);
        let second = test_window(WS_OVERLAPPEDWINDOW, -15600, -16000);
        let windows = [first.0, second.0].map(|hwnd| {
            let rect = get_window_frame(hwnd.0).window;
            let mut window = mock_window(rect.left, rect.top, rect.right, rect.bottom);
            window.hwnd = hwnd.0;
            window
        });
        let work = rect(-15000, -15000, -14200, -14400);
        let history = HistoryState::new();
        let offset = cascade_offset(96);
        let side_by_side = [rect(-15000, -15000, -14600, -14400), rect(-14600, -15000, -14200, -14400)];
        for (kind, expected) in [
            (ArrangeType::Grid, side_by_side.clone()),
            (ArrangeType::Horizontal, side_by_side),
            (ArrangeType::Vertical, [rect(-15000, -15000, -14200, -14700), rect(-15000, -14700, -14200, -14400)]),
            (ArrangeType::Cascade, [rect(-15000 + offset, -15000 + offset, -14520 + offset, -14580 + offset), rect(-15000, -15000, -14520, -14580)]),
        ] {
            apply_arrangement(&history, &windows, &[], &work, kind);
            assert_eq!([first.0, second.0].map(|hwnd| get_window_frame(hwnd.0).visible), expected);
            let moves = history.pop().unwrap();
            assert_eq!(moves.iter().map(|movement| &movement.old_rect).collect::<Vec<_>>(), windows.each_ref().map(|win| &win.rect));
        }
    }
    use super::*;
    use crate::monitor::MonitorRect;
    use crate::window::WindowInfo;

    // ---------------------------------------------------------
    // テスト用ヘルパー
    // ---------------------------------------------------------
    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> MonitorRect {
        MonitorRect { left, top, right, bottom }
    }

    fn mock_monitor(left: i32, top: i32, right: i32, bottom: i32) -> crate::monitor::MonitorInfo {
        crate::monitor::MonitorInfo {
            hmonitor: 1,
            name: "DISPLAY1".to_string(),
            display_number: 1,
            manufacturer: "Test".to_string(),
            serial_number: "000".to_string(),
            work_area: rect(left, top, right, bottom),
            monitor_area: rect(left, top, right, bottom),
            is_primary: true,
        }
    }

    fn mock_window(l: i32, t: i32, r: i32, b: i32) -> WindowInfo {
        WindowInfo {
            hwnd: 0,
            title: "Test Window".to_string(),
            rect: rect(l, t, r, b),
            dpi: 96,
            is_maximized: false,
            is_minimized: false,
            is_fullscreen: false,
            process_name: "test.exe".to_string(),
            class_name: "TestClass".to_string(),
            style: 0x00CF0000, // WS_OVERLAPPEDWINDOW
            ex_style: 0,
        }
    }

    // ---------------------------------------------------------
    // area() のテスト
    // ---------------------------------------------------------
    #[test]
    fn test_area_normal() {
        let r = rect(0, 0, 100, 200);
        assert_eq!(area(&r), 20000);
    }

    #[test]
    fn test_area_zero_width() {
        let r = rect(50, 0, 50, 100);
        assert_eq!(area(&r), 0);
    }

    #[test]
    fn test_area_negative_size() {
        // right < left の場合は 0
        let r = rect(100, 0, 50, 100);
        assert_eq!(area(&r), 0);
    }

    // ---------------------------------------------------------
    // intersect() のテスト
    // ---------------------------------------------------------
    #[test]
    fn test_intersect_overlap() {
        let r1 = rect(0, 0, 100, 100);
        let r2 = rect(50, 50, 150, 150);
        assert!(intersect(&r1, &r2));
    }

    #[test]
    fn test_intersect_no_overlap_horizontal() {
        // 右端と左端がぴったり接するだけ → 交差なし
        let r1 = rect(0, 0, 100, 100);
        let r2 = rect(100, 0, 200, 100);
        assert!(!intersect(&r1, &r2));
    }

    #[test]
    fn test_intersect_no_overlap_vertical() {
        // 下端と上端がぴったり接するだけ → 交差なし
        let r1 = rect(0, 0, 100, 100);
        let r2 = rect(0, 100, 100, 200);
        assert!(!intersect(&r1, &r2));
    }

    #[test]
    fn test_intersect_contained() {
        // r2 が r1 に完全に含まれる場合
        let r1 = rect(0, 0, 200, 200);
        let r2 = rect(50, 50, 150, 150);
        assert!(intersect(&r1, &r2));
    }

    #[test]
    fn test_intersect_far_apart() {
        let r1 = rect(0, 0, 100, 100);
        let r2 = rect(500, 500, 600, 600);
        assert!(!intersect(&r1, &r2));
    }

    // ---------------------------------------------------------
    // is_window_on_monitor() のテスト
    // ---------------------------------------------------------
    #[test]
    fn test_window_on_monitor_fully_inside() {
        let monitor = mock_monitor(0, 0, 1920, 1080);
        let win = mock_window(100, 100, 800, 600);
        assert!(is_window_on_monitor(&win, &monitor));
    }

    #[test]
    fn test_window_completely_outside_monitor() {
        // ウィンドウが完全にモニターの右外にある
        let monitor = mock_monitor(0, 0, 1920, 1080);
        let win = mock_window(2000, 0, 2500, 1080);
        assert!(!is_window_on_monitor(&win, &monitor));
    }

    #[test]
    fn test_window_mostly_outside_monitor() {
        // ウィンドウの大部分がモニター外（左端 200 ピクセルだけ内側）
        // 幅: 1200, 内側: 200 → 200/1200 < 50% → false
        let monitor = mock_monitor(0, 0, 1920, 1080);
        let win = mock_window(-1000, 0, 200, 1080);
        assert!(!is_window_on_monitor(&win, &monitor));
    }

    // ---------------------------------------------------------
    // calculate_layout() のテスト
    // ---------------------------------------------------------
    fn make_windows(n: usize) -> Vec<WindowInfo> {
        (0..n).map(|_| mock_window(0, 0, 400, 300)).collect()
    }

    #[test]
    fn test_layout_vertical_2() {
        let area = rect(0, 0, 1920, 1080);
        let wins = make_windows(2);
        let rects = calculate_layout(&wins, &area, ArrangeType::Vertical);
        assert_eq!(rects.len(), 2);
        // 上半分
        assert_eq!(rects[0].top, 0);
        assert_eq!(rects[0].bottom, 540);
        // 下半分
        assert_eq!(rects[1].top, 540);
        assert_eq!(rects[1].bottom, 1080);
        // 左右はフル幅
        assert_eq!(rects[0].left, 0);
        assert_eq!(rects[0].right, 1920);
    }

    #[test]
    fn test_layout_horizontal_3() {
        let area = rect(0, 0, 1920, 1080);
        let wins = make_windows(3);
        let rects = calculate_layout(&wins, &area, ArrangeType::Horizontal);
        assert_eq!(rects.len(), 3);
        let cell_w = 1920 / 3;
        assert_eq!(rects[0].left, 0);
        assert_eq!(rects[0].right, cell_w);
        assert_eq!(rects[1].left, cell_w);
        assert_eq!(rects[2].right, 1920);
        // 上下はフル高さ
        for r in &rects {
            assert_eq!(r.top, 0);
            assert_eq!(r.bottom, 1080);
        }
    }

    #[test]
    fn test_layout_grid_4() {
        let area = rect(0, 0, 1920, 1080);
        let wins = make_windows(4);
        let rects = calculate_layout(&wins, &area, ArrangeType::Grid);
        assert_eq!(rects.len(), 4);
        // 4 枚 → 2×2 グリッド
        let cols = 2_i32;
        let cell_w = 1920 / cols;
        let cell_h = 1080 / cols;
        // 左上
        assert_eq!(rects[0], rect(0, 0, cell_w, cell_h));
        // 同じ評価の分割では列を優先し、左下、右上、右下の順に配置する
        assert_eq!(rects[1], rect(0, cell_h, cell_w, 1080));
        assert_eq!(rects[2], rect(cell_w, 0, 1920, cell_h));
        assert_eq!(rects[3], rect(cell_w, cell_h, 1920, 1080));
    }

    #[test]
    fn test_layout_cascade_offsets() {
        let area = rect(0, 0, 1920, 1080);
        let wins = make_windows(3);
        let rects = calculate_layout(&wins, &area, ArrangeType::Cascade);
        assert_eq!(rects.len(), 3);
        let offset = 30;
        // 背面の窓から前面へ順に右下へずらす
        for (i, rect) in rects.iter().rev().enumerate() {
            assert_eq!((rect.left, rect.top), (i as i32 * offset, i as i32 * offset));
        }
    }

    #[test]
    fn test_layout_single_window_grid_fills_area() {
        let area = rect(100, 200, 1820, 880);
        let wins = make_windows(1);
        let rects = calculate_layout(&wins, &area, ArrangeType::Grid);
        assert_eq!(rects.len(), 1);
        assert_eq!(rects[0], rect(100, 200, 1820, 880));
    }
}
