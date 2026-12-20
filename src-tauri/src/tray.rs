use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};

const TRAY_ID: &str = "chuwitchwindow";
const DEFAULT_TOOLTIP: &str = "ウィンドウ入れ替えツール (ChuwitchWindow)";

pub(crate) fn show_movement_result(app: &AppHandle, message: Option<String>) {
    if let Some(icon) = app.tray_by_id(TRAY_ID) {
        let text = message.as_deref().unwrap_or(DEFAULT_TOOLTIP);
        if let Err(error) = icon.set_tooltip(Some(text)) {
            tracing::warn!("移動結果の表示に失敗しました: {error}");
        }
    }
}

#[derive(Clone, Copy)]
enum TrayAction {
    Undo,
    OpenSettings,
    FocusSettings,
    Restart,
    Quit,
}

fn menu_action(id: &str) -> Option<TrayAction> {
    match id {
        "undo" => Some(TrayAction::Undo),
        "settings" => Some(TrayAction::OpenSettings),
        "restart" => Some(TrayAction::Restart),
        "quit" => Some(TrayAction::Quit),
        _ => None,
    }
}

fn click_action(button: MouseButton, double_click: bool) -> Option<TrayAction> {
    (button == MouseButton::Left).then_some(if double_click {
        TrayAction::OpenSettings
    } else {
        TrayAction::FocusSettings
    })
}

fn run_action(
    action: Option<TrayAction>,
    show_settings: impl FnOnce(bool),
    undo: impl FnOnce(),
    restart: impl FnOnce(),
    quit: impl FnOnce(),
) {
    match action {
        Some(TrayAction::Undo) => undo(),
        Some(TrayAction::OpenSettings) => show_settings(true),
        Some(TrayAction::FocusSettings) => show_settings(false),
        Some(TrayAction::Restart) => restart(),
        Some(TrayAction::Quit) => quit(),
        None => {}
    }
}

fn show_settings(app: &AppHandle, create: bool) {
    if create {
        let _ = crate::open_main_window(app);
    } else if let Some(window) = app.get_webview_window("main") {
        let _ = crate::present_settings_window(&window);
    }
}

struct UndoMenu {
    item: MenuItem<tauri::Wry>,
    hotkey: std::sync::Mutex<String>,
}

fn undo_label(latest: Option<(&str, usize)>, hotkey: &str) -> String {
    let mut label = "元に戻す".to_owned();
    if let Some((operation, count)) = latest {
        label.push_str(&format!("（{operation}・{count}件）"));
    }
    if !hotkey.trim().is_empty() {
        label.push_str(&format!("  {}", hotkey.trim().replace('&', "&&")));
    }
    label
}

fn refresh_undo(app: &AppHandle) {
    let menu = app.state::<UndoMenu>();
    let latest = app.state::<crate::history::HistoryState>().latest();
    let label = undo_label(latest, &menu.hotkey.lock().unwrap());
    if let Err(error) = menu.item.set_text(label).and_then(|_| menu.item.set_enabled(latest.is_some())) {
        tracing::warn!("元に戻すメニューの更新に失敗しました: {error}");
    }
}

pub fn update_undo_hotkey(app: &AppHandle, hotkey: &str) {
    if let Some(menu) = app.try_state::<UndoMenu>() {
        *menu.hotkey.lock().unwrap() = hotkey.to_owned();
        refresh_undo(app);
    }
}

pub fn setup_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    setup_tray_with_hotkey(app, crate::config::load_config().undo_hotkey)
}

pub(crate) fn setup_tray_with_hotkey(app: &AppHandle, hotkey: String) -> Result<(), Box<dyn std::error::Error>> {
    let undo = MenuItem::with_id(app, "undo", "元に戻す", false, None::<&str>)?;
    let settings_i =
        MenuItem::with_id(app, "settings", "ChuwitchWindowの設定", true, None::<&str>)?;
    let restart_i = MenuItem::with_id(app, "restart", "再起動", true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", "終了", true, None::<&str>)?;

    let menu = Menu::with_items(app, &[&undo, &settings_i, &restart_i, &quit_i])?;
    app.manage(UndoMenu {
        item: undo,
        hotkey: std::sync::Mutex::new(hotkey),
    });
    let handle = app.clone();
    app.state::<crate::history::HistoryState>().on_change(move || {
        // ドラッグの処理スレッドからは更新を予約し、表示時点の履歴を読む。
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || refresh_undo(&app));
    });
    refresh_undo(app);

    let icon = app.default_window_icon().cloned().unwrap();

    let _tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(DEFAULT_TOOLTIP)
        .icon(icon)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            run_action(
                menu_action(event.id.as_ref()),
                |create| show_settings(app, create),
                || crate::logic::handle_undo(app),
                || app.restart(),
                || std::process::exit(0),
            );
        })
        .on_tray_icon_event(|tray, event| {
            let action = match event {
                TrayIconEvent::Click { button, .. } => click_action(button, false),
                TrayIconEvent::DoubleClick { button, .. } => click_action(button, true),
                _ => None,
            };
            run_action(
                action,
                |create| show_settings(tray.app_handle(), create),
                || unreachable!(),
                || unreachable!(),
                || unreachable!(),
            );
        })
        .build(app)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn undo_menu_tracks_batches_and_shortcut_without_consuming_history() {
        use crate::history::{HistoryState, MoveAction};
        let history = HistoryState::new();
        assert_eq!(undo_label(history.latest(), ""), "元に戻す");
        let rect = crate::test_support::rect(0, 0, 400, 300);
        let movement = MoveAction::new(1, rect.clone(), rect.clone());
        history.push("巡回移動", vec![movement.clone(), movement.clone()]);
        history.clone().push("整列", vec![movement]);
        history.push("一斉退避", vec![]);
        assert_eq!(undo_label(history.latest(), "Ctrl+U"), "元に戻す（整列・1件）  Ctrl+U");
        assert_eq!(history.pop().unwrap().len(), 1);
        assert_eq!(history.latest(), Some(("巡回移動", 2)));
        assert_eq!(history.pop().unwrap().len(), 2);
        assert!(history.latest().is_none());
        for id in 1..=51 {
            history.push("巡回移動", vec![MoveAction::new(id, rect.clone(), rect.clone())]);
        }
        for id in (2..=51).rev() {
            assert_eq!(history.pop().unwrap()[0].hwnd, id);
        }
        assert!(history.latest().is_none());
    }

    #[test]
    fn tray_input_opens_settings_and_routes_restart_and_quit() {
        let window = Cell::new(false);
        let presentations = Cell::new(0);
        let restart = Cell::new(0);
        let undo = Cell::new(0);
        let quit = Cell::new(0);
        let send = |action| {
            run_action(
                action,
                |create| {
                    window.set(create || window.get());
                    if window.get() {
                        presentations.set(presentations.get() + 1);
                    }
                },
                || undo.set(undo.get() + 1),
                || restart.set(restart.get() + 1),
                || quit.set(quit.get() + 1),
            )
        };
        send(click_action(MouseButton::Right, true));
        send(click_action(MouseButton::Left, false));
        send(menu_action("unknown"));
        send(menu_action("undo"));
        assert_eq!(undo.get(), 1);
        assert!(!window.get());
        send(click_action(MouseButton::Left, true));
        assert!(window.get());
        send(menu_action("settings"));
        send(click_action(MouseButton::Left, false));
        assert_eq!(presentations.get(), 3);
        send(menu_action("restart"));
        send(menu_action("quit"));
        assert_eq!((restart.get(), quit.get()), (1, 1));
    }
}
