use crate::window_windows::{bounds, handle, position, work_area};
use raw_window_handle::HasWindowHandle;
use std::num::NonZeroIsize;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromWindow},
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{GetForegroundWindow, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow},
    },
};

#[allow(unsafe_code)]
pub(crate) fn dpi(window: NonZeroIsize) -> u32 {
    unsafe { GetDpiForWindow(window.get() as HWND) }
}

#[allow(unsafe_code)]
pub(crate) fn monitor_changed(window: NonZeroIsize, [x, y]: [i32; 2]) -> bool {
    // Both APIs use physical desktop coordinates, including negative monitor origins.
    unsafe {
        MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST)
            != MonitorFromWindow(window.get() as HWND, MONITOR_DEFAULTTONEAREST)
    }
}

#[allow(unsafe_code)]
pub(crate) fn yield_focus(window: NonZeroIsize) {
    let window = window.get() as HWND;
    // Keep an already-painted DWM surface warm. A focused popup must first give the focus back.
    unsafe {
        if GetForegroundWindow() == window {
            ShowWindow(window, SW_HIDE);
            ShowWindow(window, SW_SHOWNOACTIVATE);
        }
    }
}

#[allow(unsafe_code)]
pub fn place(
    window: &impl HasWindowHandle,
    [x, y]: [i32; 2],
    width: Option<i32>,
    height: Option<i32>,
) {
    let Some(window) = handle(window) else {
        return;
    };
    let hwnd = window.get() as HWND;
    let anchor = POINT { x, y };
    let screen = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
    let (Some(work), Some(current)) = (work_area(screen), bounds(hwnd)) else {
        return;
    };
    let mut view = current;
    if let Some(width) = width {
        view.right = view.left + width;
    }
    if let Some(height) = height {
        view.bottom = view.top + height;
    }
    position(hwnd, current, rectangle(anchor, work, view));
}

fn rectangle(anchor: POINT, work: RECT, view: RECT) -> (i32, i32, i32, i32) {
    let width = (view.right - view.left).min(work.right - work.left);
    let height = (view.bottom - view.top).min(work.bottom - work.top);
    let middle_y = work.top + (work.bottom - work.top) / 2;
    let top = if anchor.y >= middle_y {
        anchor.y.saturating_sub(height).saturating_sub(12)
    } else {
        anchor.y.saturating_add(12)
    };
    let x = anchor
        .x
        .saturating_sub(width / 2)
        .clamp(work.left, work.right - width);
    let y = top.clamp(work.top, work.bottom - height);
    (x, y, width, height)
}

#[allow(unsafe_code)]
pub(crate) fn cursor_position() -> Option<[i32; 2]> {
    let mut point = POINT::default();
    (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&raw mut point) != 0 })
        .then_some([point.x, point.y])
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: RECT = RECT {
        left: -1366,
        top: -40,
        right: 0,
        bottom: 688,
    };

    #[test]
    fn popup_uses_the_work_area_of_a_monitor_left_of_the_primary() {
        let view = RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        };
        assert_eq!(
            rectangle(POINT { x: -5, y: 722 }, AREA, view),
            (-400, 388, 400, 300)
        );
        assert_eq!(
            rectangle(POINT { x: -1360, y: -38 }, AREA, view),
            (-1366, -26, 400, 300)
        );
    }
}
