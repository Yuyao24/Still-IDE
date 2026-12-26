//! Gives the page the keyboard back when an accessibility tool took it away.
//!
//! When such a tool presses a button while Still is behind another window, WebView2 brings Still to the
//! front but gives the keyboard to a hidden helper window of its own. The page then gets no keys at all,
//! until a click or a change to another window. This looks for that state each time the page loses the focus.
use std::time::Duration;
use tauri::{Manager, WebviewWindow, WindowEvent};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::SetFocus,
        WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO},
    },
};

/// WebView2's window for older accessibility tools. It passes no keys on to the page.
const HELPER: &str = "Chrome_RenderWidgetHostHWND";
/// The page is told before the keyboard has reached its new place.
const SETTLE: Duration = Duration::from_millis(100);

pub fn watch(window: &WebviewWindow) {
    let app = window.app_handle().clone();
    window.on_window_event(move |event| {
        if !matches!(event, WindowEvent::Focused(false)) { return }
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE);
            let main = app.clone();
            // SetFocus works only on the thread the window belongs to.
            let _ = app.run_on_main_thread(move || {
                let Some(window) = main.get_webview_window("main") else { return };
                let Ok(hwnd) = window.hwnd() else { return };
                give_back(hwnd.0 as HWND);
            });
        });
    });
}

/// Still's own window hands the keyboard on to the page whenever it gets it.
fn give_back(window: HWND) {
    // SAFETY: plain calls with a window of ours; `info` and `name` are valid for the sizes passed.
    unsafe {
        // In front, or the keyboard is rightly somewhere else.
        if GetForegroundWindow() != window { return }
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(GetWindowThreadProcessId(window, std::ptr::null_mut()), &mut info) == 0 || info.hwndFocus.is_null() { return }
        let mut name = [0u16; 64];
        let length = GetClassNameW(info.hwndFocus, name.as_mut_ptr(), name.len() as i32).max(0) as usize;
        if String::from_utf16_lossy(&name[..length]) == HELPER { SetFocus(window); }
    }
}
