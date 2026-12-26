use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsIconic, SW_RESTORE, ShowWindowAsync},
};

#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn restore(window: std::num::NonZeroIsize) {
    let window = window.get() as HWND;
    let mut process = 0;
    // A minimized window may stop rendering. Post restore to its owner thread directly.
    unsafe {
        if GetWindowThreadProcessId(window, &raw mut process) != 0
            && process == std::process::id()
            && IsIconic(window) != 0
        {
            ShowWindowAsync(window, SW_RESTORE);
        }
    }
}
