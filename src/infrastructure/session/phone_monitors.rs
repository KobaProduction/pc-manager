//! Capture and pointer input share physical coordinates, including negative origins.
use super::Display;
use std::{io, mem::size_of, ptr};
use windows_sys::Win32::{
    Foundation::{LPARAM, POINT, RECT},
    Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO,
        MonitorFromPoint,
    },
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            SetThreadDpiAwarenessContext,
        },
        WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        },
    },
};

pub(super) struct PhysicalPixels(DPI_AWARENESS_CONTEXT);
impl PhysicalPixels {
    fn enter() -> io::Result<Self> {
        // SAFETY: apply only on this synchronous capture or input thread.
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(previous))
    }
}
impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        // SAFETY: restore this thread's valid previous DPI context before returning it to the pool.
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

fn bounds(monitor: HMONITOR) -> Option<Display> {
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?,
        ..Default::default()
    };
    // SAFETY: GetMonitorInfoW validates the handle and writes the initialized structure.
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
        return None;
    }
    display_rect(info.rcMonitor)
}
fn display_rect(rect: RECT) -> Option<Display> {
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    if !(1..=65535).contains(&width) || !(1..=65535).contains(&height) {
        return None;
    }
    Some(Display {
        left: rect.left,
        top: rect.top,
        width,
        height,
    })
}

unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, context: LPARAM) -> i32 {
    if let Some(area) = bounds(monitor) {
        // SAFETY: EnumDisplayMonitors calls synchronously with the pointer from list.
        let displays = unsafe { &mut *(context as *mut Vec<Display>) };
        displays.push(area);
    }
    1
}

pub(super) fn list() -> io::Result<Vec<Display>> {
    let _dpi = PhysicalPixels::enter()?;
    let mut screens = Vec::<Display>::new();
    // SAFETY: the vector lives through the final callback.
    let ok = unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect),
            ptr::from_mut(&mut screens) as LPARAM,
        )
    };
    if ok == 0 || screens.is_empty() {
        return Err(io::Error::other("no monitors"));
    }
    screens.sort_unstable_by_key(|d| ((d.left, d.top) != (0, 0), d.left, d.top));
    screens.dedup();
    Ok(screens)
}

pub(super) fn physical(display: Display) -> io::Result<PhysicalPixels> {
    let dpi = PhysicalPixels::enter()?;
    let origin = POINT {
        x: display.left,
        y: display.top,
    };
    // SAFETY: MonitorFromPoint consumes coordinates by value. Never substitute another display.
    let monitor = unsafe { MonitorFromPoint(origin, MONITOR_DEFAULTTONULL) };
    if bounds(monitor) != Some(display) {
        return Err(io::Error::other("monitor layout changed"));
    }
    Ok(dpi)
}

pub(super) fn scaled(edge: i32, longest: i32) -> i32 {
    (edge * 1280 / longest.max(1280)).max(16) & !1
}

pub(super) fn point(display: Display, x: u16, y: u16) -> io::Result<(u16, u16)> {
    let _dpi = physical(display)?;
    // SAFETY: query only virtual desktop system metrics in physical coordinates.
    let (left, top, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    Ok((
        axis(x, display.left, display.width, left, width)?,
        axis(y, display.top, display.height, top, height)?,
    ))
}

fn axis(value: u16, origin: i32, size: i32, start: i32, span: i32) -> io::Result<u16> {
    let span = i64::from(span);
    let offset = i64::from(origin) - i64::from(start);
    let size = i64::from(size);
    if offset < 0 || size <= 0 || offset + size > span {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let maximum = i64::from(u16::MAX);
    let pixel = offset + (i64::from(value) * (size - 1) + maximum / 2) / maximum;
    // Hit the centre of the virtual desktop pixel, even at monitor boundaries.
    u16::try_from(((2 * pixel + 1) * 32768) / span).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neighbouring_displays_do_not_share_the_edge_pixel() {
        let left = axis(u16::MAX, -1920, 1920, -1920, 3840).unwrap();
        let right = axis(0, 0, 1920, -1920, 3840).unwrap();
        assert!(left < 32768 && right >= 32768);
        assert!(axis(0, -1920, 1920, 0, 1920).is_err());
    }
    #[test]
    fn portrait_capture_preserves_aspect_ratio() {
        assert_eq!((scaled(1080, 1920), scaled(1920, 1920)), (720, 1280));
    }
}
