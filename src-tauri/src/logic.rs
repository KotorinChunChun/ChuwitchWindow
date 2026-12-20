use crate::{
    action::Action,
    history::{HistoryState, MoveAction},
    monitor::{get_all_monitors, owning_monitor_index, MonitorInfo},
    placement_preview::PlacementPlan,
    window::{get_target_windows, move_windows, WindowInfo},
};
use std::collections::{BTreeMap, HashMap};
use tauri::Manager;

fn sort_rotation_monitors(monitors: &mut [MonitorInfo], order: &[String]) {
    // 順位のないモニターは指定済みの後に左から並べる。
    monitors.sort_by(|a, b| {
        let pos_a = order.iter().position(|name| name == &a.name);
        let pos_b = order.iter().position(|name| name == &b.name);
        match (pos_a, pos_b) {
            (Some(ia), Some(ib)) => ia.cmp(&ib),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.monitor_area.left.cmp(&b.monitor_area.left),
        }
    });
}

fn select_movable_windows(
    windows: Vec<WindowInfo>,
    rules: &crate::rule::RuleNode,
    is_pinned: impl Fn(isize) -> bool,
    report: &mut PlacementPlan,
    mut on_skip: impl FnMut(&WindowInfo, SkipReason),
) -> Vec<WindowInfo> {
    windows.into_iter().filter(|window| {
        if is_pinned(window.hwnd) {
            report.skip(window, "pinned");
            on_skip(window, SkipReason::Pinned);
            tracing::info!("Excluded by Pin: {} ({})", window.title, window.hwnd);
            return false;
        }
        if crate::rule::is_excluded(window, rules) {
            report.skip(window, "excludedRule");
            on_skip(window, SkipReason::Rule);
            tracing::info!("Excluded by Rule: {} ({})", window.title, window.hwnd);
            return false;
        }
        true
    }).collect()
}

// --- Pure Logic for Testing ---
pub fn group_windows_by_monitor(
    windows: &[WindowInfo],
    monitors: &[MonitorInfo]
) -> Vec<Vec<WindowInfo>> {
    if monitors.is_empty() {
        return Vec::new();
    }
    let mut windows_by_monitor = vec![Vec::new(); monitors.len()];
    for window in windows {
        let index = owning_monitor_index(&window.rect, monitors).unwrap_or(0);
        windows_by_monitor[index].push(window.clone());
    }
    windows_by_monitor
}

pub(crate) fn rotation_routes(
    monitors: &mut [MonitorInfo],
    order: &[String],
    groups: Option<&HashMap<String, u8>>,
    clockwise: bool,
) -> Vec<(usize, usize)> {
    if monitors.len() < 2 {
        return Vec::new();
    }
    sort_rotation_monitors(monitors, order);
    rotate_routes(monitors, groups, clockwise)
}

fn rotate_routes(
    monitors: &[MonitorInfo],
    groups: Option<&HashMap<String, u8>>,
    clockwise: bool,
) -> Vec<(usize, usize)> {
    let mut cycles = BTreeMap::<u8, Vec<usize>>::new();
    for (index, monitor) in monitors.iter().enumerate() {
        let group = groups.and_then(|groups| groups.get(&monitor.name)).copied().unwrap_or(0);
        cycles.entry(group).or_default().push(index);
    }
    cycles.values().filter(|cycle| cycle.len() > 1 || groups.is_none())
        .flat_map(|cycle| cycle.iter().enumerate().map(move |(index, source)| {
            let offset = if clockwise { 1 } else { cycle.len() - 1 };
            (*source, cycle[(index + offset) % cycle.len()])
        }))
        .collect()
}

fn swap_pair(monitors: &[MonitorInfo], primary_name: Option<&str>, display: u32) -> Option<(usize, usize)> {
    let primary = monitors.iter().position(|m| primary_name.map_or(m.is_primary, |name| m.name == name))?;
    let target = monitors.iter().position(|m| m.display_number == display)?;
    (primary != target).then_some((primary, target))
}

fn escape_destination(monitors: &[MonitorInfo], active: usize) -> Option<usize> {
    let primary = monitors[active].is_primary;
    let destination = monitors.iter().position(|monitor| monitor.is_primary != primary).unwrap_or(0);
    (active != destination).then_some(destination)
}

fn gather_routes(monitor_count: usize, active: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..monitor_count).filter(move |source| *source != active).map(move |source| (source, active))
}

// --- App Logic ---

enum SkipReason {
    Pinned,
    Rule,
}

#[derive(Default, Debug)]
struct MovementResult {
    moved: usize,
    pinned: usize,
    excluded: usize,
    failed: usize,
    unknown: usize,
    no_destination: bool,
}

impl MovementResult {
    fn record_destination(&mut self, observed: Option<usize>, destination: usize) {
        match observed {
            Some(index) if index == destination => self.moved += 1,
            Some(_) => self.failed += 1,
            None => self.unknown += 1,
        }
    }

    fn tooltip(&self, operation: &str) -> Option<String> {
        if self.no_destination {
            return Some(format!("ChuwitchWindow\n{operation}・移動先なし"));
        }
        let reasons = [
            ("ピン留め", self.pinned), ("除外設定", self.excluded),
            ("移動失敗", self.failed), ("位置未確認", self.unknown),
        ].into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(name, count)| format!("{name} {count}件"))
            .collect::<Vec<_>>();
        if reasons.is_empty() {
            return None;
        }
        Some(format!("ChuwitchWindow\n{operation}・{}件移動\n{}", self.moved, reasons.join("／")))
    }
}

pub(crate) struct MonitorMovementPlan {
    result: MovementResult,
    operation: &'static str,
    monitors: Vec<MonitorInfo>,
    windows: Vec<Vec<WindowInfo>>,
    routes: Vec<(usize, usize)>,
    report: PlacementPlan,
}

impl MonitorMovementPlan {
    pub fn preview(mut self) -> PlacementPlan {
        for (source, destination) in self.routes {
            let target = &self.monitors[destination];
            for window in self.windows[source].iter().rev() {
                let (x, y, width, height) =
                    crate::window::calculate_target_rect(window, &self.monitors[source], target);
                self.report.move_to(window, target.display_number, crate::monitor::MonitorRect {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + height,
                });
            }
        }
        self.report
    }

    fn apply(mut self, history: &HistoryState) -> MovementResult {
        use windows::Win32::Foundation::HWND;
        let mut actions = Vec::new();
        for (source, destination) in self.routes {
            let windows = &self.windows[source];
            move_windows(windows, &self.monitors[source], &self.monitors[destination]);
            for window in windows {
                let Some(actual) = crate::window::read_rectangle(HWND(window.hwnd)) else {
                    self.result.unknown += 1;
                    continue;
                };
                self.result.record_destination(owning_monitor_index(&actual, &self.monitors), destination);
                // 一部だけ動いた窓も元に戻せるよう、実際に変化した座標を記録する。
                if actual != window.rect {
                    actions.push(MoveAction::new(window.hwnd, window.rect.clone(), actual));
                }
            }
        }
        history.push(self.operation, actions);
        self.result
    }
}

pub(crate) fn plan_monitor_movement(
    action: Action,
    windows: Vec<WindowInfo>,
    mut monitors: Vec<MonitorInfo>,
    active: Option<usize>,
    config: &crate::config::AppConfig,
    pinned: impl Fn(isize) -> bool,
) -> MonitorMovementPlan {
    let mut report = PlacementPlan::default();
    let operation = match action {
        Action::Rotate { .. } => "巡回移動",
        Action::Swap { .. } => "入れ替え",
        Action::Escape => "一斉退避",
        Action::Gather => "一極集中",
        _ => unreachable!("モニター間移動の操作が必要です"),
    };
    let routes = if monitors.len() < 2 { Vec::new() } else {
        match action {
            Action::Rotate { clockwise } => {
                let groups = config.swap_within_groups.then_some(&config.monitor_groups);
                rotation_routes(&mut monitors, &config.monitor_order, groups, clockwise)
            }
            Action::Swap { target } => {
                monitors.sort_by_key(|monitor| monitor.monitor_area.left);
                swap_pair(&monitors, config.primary_monitor_id.as_deref(), target)
                    .map(|(primary, target)| vec![(primary, target), (target, primary)])
                    .unwrap_or_default()
            }
            Action::Escape => active.and_then(|source| {
                escape_destination(&monitors, source).map(|target| vec![(source, target)])
            }).unwrap_or_default(),
            Action::Gather => active.map(|target| gather_routes(monitors.len(), target).collect())
                .unwrap_or_default(),
            _ => unreachable!("モニター間移動の操作が必要です"),
        }
    };

    let rules = crate::rule::parse_rules(&config.exclusion_rules);
    let mut result = MovementResult { no_destination: routes.is_empty(), ..Default::default() };
    let selected = select_movable_windows(windows, &rules, pinned, &mut report, |window, reason| {
        // 退避・集約などで操作に参加しない画面の除外は利用者に通知しない。
        let source = owning_monitor_index(&window.rect, &monitors).unwrap_or(0);
        if routes.iter().any(|&(from, _)| from == source) {
            match reason {
                SkipReason::Pinned => result.pinned += 1,
                SkipReason::Rule => result.excluded += 1,
            }
        }
    });
    let by_monitor = group_windows_by_monitor(&selected, &monitors);
    if monitors.is_empty() {
        for window in &selected { report.skip(window, "noDestination"); }
    }
    for (source, windows) in by_monitor.iter().enumerate() {
        if !routes.iter().any(|(candidate, _)| *candidate == source) {
            for window in windows { report.skip(window, "outsideOperation"); }
        }
    }
    MonitorMovementPlan { operation, monitors, windows: by_monitor, routes, report, result }
}

fn run_movement(app: &tauri::AppHandle, action: Action) {
    let monitors = get_all_monitors();
    let active = crate::monitor::get_active_monitor_index(&monitors);
    let config = crate::config::load_config();
    let plan = plan_monitor_movement(action, get_target_windows(), monitors, active, &config, crate::pin::is_pinned);
    let operation = plan.operation;
    let result = plan.apply(&app.state::<HistoryState>());
    crate::tray::show_movement_result(app, result.tooltip(operation));
}

pub fn handle_rotate(app: &tauri::AppHandle, clockwise: bool) {
    run_movement(app, Action::Rotate { clockwise });
}

pub fn handle_swap_target(app: &tauri::AppHandle, target: u32) {
    run_movement(app, Action::Swap { target });
}

pub fn handle_escape(app: &tauri::AppHandle) {
    run_movement(app, Action::Escape);
}

pub fn handle_gather(app: &tauri::AppHandle) {
    run_movement(app, Action::Gather);
}

pub fn handle_undo(app: &tauri::AppHandle) {
    tracing::info!("Exec [handle_undo]");
    let history_state = app.state::<HistoryState>();
    restore_last_move(&history_state);
    crate::tray::show_movement_result(app, None);
}

pub(crate) fn restore_last_move(history_state: &HistoryState) {
    if let Some(actions) = history_state.pop() {
        for action in actions.into_iter().rev() {
            action.restore();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::test_support::{dual_setup, monitor_1920, rect, test_window, WindowBuilder};

    #[test]
    fn movement_preview_reports_routes_and_exclusion_reasons() {
        let mut monitors = dual_setup();
        monitors[1].display_number = 2;
        let windows = vec![
            WindowBuilder::new(1).rect(100, 200, 400, 500).build(),
            WindowBuilder::new(2).rect(2110, 100, 2510, 500).build(),
            WindowBuilder::new(3).rect(350, 200, 650, 500).build(),
            WindowBuilder::new(4).rect(2110, 200, 2510, 600).process("blocked.exe").build(),
        ];
        let config = AppConfig {
            exclusion_rules: r#"{"type":"rule","conditions":[{"field":"process_name","operator":"equals","value":"blocked.exe"}]}"#.into(),
            ..AppConfig::default()
        };
        for (action, count, destination) in [
            (Action::Rotate { clockwise: true }, 2, 2),
            (Action::Swap { target: 2 }, 2, 2),
            (Action::Escape, 1, 2),
            (Action::Gather, 1, 1),
        ] {
            let report = plan_monitor_movement(action, windows.clone(), monitors.clone(), Some(0), &config, |id| id == 3)
                .preview().report("fixture");
            assert_eq!(report["moveCount"], count);
            assert_eq!(report["moves"][0]["destinationMonitor"], destination);
            assert_eq!(report["skipped"][0]["reason"], "pinned");
            assert_eq!(report["skipped"][1]["reason"], "excludedRule");
            if count == 1 {
                assert_eq!(report["skipped"][2]["reason"], "outsideOperation");
            }
        }
    }

    #[test]
    fn plans_placement_for_two_sample_displays_without_touching_windows() {
        use crate::action::{parse_cli_actions, Action};
        use crate::window::calculate_target_rect;

        let mut left = monitor_1920("SampleDisplay1", -1920);
        left.is_primary = true;
        left.display_number = 1;
        left.work_area.bottom = 1040;
        let mut right = monitor_1920("SampleDisplay2", 0);
        right.is_primary = false;
        right.display_number = 2;
        right.monitor_area = rect(0, 0, 1280, 720);
        right.work_area = rect(0, 20, 1280, 700);
        let mut monitors = [right, left];
        sort_rotation_monitors(&mut monitors, &[]);
        assert_eq!(monitors.each_ref().map(|monitor| monitor.display_number), [1, 2]);

        let mut config = AppConfig {
            monitor_order: vec!["SampleDisplay2".into()],
            primary_monitor_id: Some("SampleDisplay2".into()),
            monitor_groups: HashMap::from([("SampleDisplay1".into(), 1), ("SampleDisplay2".into(), 2)]),
            swap_within_groups: true,
            exclusion_rules: r#"{"type":"rule","conditions":[{"field":"process_name","operator":"wildcard","value":"blocked*.exe"}]}"#.into(),
            ..AppConfig::default()
        };
        sort_rotation_monitors(&mut monitors, &config.monitor_order);
        assert_eq!(monitors.each_ref().map(|monitor| monitor.display_number), [2, 1]);

        // EnumWindowsと同じ前面から背面の順で、存在しないハンドルだけを渡す。
        let samples = vec![
            WindowBuilder::new(1).rect(-1720, 200, -1420, 500).build(),
            WindowBuilder::new(2).rect(300, 180, 600, 480).build(),
            WindowBuilder::new(3).rect(-420, 420, 180, 600).build(),
            WindowBuilder::new(4).rect(400, 260, 700, 550).build(),
            WindowBuilder::new(5).process("BlockedViewer.EXE").rect(-800, 300, -500, 600).build(),
            WindowBuilder::new(6).rect(0, 20, 640, 700).build(),
        ];
        let rules = crate::rule::parse_rules(&config.exclusion_rules);
        let selected = select_movable_windows(samples, &rules, |hwnd| hwnd == 4, &mut PlacementPlan::default(), |_, _| {});
        assert_eq!(selected.iter().map(|window| window.hwnd).collect::<Vec<_>>(), [1, 2, 3, 6]);
        let by_monitor = group_windows_by_monitor(&selected, &monitors);
        let ids = |index: usize| by_monitor[index].iter().map(|window| window.hwnd).collect::<Vec<_>>();
        assert_eq!(ids(0), [2, 6]);
        assert_eq!(ids(1), [1, 3]);

        let parse = |argument: &str| parse_cli_actions(&["chuwitchwindow".into(), argument.into()]).unwrap().remove(0);
        let Action::Rotate { clockwise } = parse("--shift-next") else { panic!("巡回コマンドが不正") };
        let Action::Swap { target } = parse("--swap=2") else { panic!("入れ替えコマンドが不正") };
        assert_eq!(swap_pair(&monitors, None, target), Some((1, 0)));
        assert_eq!(swap_pair(&monitors, config.primary_monitor_id.as_deref(), target), None);
        assert!(rotate_routes(&monitors, Some(&config.monitor_groups), clockwise).is_empty());
        assert_eq!(rotate_routes(&monitors, None, clockwise), [(0, 1), (1, 0)]);
        config.monitor_groups.insert("SampleDisplay2".into(), 1);
        let groups = config.swap_within_groups.then_some(&config.monitor_groups);

        let mut placements = Vec::new();
        for (source, destination) in rotate_routes(&monitors, groups, clockwise) {
            for window in &by_monitor[source] {
                placements.push((window.hwnd, monitors[destination].display_number,
                    calculate_target_rect(window, &monitors[source], &monitors[destination])));
            }
        }
        assert_eq!(placements, [
            (2, 1, (-1470, 245, 450, 459)),
            (6, 1, (-1920, 0, 960, 1040)),
            (1, 2, (133, 151, 200, 196)),
            (3, 2, (1000, 295, 400, 118)),
        ]);
        println!("配置計画（窓ID、移動先、X・Y・幅・高さ） {placements:?}");
    }

    #[test]
    fn map_uses_the_same_destinations_as_both_rotation_directions() {
        let mut displays = dual_setup();
        for number in 3..=4 {
            let mut screen = monitor_1920(&format!("M{number}"), 0);
            screen.display_number = number;
            screen.monitor_area = rect(0, -1080 * (number as i32 - 2), 1920, -1080 * (number as i32 - 3));
            displays.push(screen);
        }
        let order = vec!["M3".to_owned(), "M2".to_owned(), "M1".to_owned()];
        let groups = HashMap::from([("M4".into(), 1)]);
        let preview = crate::commands::rotation_routes_cmd(displays.clone(), order.clone(), Some(groups.clone()));
        assert_eq!(preview, [(3, 2), (2, 1), (1, 3)]);
        for clockwise in [true, false] {
            let config = AppConfig {
                monitor_order: order.clone(), monitor_groups: groups.clone(), swap_within_groups: true,
                ..AppConfig::default()
            };
            let plan = plan_monitor_movement(Action::Rotate { clockwise }, vec![], displays.clone(), None, &config, |_| false);
            for (source, destination) in plan.routes {
                let from = plan.monitors[source].display_number;
                let to = plan.monitors[destination].display_number;
                assert!(preview.contains(&if clockwise { (from, to) } else { (to, from) }));
            }
        }
        assert_eq!(crate::commands::rotation_routes_cmd(dual_setup(), vec![], None), [(1, 2), (2, 1)]);
        assert!(crate::commands::rotation_routes_cmd(vec![displays.remove(0)], vec![], None).is_empty());
    }

    #[test]
    fn selects_routes_for_rotation_swap_escape_and_gather() {
        let mut monitors = dual_setup();
        let mut third = monitor_1920("M3", -1920);
        third.display_number = 3;
        monitors.push(third);

        assert_eq!(rotate_routes(&monitors, None, true), [(0, 1), (1, 2), (2, 0)]);
        assert_eq!(rotate_routes(&monitors, None, false), [(0, 2), (1, 0), (2, 1)]);
        let groups = HashMap::from([("M1".into(), 1), ("M3".into(), 1)]);
        assert_eq!(rotate_routes(&monitors, Some(&groups), true), [(0, 2), (2, 0)]);
        assert_eq!(swap_pair(&monitors, None, 3), Some((0, 2)));
        assert_eq!(swap_pair(&monitors, Some("M3"), 2), Some((2, 1)));
        assert_eq!(swap_pair(&monitors, Some("M2"), 2), None);
        assert_eq!(swap_pair(&monitors, Some("unknown"), 2), None);
        assert_eq!(escape_destination(&monitors, 0), Some(1));
        assert_eq!(escape_destination(&monitors, 2), Some(0));
        assert_eq!(gather_routes(monitors.len(), 1).collect::<Vec<_>>(), [(0, 1), (2, 1)]);
    }

    #[test]
    fn move_actions_apply_coordinates_and_undo_restores_test_windows() {
        use crate::monitor::MonitorRect;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, WS_OVERLAPPEDWINDOW};

        let mut monitors = [monitor_1920("M1", -16000), monitor_1920("M2", -14000)].map(|mut monitor| {
            for area in [&mut monitor.monitor_area, &mut monitor.work_area] {
                area.top -= 16000;
                area.bottom -= 16000;
            }
            monitor
        });
        monitors[0].is_primary = true;
        monitors[0].display_number = 1;
        let first = test_window(WS_OVERLAPPEDWINDOW, -15900, -15800);
        let second = test_window(WS_OVERLAPPEDWINDOW, -13800, -15700);
        let read = |hwnd| -> MonitorRect {
            let mut rect = RECT::default();
            unsafe { GetWindowRect(hwnd, &mut rect) }.unwrap();
            rect.into()
        };
        let originals = [read(first.0), read(second.0)];
        let windows = [first.0, second.0].into_iter().zip(&originals).map(|(hwnd, rect)| {
            WindowBuilder::new(hwnd.0).rect(rect.left, rect.top, rect.right, rect.bottom).build()
        }).collect::<Vec<_>>();
        let history = HistoryState::new();
        for (action, expected_x, count) in [
            (Action::Rotate { clockwise: true }, [-13900, -15800], 2),
            (Action::Swap { target: 2 }, [-13900, -15800], 2),
            (Action::Escape, [-13900, -13800], 1),
            (Action::Gather, [-15900, -15800], 1),
        ] {
            let plan = plan_monitor_movement(
                action, windows.clone(), monitors.to_vec(), Some(0), &AppConfig::default(), |_| false,
            );
            let operation = plan.operation;
            let result = plan.apply(&history);
            assert_eq!(result.moved, count);
            assert_eq!(result.tooltip(operation), None);
            assert_eq!(history.latest(), Some((operation, count)));
            let after = [read(first.0), read(second.0)];
            assert_eq!(after.each_ref().map(|rect| rect.left), expected_x);
            assert_eq!(after.each_ref().map(|rect| (rect.top, rect.size())),
                       originals.each_ref().map(|rect| (rect.top, rect.size())));
            restore_last_move(&history);
            assert_eq!([read(first.0), read(second.0)], originals);
            assert!(history.pop().is_none());
        }
    }

    #[test]
    #[ignore = "物理モニター2台以上とデスクトップの占有が必要"]
    fn physical_displays_move_only_fixture_and_undo() {
        physical_fixture(get_all_monitors(), |history, _| restore_last_move(history));
    }

    // トレイには Common Controls v6 が必要。専用の試験用EXEだけでリンクする。
    #[cfg(tray_fixture)]
    #[test]
    #[ignore = "実トレイの「元に戻す」を選択する対話試験。デスクトップの占有が必要"]
    fn physical_displays_tray_undo() {
        let mut screens = get_all_monitors();
        if screens.len() == 1 {
            // 1画面でのトレイ試験は左右に分割した仮想領域を使う。実機間移動とは別に判定する。
            let area = screens[0].work_area.clone();
            let middle = area.left + area.size().0 / 2;
            screens = dual_setup();
            for (i, monitor) in screens.iter_mut().enumerate() {
                let mut half = area.clone();
                if i == 0 { half.right = middle; } else { half.left = middle; }
                monitor.monitor_area = half.clone();
                monitor.work_area = half;
            }
            println!("トレイ試験は実画面1台の左右に仮想領域を配置");
        }
        physical_fixture(screens, run_tray_fixture);
    }

    fn physical_fixture(screens: Vec<crate::monitor::MonitorInfo>, undo: impl FnOnce(&HistoryState, Option<String>)) {
        use crate::window::read_rectangle;
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE, WS_OVERLAPPEDWINDOW};

        assert!(screens.len() >= 2);
        let source = &screens[0].work_area;
        let moving = test_window(WS_OVERLAPPEDWINDOW, source.left + 50, source.top + 50);
        let pinned = test_window(WS_OVERLAPPEDWINDOW, source.left + 90, source.top + 120);
        let fixtures = [moving.0, pinned.0];
        for hwnd in fixtures {
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        }
        let before = fixtures.map(|hwnd| read_rectangle(hwnd).unwrap());
        let windows = fixtures.iter().zip(&before).map(|(hwnd, area)| {
            assert_eq!(owning_monitor_index(area, &screens), Some(0));
            WindowBuilder::new(hwnd.0).rect(area.left, area.top, area.right, area.bottom).build()
        }).collect();
        let plan = plan_monitor_movement(
            Action::Gather, windows, screens.clone(), Some(1), &AppConfig::default(),
            |handle| handle == pinned.0.0,
        );
        let history = HistoryState::new();
        let result = plan.apply(&history);
        assert_eq!(result.tooltip("一極集中").unwrap(), "ChuwitchWindow\n一極集中・1件移動\nピン留め 1件");
        assert_eq!(owning_monitor_index(&read_rectangle(moving.0).unwrap(), &screens), Some(1));
        assert_eq!(read_rectangle(pinned.0).unwrap(), before[1]);
        assert_eq!(history.latest(), Some(("一極集中", 1)));
        undo(&history, result.tooltip("一極集中"));
        assert_eq!(fixtures.map(|hwnd| read_rectangle(hwnd).unwrap()), before);
        println!("対象領域{}件、専用窓1件移動・1件固定、Undo後の座標と寸法が一致", screens.len());
    }

    #[cfg(tray_fixture)]
    fn run_tray_fixture(history: &HistoryState, tooltip: Option<String>) {
        let app = tauri::Builder::default()
            .any_thread()
            .manage(history.clone())
            .setup(move |app| {
                crate::tray::setup_tray_with_hotkey(app.handle(), "Ctrl+U".into())?;
                crate::tray::show_movement_result(app.handle(), tooltip);
                Ok(())
            })
            .build(tauri::generate_context!()).unwrap();
        let handle = app.handle().clone();
        let check = history.clone();
        std::thread::spawn(move || {
            for _ in 0..450 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if check.latest().is_none() {
                    handle.exit(0);
                    return;
                }
            }
            handle.exit(1);
        });
        assert_eq!(app.run_return(|_, _| {}), 0);
        assert!(history.latest().is_none());
    }

    #[test]
    fn tooltip_counts_only_source_exclusions_and_distinguishes_failed_moves() {
        let config = AppConfig {
            exclusion_rules: r#"{"type":"rule","conditions":[{"field":"process_name","operator":"equals","value":"blocked.exe"}]}"#.into(),
            ..AppConfig::default()
        };
        let windows = vec![
            WindowBuilder::new(1).title("機密").build(),
            WindowBuilder::new(2).process("blocked.exe").build(),
            WindowBuilder::new(3).rect(2000, 50, 2400, 300).build(),
        ];
        let history = HistoryState::new();
        let plan = plan_monitor_movement(Action::Escape, windows, dual_setup(), Some(0), &config, |id| id != 2);
        let mut result = plan.apply(&history);
        assert_eq!(result.tooltip("一斉退避").unwrap(), "ChuwitchWindow\n一斉退避・0件移動\nピン留め 1件／除外設定 1件");
        assert!(history.latest().is_none());
        result.record_destination(Some(0), 1);
        result.record_destination(None, 1);
        result.record_destination(None, 0);
        assert!(result.tooltip("一斉退避").unwrap().ends_with("移動失敗 1件／位置未確認 2件"));
        let single = plan_monitor_movement(Action::Gather, vec![], vec![monitor_1920("M1", 0)], Some(0), &config, |_| false);
        assert_eq!(single.apply(&history).tooltip("一極集中").unwrap(), "ChuwitchWindow\n一極集中・移動先なし");
    }

    #[test]
    fn test_group_windows_by_monitor() {
        let monitors = dual_setup();
        
        let windows = vec![
            WindowBuilder::new(1).rect(100, 100, 500, 500).build(),
            WindowBuilder::new(2).rect(2000, 100, 2500, 500).build(),
            WindowBuilder::new(3).rect(-100, -100, 50, 50).build(),
        ];

        let grouped = group_windows_by_monitor(&windows, &monitors);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].len(), 2); // w1, w3
        assert_eq!(grouped[1].len(), 1); // w2
    }
}
