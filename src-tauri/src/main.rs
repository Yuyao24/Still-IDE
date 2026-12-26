#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod backup;
mod ai;
mod ai_http;
mod check;
mod container;
mod db;
mod debug;
mod docs;
mod encoding;
mod env_file;
mod history;
mod key_protect;
mod jdebug;
#[cfg(windows)]
mod keyboard_focus;
mod lsp;
mod notebook;
mod tests;
mod tools;
mod trust;
mod config;
#[cfg(any(windows, test))]
mod first_window;
mod git;
mod git_account;
mod packages;
mod process;
mod process_tree;
mod profile;
mod projects;
mod quarantine;
mod remote_fs;
mod ssh;
mod terminal;
mod uninstall;
mod run_env;
mod safe_fs;
mod saved_secrets;
mod sensitive;
mod workspace;
mod write_lock;

use tauri::Manager;

fn main() {
    if ssh::askpass_mode() {
        return;
    }
    run_env::keep_default_store();
    if uninstall::before_uninstall_mode() {
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(process::Jobs::default())
        .manage(terminal::TerminalState::default())
        .manage(ssh::Passwords::default())
        .manage(ssh::Prompts::default())
        .manage(ssh::Relays::default())
        .manage(debug::Debuggers::default())
        .manage(lsp::Servers::default())
        .manage(notebook::Kernels::default())
        .manage(ssh::Workers::default())
        .manage(ssh::Forwards::default())
        .manage(db::Queries::default())
        .manage(ssh::Sharing::default())
        .manage(agent::Ops::default())
        .manage(ai_http::Requests::default())
        .manage(ai_http::DeviceFlows::default())
        .manage(quarantine::Gate::default())
        .manage(backup::LaunchTarget(std::sync::Mutex::new(backup::target_from_args())))
        .setup(|app| {
            let store = config::Store::load(app.handle());
            trust::start(store.file());
            git_account::start(store.file());
            app.manage(store);
            backup::ensure_shell_integration(app.handle());
            // Finish an interrupted clean-up of old copies of protected files; the first time, run one.
            quarantine::startup(app.handle());
            // Provider requests nobody reads any more are cleaned up in the background (Step 9).
            ai_http::start_sweeper(app.handle());
            // Windows 11 rounds the corners of borderless windows; Still's window is square, like the
            // rest of its interface (the startup screen and windowed mode included).
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                square_corners(&window);
                first_window::fit(&window);
                keyboard_focus::watch(&window);
            }
            // The window starts hidden and the page shows it once it has painted in the theme's
            // colours (no white flash). If the page never does, show it anyway.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                if let Some(window) = handle.get_webview_window("main") {
                    if !window.is_visible().unwrap_or(false) { let _ = window.show(); }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            show_snap_layouts,
            config::settings_get,
            check::git_head_text,
            check::check_python,
            debug::debug_start,
            debug::debug_send,
            tools::format_code,
            tools::tools_status,
            tools::install_tool,
            history::history_save,
            history::history_list,
            history::history_deleted,
            history::history_restore,
            history::history_read,
            history::git_blame,
            history::git_file_log,
            history::git_show_at,
            tests::tests_run,
            lsp::lsp_available,
            lsp::lsp_start,
            lsp::lsp_send,
            lsp::lsp_stop,
            notebook::notebook_start,
            notebook::notebook_run,
            notebook::notebook_interrupt,
            notebook::notebook_stop,
            config::settings_set,
            config::settings_notice,
            config::settings_reload,
            config::settings_open_file,
            projects::home_state,
            projects::set_projects_root,
            projects::count_project_folders,
            projects::open_project,
            projects::forget_project,
            projects::delete_project,
            projects::pin_project,
            projects::create_project,
            projects::clone_project,
            projects::reveal_path,
            projects::app_paths,
            projects::open_external,
            projects::save_png,
            ssh::ssh_set_password,
            ssh::ssh_command,
            ssh::ssh_stop_command,
            ai::ai_key_status,
            ai::ai_key_set,
            ai_http::ai_fetch_start,
            ai_http::ai_fetch_read,
            ai_http::ai_fetch_cancel,
            ai_http::github_device_start,
            ai_http::github_device_poll,
            ai_http::github_device_cancel,
            ai_http::github_sign_in_token,
            run_env::run_env_index_open,
            run_env::run_env_index_choose,
            run_env::run_env_index_state,
            run_env::run_env_index_discard_retained,
            run_env::run_env_inspect,
            run_env::run_env_save,
            run_env::run_env_use_stored,
            run_env::run_env_rebind,
            run_env::run_env_forget_request,
            run_env::run_env_forget_cancel,
            run_env::run_env_forget_isolate,
            run_env::run_env_forget_confirm,
            run_env::run_env_forget_status,
            run_env::run_env_forget_folder,
            run_env::run_env_forget_withdraw,
            run_env::run_env_forget_acknowledge,
            run_env::run_env_legacy,
            run_env::launch::run_env_resolve,
            run_env::launch::run_env_release,
            ai::ai_run_command,
            ai::ai_stop_command,
            workspace::workspace_info,
            workspace::list_directory,
            workspace::list_files,
            workspace::find_files,
            sensitive::path_check,
            agent::agent_check,
            agent::agent_read,
            agent::agent_write,
            agent::agent_prepare,
            agent::agent_commit,
            agent::agent_ops_drop,
            agent::agent_ops_clear,
            agent::agent_search,
            agent::agent_list,
            agent::read_file_checked,
            agent::ssh_read_checked,
            workspace::read_file,
            workspace::save_file,
            workspace::file_stamps,
            workspace::create_file,
            workspace::create_folder,
            workspace::rename_path,
            workspace::copy_path,
            workspace::delete_path,
            workspace::search_workspace,
            process::detect_runtimes,
            process::run_file,
            process::stop_job,
            process::job_input,
            terminal::detect_shells,
            terminal::terminal_start,
            terminal::terminal_write,
            terminal::terminal_resize,
            terminal::terminal_stop,
            terminal::terminal_drew,
            terminal::terminal_running,
            git::git_status,
            git::git_diff,
            git::git_stage,
            git::git_stage_all,
            git::git_discard,
            git::git_stash,
            git::git_ignored,
            git::git_apply_patch,
            git::git_remote_url,
            git::git_checkout_pr,
            git::git_action,
            git::git_branches,
            git::git_checkout,
            git::git_log,
            git::git_init,
            packages::package_state,
            packages::package_search,
            packages::package_action,
            ssh::ssh_hosts,
            ssh::ssh_save_host,
            ssh::ssh_delete_host,
            ssh::ssh_test,
            ssh::ssh_resolve,
            ssh::ssh_browse,
            ssh::ssh_prompt_answer,
            stop_before_update,
            ssh::ssh_list,
            ssh::ssh_files,
            ssh::ssh_find_files,
            ssh::ssh_read,
            ssh::ssh_write,
            ssh::ssh_stamps,
            ssh::ssh_fs,
            ssh::ssh_search,
            ssh::ssh_run,
            ssh::ssh_debug_start,
            profile::profile_start,
            container::container_status,
            projects::open_loose_file,
            trust::trust_check,
            trust::trust_answer,
            trust::trust_list,
            trust::trust_add,
            trust::trust_remove,
            container::container_up,
            container::container_stop,
            container::container_run,
            container::container_tests,
            db::db_tables,
            db::db_query,
            db::db_more,
            db::db_stop,
            db::db_release,
            db::db_in_transaction,
            db::db_open_transactions,
            db::db_undo_open,
            db::db_save_password,
            db::db_forget_password,
            backup::backup_write,
            backup::backup_read,
            backup::backup_forget,
            quarantine::quarantine_status,
            quarantine::quarantine_run,
            quarantine::quarantine_more,
            quarantine::quarantine_delete,
            backup::launch_target,
            backup::write_text_file,
            backup::read_text_file,
            backup::install_cli,
            backup::explorer_menu,
            backup::shell_integration,
            git::git_graph,
            git::git_identity,
            git::git_identity_everywhere,
            git_account::github_sign_in_asks,
            git::git_signing,
            git::git_signing_set,
            git::git_signing_protect,
            git::git_signing_register,
            git::git_signing_check,
            git::github_account_set,
            git::github_account_signed_in,
            git::github_account_clear,
            git::git_commit_detail,
            ssh::ssh_forward_start,
            ssh::ssh_forward_stop,
            ssh::ssh_forward_list,
            ssh::ssh_listening_ports,
            ssh::ssh_read_binary,
            ssh::ssh_lsp_start,
            ssh::ssh_tests_run,
            docs::read_binary,
            docs::tex_compile,
            uninstall::uninstall_plan,
            uninstall::uninstall_start,
        ])
        .build(tauri::generate_context!())
        .expect("could not initialize Still")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                stop_programs(app);
                ssh::shut_down(app);
                ai_http::shut_down(app);
                run_env::shutdown();
                git_account::shut_down();
            }
        });
}

/// Stops everything started from Still.
fn stop_programs(app: &tauri::AppHandle) {
    let _ = app.state::<terminal::TerminalState>().stop(None);
    app.state::<process::Jobs>().stop_for_quit();
    ai::stop_commands();
    app.state::<lsp::Servers>().stop_all();
    app.state::<notebook::Kernels>().stop_all();
    app.state::<ssh::Forwards>().stop_all();
}

/// Called by the page just before an update is installed. On Windows the updater closes Still
/// straight away to run the installer, so `RunEvent::Exit` never comes; what runs is stopped here.
/// Elsewhere Still restarts after installing, which runs the usual clean-up as well.
#[tauri::command]
async fn stop_before_update(app: tauri::AppHandle) {
    let _ = tauri::async_runtime::spawn_blocking(move || {
        stop_programs(&app);
        ssh::before_update(&app);
    }).await;
}

/// Shows Windows 11's Snap layouts for the window, as resting on the maximise button does in other
/// programs. Windows does that by itself only for a button it draws; Still draws its own, so this presses
/// the keys for it (Windows+Z). Nothing happens on other systems, when it is turned off in Windows, or
/// while Still isn't the window in use or a key or mouse button is down.
#[tauri::command]
fn show_snap_layouts(window: tauri::WebviewWindow) {
    #[cfg(windows)]
    snap_layouts::show(&window);
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(windows)]
mod snap_layouts {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LWIN, VK_Z},
        WindowsAndMessaging::GetForegroundWindow,
    };

    pub fn show(window: &tauri::WebviewWindow) {
        let Ok(hwnd) = window.hwnd() else { return };
        // SAFETY: plain calls without pointers. Key codes 1 to 254 cover the mouse buttons too.
        let quiet = unsafe { GetForegroundWindow() as isize == hwnd.0 as isize && (1..255).all(|key| GetAsyncKeyState(key) >= 0) };
        if !quiet || !available() { return }
        let press = |key, flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
        let keys = [press(VK_LWIN, 0), press(VK_Z, 0), press(VK_Z, KEYEVENTF_KEYUP), press(VK_LWIN, KEYEVENTF_KEYUP)];
        // SAFETY: the pointer and count describe `keys`, and the size is that of one entry.
        unsafe { SendInput(keys.len() as u32, keys.as_ptr(), std::mem::size_of::<INPUT>() as i32); }
    }

    /// Windows 11, with "Show snap layouts when I hover over a window's maximize button" on (as it is at first).
    fn available() -> bool {
        let build = text(HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "CurrentBuildNumber").and_then(|build| build.parse::<u32>().ok());
        let advanced = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced";
        build.is_some_and(|build| build >= 22000) && number(HKEY_CURRENT_USER, advanced, "EnableSnapAssistFlyout") != Some(0)
    }

    fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain([0]).collect() }

    fn number(root: HKEY, key: &str, name: &str) -> Option<u32> {
        let (mut value, mut size) = (0u32, 4u32);
        // SAFETY: the names end in 0, and `value` has room for the 4 bytes `size` says.
        let result = unsafe { RegGetValueW(root, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut value as *mut u32).cast(), &mut size) };
        (result == 0).then_some(value)
    }

    fn text(root: HKEY, key: &str, name: &str) -> Option<String> {
        let mut value = [0u16; 32];
        let mut size = std::mem::size_of_val(&value) as u32;
        // SAFETY: the names end in 0, and `size` is the size of `value` in bytes.
        let result = unsafe { RegGetValueW(root, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), value.as_mut_ptr().cast(), &mut size) };
        (result == 0).then(|| String::from_utf16_lossy(&value).trim_end_matches('\0').to_owned())
    }

    #[cfg(test)]
    #[test]
    fn reads_the_windows_version() {
        assert!(text(HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "CurrentBuildNumber").unwrap().parse::<u32>().unwrap() > 7000);
        assert_eq!(number(HKEY_CURRENT_USER, "Software\\Still-no-such-key", "None"), None);
    }
}

/// Asks Windows 11 not to round the window's corners (older Windows ignores the request).
#[cfg(windows)]
fn square_corners(window: &tauri::WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND};
    let Ok(hwnd) = window.hwnd() else { return };
    let preference = DWMWCP_DONOTROUND;
    // SAFETY: the handle is the live main window, and the attribute is a 4-byte value read only for the call.
    unsafe {
        DwmSetWindowAttribute(hwnd.0 as _, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &preference as *const _ as *const core::ffi::c_void, std::mem::size_of_val(&preference) as u32);
    }
}
