use std::{cell::RefCell, collections::HashMap, mem::size_of, num::NonZeroIsize, ptr};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::{
        Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
        Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
    },
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{
            CallWindowProcW, DefWindowProcW, GWLP_WNDPROC, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT,
            HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed,
            SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME, SWP_NOACTIVATE, SWP_NOZORDER,
            SetWindowLongPtrW, SetWindowPos, WM_DPICHANGED, WM_NCDESTROY, WM_NCHITTEST, WNDPROC,
        },
    },
};

pub(crate) fn handle(window: &impl HasWindowHandle) -> Option<NonZeroIsize> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(window) => Some(window.hwnd),
        _ => None,
    }
}

#[allow(unsafe_code)]
pub(crate) fn cloak(window: NonZeroIsize, hidden: bool) -> bool {
    let value = i32::from(hidden);
    // DWM expects a Win32 BOOL. The handle belongs to the calling viewport.
    unsafe {
        DwmSetWindowAttribute(
            window.get() as HWND,
            DWMWA_CLOAK as u32,
            ptr::from_ref(&value).cast(),
            i32::BITS / 8,
        ) >= 0
    }
}

#[allow(unsafe_code)]
pub(super) fn work_area(screen: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?,
        ..Default::default()
    };
    if screen.is_null() || unsafe { GetMonitorInfoW(screen, &raw mut info) } == 0 {
        return None;
    }
    Some(info.rcWork)
}

#[allow(unsafe_code)]
pub(super) fn bounds(window: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    (unsafe { GetWindowRect(window, &raw mut rect) } != 0).then_some(rect)
}

#[allow(unsafe_code)]
pub(super) fn position(window: HWND, current: RECT, (x, y, width, height): (i32, i32, i32, i32)) {
    let size = (current.right - current.left, current.bottom - current.top);
    if (x, y) == (current.left, current.top) && (width, height) == size {
        return;
    }
    unsafe {
        SetWindowPos(
            window,
            ptr::null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

#[allow(unsafe_code)]
fn fit_to_monitor(window: HWND, only_if_oversized: bool) {
    if unsafe { IsZoomed(window) } != 0 {
        return;
    }
    let screen = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    let (Some(work), Some(current)) = (work_area(screen), bounds(window)) else {
        return;
    };
    if let Some(target) = fit(current, work, only_if_oversized) {
        position(window, current, target);
    }
}

fn fit(current: RECT, work: RECT, only_if_oversized: bool) -> Option<(i32, i32, i32, i32)> {
    let current_width = current.right - current.left;
    let current_height = current.bottom - current.top;
    let width = current_width.min(work.right - work.left);
    let height = current_height.min(work.bottom - work.top);
    if only_if_oversized && (width, height) == (current_width, current_height) {
        return None;
    }
    let left = current.left.clamp(work.left, work.right - width);
    let top = current.top.clamp(work.top, work.bottom - height);
    Some((left, top, width, height))
}

pub(crate) fn prepare_reveal(window: &impl HasWindowHandle) -> Option<NonZeroIsize> {
    let window = handle(window)?;
    attach_resize_border(window);
    fit_to_monitor(window.get() as HWND, false);
    cloak(window, true).then_some(window)
}

// A viewport and its message procedure live on the same UI thread. Keep winit's
// private window data untouched and never hold a map borrow across a callback.
thread_local! {
    static PREVIOUS: RefCell<HashMap<HWND, WNDPROC>> = RefCell::default();
}

#[allow(unsafe_code)]
fn attach_resize_border(window: NonZeroIsize) {
    let hwnd = window.get() as HWND;
    if previous_proc(hwnd).is_some() {
        return;
    }
    // SAFETY: this is our own newly-created viewport on its owning thread.
    let address =
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, border_hit_test as *const () as isize) };
    if address != 0 {
        // Windows returns the original WNDPROC. It is only passed to CallWindowProcW.
        let original = unsafe { std::mem::transmute::<isize, WNDPROC>(address) };
        PREVIOUS.with_borrow_mut(|procs| procs.insert(hwnd, original));
    }
}

fn previous_proc(window: HWND) -> WNDPROC {
    PREVIOUS.with_borrow(|procs| procs.get(&window).copied().flatten())
}

#[allow(unsafe_code)]
unsafe extern "system" fn border_hit_test(
    window: HWND,
    message: u32,
    key: WPARAM,
    point: LPARAM,
) -> LRESULT {
    if message == WM_NCHITTEST
        && let Some(edge) = resize_result(window, point)
    {
        return edge;
    }
    let previous = previous_proc(window);
    if previous.is_none() {
        return unsafe { DefWindowProcW(window, message, key, point) };
    }
    let result = unsafe { CallWindowProcW(previous, window, message, key, point) };
    if message == WM_NCDESTROY {
        PREVIOUS.with_borrow_mut(|procs| procs.remove(&window));
    } else if message == WM_DPICHANGED {
        fit_to_monitor(window, true);
    }
    result
}

fn resize_result(window: HWND, point: LPARAM) -> Option<LRESULT> {
    let [x, y] = desktop_coordinates(point);
    LRESULT::try_from(window_edge(window, x, y)?).ok()
}

// WM_NCHITTEST packs signed desktop coordinates into the low two words.
fn desktop_coordinates(point: LPARAM) -> [i32; 2] {
    let [a, b, c, d, ..] = point.to_le_bytes();
    [
        i32::from(i16::from_le_bytes([a, b])),
        i32::from(i16::from_le_bytes([c, d])),
    ]
}

#[allow(unsafe_code)]
fn window_edge(window: HWND, x: i32, y: i32) -> Option<u32> {
    if unsafe { IsZoomed(window) } != 0 {
        return None;
    }
    let bounds = bounds(window)?;
    if !(bounds.left..bounds.right).contains(&x) || !(bounds.top..bounds.bottom).contains(&y) {
        return None;
    }
    let (width, height) = border_size(window);
    let column = i32::from(x >= bounds.right - width) - i32::from(x < bounds.left + width);
    let row = i32::from(y >= bounds.bottom - height) - i32::from(y < bounds.top + height);
    edge(column, row)
}
#[allow(unsafe_code)]
fn border_size(window: HWND) -> (i32, i32) {
    unsafe {
        let dpi = GetDpiForWindow(window).max(96);
        let padding = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        (
            GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + padding,
            GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + padding,
        )
    }
}

fn edge(column: i32, row: i32) -> Option<u32> {
    match (column, row) {
        (-1, -1) => Some(HTTOPLEFT),
        (0, -1) => Some(HTTOP),
        (1, -1) => Some(HTTOPRIGHT),
        (-1, 0) => Some(HTLEFT),
        (1, 0) => Some(HTRIGHT),
        (-1, 1) => Some(HTBOTTOMLEFT),
        (0, 1) => Some(HTBOTTOM),
        (1, 1) => Some(HTBOTTOMRIGHT),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(unsafe_code)]
    fn hidden_window() -> NonZeroIsize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_POPUP};
        let window = unsafe {
            CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                windows_sys::w!("probe"),
                WS_POPUP,
                0,
                0,
                320,
                200,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        NonZeroIsize::new(window as isize).expect("hidden test window")
    }

    #[test]
    #[allow(unsafe_code)]
    fn resize_preserves_original_messages_and_releases_the_window() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DestroyWindow, SendMessageW, WM_GETTEXTLENGTH,
        };
        let handle = hidden_window();
        let window = handle.get() as HWND;
        attach_resize_border(handle);
        attach_resize_border(handle);
        let length = unsafe { SendMessageW(window, WM_GETTEXTLENGTH, 0, 0) };
        let corner = unsafe { SendMessageW(window, WM_NCHITTEST, 0, 0) };
        let destroyed = unsafe { DestroyWindow(window) };
        assert_ne!(destroyed, 0);
        assert!(previous_proc(window).is_none());
        assert_eq!(length, 5);
        assert_eq!(u32::try_from(corner), Ok(HTTOPLEFT));
    }

    #[test]
    fn hit_test_preserves_negative_desktop_coordinates() {
        assert_eq!(desktop_coordinates(-65538), [-2, -2]);
        assert_eq!(desktop_coordinates(0x0001_ffff), [-1, 1]);
    }

    #[test]
    fn sizing_only_moves_a_fitting_window_on_initial_reveal() {
        let work = RECT {
            left: -1600,
            right: 0,
            top: 0,
            bottom: 900,
        };
        let current = RECT {
            left: -1000,
            right: 10,
            top: 30,
            bottom: 630,
        };
        assert_eq!(fit(current, work, true), None);
        assert_eq!(fit(current, work, false), Some((-1010, 30, 1010, 600)));
    }
}
