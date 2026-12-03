use directories::ProjectDirs;
use std::fs;
use std::path::Path;
use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_subscriber::{fmt, EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

pub(crate) fn daily_file_writer(directory: &Path) -> (NonBlocking, WorkerGuard) {
    tracing_appender::non_blocking(tracing_appender::rolling::daily(directory, "chuwitchwindow.log"))
}

pub fn setup_logger() -> Option<WorkerGuard> {
    let proj_dirs = ProjectDirs::from("com", "kotorichun", "chuwitchwindow")?;
    let log_dir = proj_dirs.data_local_dir().join("logs");
    
    // 更新後や第2インスタンスの起動でも、既存ログを保持する。
    fs::create_dir_all(&log_dir).ok()?;

    let (non_blocking, guard) = daily_file_writer(&log_dir);

    // ログフォーマットを読みやすく整形 (prettyフォーマットで余白を追加)
    tracing_subscriber::registry()
        .with(EnvFilter::new("info,chuwitchwindow=debug"))
        .with(
            fmt::layer()
                .pretty()
                .with_ansi(false) // ログファイルには色コードを出力しない
                .with_writer(non_blocking),
        )
        .with(
            fmt::layer()
                .pretty()
                .with_writer(std::io::stdout),
        )
        .init();

    tracing::info!("Logger initialized at {:?}", log_dir);
    Some(guard)
}

pub fn get_app_logs() -> Result<String, String> {
    let proj_dirs = ProjectDirs::from("com", "kotorichun", "chuwitchwindow")
        .ok_or("Failed to get project dir")?;
    let log_dir = proj_dirs.data_local_dir().join("logs");
    
    // Read the current date's log file based on tracing-appender format
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let file_path = log_dir.join(format!("chuwitchwindow.log.{}", today));
    
    if file_path.exists() {
        fs::read_to_string(&file_path).map_err(|e| e.to_string())
    } else {
        // Fallback for rotation if exact date match is not found, or just return empty
        Ok(String::from("No log file found for today."))
    }
}

pub fn clear_app_logs() -> Result<(), String> {
    let proj_dirs = ProjectDirs::from("com", "kotorichun", "chuwitchwindow")
        .ok_or("Failed to get project dir")?;
    let log_dir = proj_dirs.data_local_dir().join("logs");
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let file_path = log_dir.join(format!("chuwitchwindow.log.{}", today));
    
    if file_path.exists() {
        // Windowsではロックされている可能性があるため、ファイルを空にする
        std::fs::File::create(&file_path).map_err(|e| e.to_string())?;
    }
    Ok(())
}
