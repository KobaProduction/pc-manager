use std::{io, mem::size_of, os::windows::ffi::OsStrExt, path::Path, ptr};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
            NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            DestroyIcon, GetCursorPos, GetSystemMetrics, HICON, IMAGE_ICON, LR_LOADFROMFILE,
            LoadImageW, SM_CXSMICON, SM_CYSMICON,
        },
    },
};

pub(crate) struct Icon(pub(crate) HICON);

impl Icon {
    #[allow(unsafe_code)]
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // The installer carries the approved multiresolution icon in the bin directory.
        let icon = unsafe {
            LoadImageW(
                ptr::null_mut(),
                name.as_ptr(),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_LOADFROMFILE,
            )
        };
        if icon.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(icon as HICON))
    }
}

impl Drop for Icon {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // LoadImageW supplied an owned, nonshared icon.
        unsafe { DestroyIcon(self.0) };
    }
}

fn record_size<T>() -> u32 {
    u32::try_from(size_of::<T>()).expect("fixed Shell notification record fits in DWORD")
}

pub(crate) fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: record_size::<NOTIFYICONDATAW>(),
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

#[allow(unsafe_code)]
pub(crate) fn icon_bounds(window: HWND, position: Option<POINT>) -> [i32; 4] {
    let identity = NOTIFYICONIDENTIFIER {
        cbSize: record_size::<NOTIFYICONIDENTIFIER>(),
        hWnd: window,
        uID: 1,
        ..Default::default()
    };
    let mut bounds = RECT::default();
    if unsafe { Shell_NotifyIconGetRect(&raw const identity, &raw mut bounds) } == 0 {
        return [bounds.left, bounds.top, bounds.right, bounds.bottom];
    }
    point_bounds(position.unwrap_or_else(cursor_position))
}

#[allow(unsafe_code)]
fn cursor_position() -> POINT {
    let mut cursor = POINT::default();
    unsafe { GetCursorPos(&raw mut cursor) };
    cursor
}

fn point_bounds(point: POINT) -> [i32; 4] {
    [
        point.x,
        point.y,
        point.x.saturating_add(1),
        point.y.saturating_add(1),
    ]
}

#[allow(unsafe_code)]
pub(crate) fn add(window: HWND, icon: &Icon, callback: u32, tooltip: &str) -> bool {
    let mut data = icon_data(window);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = callback;
    data.hIcon = icon.0;
    for (destination, unit) in data.szTip.iter_mut().zip(tooltip.encode_utf16()) {
        *destination = unit;
    }
    if unsafe { Shell_NotifyIconW(NIM_ADD, &raw const data) } == 0 {
        return false;
    }
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    unsafe { Shell_NotifyIconW(NIM_SETVERSION, &raw const data) != 0 }
}

#[allow(unsafe_code)]
pub(crate) fn remove(window: HWND) {
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
    }
}
