#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // 被 ssh 作为 SSH_ASKPASS 程序调用时，只输出密码并退出，不启动界面。
    if let Some(code) = devpad_app_lib::maybe_run_askpass() {
        std::process::exit(code);
    }
    devpad_app_lib::run();
}
