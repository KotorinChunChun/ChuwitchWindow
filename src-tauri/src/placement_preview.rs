use crate::{action::Action, monitor::MonitorRect, window::WindowInfo};
use anyhow::{bail, ensure};
use serde::Serialize;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlacementPlan {
    moved: Vec<PlannedWindow>,
    skipped: Vec<SkippedWindow>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlannedWindow {
    window_id: isize,
    process_name: String,
    destination_monitor: u32,
    rectangle: MonitorRect,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SkippedWindow {
    window_id: isize,
    process_name: String,
    reason: &'static str,
}

impl PlacementPlan {
    pub fn move_to(&mut self, window: &WindowInfo, destination_monitor: u32, rectangle: MonitorRect) {
        self.moved.push(PlannedWindow {
            window_id: window.hwnd,
            process_name: window.process_name.clone(),
            destination_monitor,
            rectangle,
        });
    }

    pub fn skip(&mut self, window: &WindowInfo, reason: &'static str) {
        self.skipped.push(SkippedWindow {
            window_id: window.hwnd,
            process_name: window.process_name.clone(),
            reason,
        });
    }

    pub fn report(self, operation: &str) -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 1,
            "operation": operation,
            "moveCount": self.moved.len(),
            "moves": self.moved,
            "skipCount": self.skipped.len(),
            "skipped": self.skipped,
        })
    }
}

pub(crate) fn parse_operation(operation: &str) -> anyhow::Result<Action> {
    let args = ["ChuwitchWindow".into(), operation.into()];
    let actions = crate::action::parse_cli_actions(&args).map_err(|error| anyhow::anyhow!(error.message))?;
    match actions.as_slice() {
        [action @ (Action::Rotate { .. } | Action::Swap { .. } | Action::Escape | Action::Gather | Action::ArrangeNow(_))] =>
            Ok(action.clone()),
        _ => bail!("巡回、入れ替え、退避、集約、または種類を指定した整列を1件指定してください。"),
    }
}

pub(crate) fn inspect(operation: &str, action: Action) -> serde_json::Value {
    let config = crate::config::load_config_read_only();
    let monitors = crate::monitor::get_all_monitors();
    let active = crate::monitor::get_active_monitor_index(&monitors);
    let windows = crate::window::get_target_windows();
    let plan = match action {
        Action::ArrangeNow(kind) =>
            crate::arrange::preview_arrangement(windows, &monitors, active, &config, kind, crate::pin::is_pinned),
        _ => crate::logic::plan_monitor_movement(
            action, windows, monitors, active, &config, crate::pin::is_pinned,
        ).preview(),
    };
    plan.report(operation)
}

pub fn run_cli(args: &[String]) -> Option<i32> {
    if !args.iter().any(|arg| arg == "--dry-run") {
        return None;
    }
    let result = (|| {
        let [_, flag, operation] = args else {
            bail!("使用例: ChuwitchWindow --dry-run --arrange=grid");
        };
        ensure!(flag == "--dry-run", "移動コマンドの前に --dry-run を指定してください。");
        let action = parse_operation(operation)?;
        let report = match crate::management::request_preview(operation)? {
            Some(report) => report,
            None => inspect(operation, action),
        };
        println!("{}", report);
        Ok(())
    })();
    Some(match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            2
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_accepts_only_explicit_placement_commands() {
        for arg in ["--rotate-cw", "--shift-prev", "--swap=2", "--escape", "--gather", "--arrange=grid"] {
            assert!(parse_operation(arg).is_ok(), "{arg}");
        }
        for arg in ["--undo", "--pin-toggle", "--arrange", "--startup", "--swap=1", "--bad", "file"] {
            assert!(parse_operation(arg).is_err(), "{arg}");
        }
        assert_eq!(run_cli(&["exe".into(), "--dry-run".into(), "--gather".into(), "--undo".into()]), Some(2));
    }
}
