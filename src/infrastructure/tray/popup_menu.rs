//! Native context menu ownership and selection.
use std::ptr;
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MF_GRAYED, MF_SEPARATOR, MF_STRING,
        PostMessageW, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        TrackPopupMenu, WM_NULL,
    },
};

pub enum Selection {
    Open,
    Restart,
    Quit,
}
pub struct Items<'a> {
    pub status: &'a str,
    pub open: &'a str,
    pub restart: &'a str,
    pub quit: &'a str,
}
struct Menu(HMENU);
impl Menu {
    #[allow(unsafe_code)]
    fn create() -> Option<Self> {
        let handle = unsafe { CreatePopupMenu() };
        (!handle.is_null()).then(|| Self(handle))
    }

    #[allow(unsafe_code)]
    fn item(&self, id: usize, label: &str, enabled: bool) {
        let flags = MF_STRING | if enabled { 0 } else { MF_GRAYED };
        let text: Vec<_> = label.encode_utf16().chain([0]).collect();
        // AppendMenuW copies the terminated label.
        unsafe { AppendMenuW(self.0, flags, id, text.as_ptr()) };
    }

    #[allow(unsafe_code)]
    fn separator(&self) {
        unsafe { AppendMenuW(self.0, MF_SEPARATOR, 0, ptr::null()) };
    }

    #[allow(unsafe_code)]
    fn track(&self, window: HWND, cursor: POINT) -> Option<Selection> {
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        // Explorer requires a foreground owner and a posted message after dismissal.
        let result = unsafe {
            SetForegroundWindow(window);
            let chosen = TrackPopupMenu(self.0, flags, cursor.x, cursor.y, 0, window, ptr::null());
            PostMessageW(window, WM_NULL, 0, 0);
            chosen
        };
        match result {
            1 => Some(Selection::Open),
            2 => Some(Selection::Restart),
            3 => Some(Selection::Quit),
            _ => None,
        }
    }
}
impl Drop for Menu {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

pub fn show(
    window: HWND,
    cursor: POINT,
    labels: &Items<'_>,
    restarting: bool,
) -> Option<Selection> {
    let menu = Menu::create()?;
    menu.item(0, labels.status, false);
    menu.separator();
    menu.item(1, labels.open, true);
    menu.item(2, labels.restart, !restarting);
    menu.separator();
    menu.item(3, labels.quit, true);
    menu.track(window, cursor)
}
