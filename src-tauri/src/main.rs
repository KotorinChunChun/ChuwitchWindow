#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = chuwitchwindow::run_placement_preview_cli(&args) {
        std::process::exit(code);
    }
    let mutex_name: Vec<u16> = "Local\\KotorinToys.ChuwitchWindow.Running"
        .encode_utf16()
        .chain([0])
        .collect();
    // Inno Setup checks this name until the process terminates.
    let installer_guard = unsafe {
        windows_sys::Win32::System::Threading::CreateMutexW(
            std::ptr::null(),
            0,
            mutex_name.as_ptr(),
        )
    };
    if installer_guard.is_null() {
        eprintln!("インストールと起動の同時実行を防ぐ準備ができませんでした。");
        std::process::exit(1);
    }
    let _guard = chuwitchwindow::logger::setup_logger();
    chuwitchwindow::run();
}
