use domain::preferences::{OsdMonitor, OsdPosition};
use std::ptr;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, SIZE},
    Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY,
        MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
    },
    UI::WindowsAndMessaging::GetCursorPos,
};

pub fn monitors() -> Vec<u8> {
    let mut ids: Vec<_> = monitor_info()
        .into_iter()
        .map(|(index, _, _)| index)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[allow(unsafe_code)]
pub(super) fn display_target(window: HWND, display: OsdMonitor) -> Option<(HMONITOR, RECT)> {
    if let Some(index) = display.0
        && let Some((_, monitor, area)) = monitor_info()
            .into_iter()
            .find(|(candidate, _, _)| *candidate == index)
    {
        return Some((monitor, area));
    }
    let mut cursor = POINT::default();
    // Choose the pointer's display; Windows supplies the primary display when outside a monitor.
    let monitor = unsafe {
        if GetCursorPos(&raw mut cursor) != 0 {
            MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY)
        } else {
            MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY)
        }
    };
    information(monitor).map(|info| (monitor, info.monitorInfo.rcWork))
}

#[allow(unsafe_code)]
fn monitor_info() -> Vec<(u8, HMONITOR, RECT)> {
    let mut monitors = Vec::new();
    // EnumDisplayMonitors invokes the callback synchronously with a live output vector.
    unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect),
            ptr::from_mut(&mut monitors) as LPARAM,
        )
    };
    monitors
}

#[allow(unsafe_code)]
unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, context: LPARAM) -> i32 {
    if let Some(info) = information(monitor)
        && let Some(index) = display_number(&info.szDevice)
    {
        // The vector belongs to monitor_info, which waits for enumeration to finish.
        let monitors = unsafe { &mut *(context as *mut Vec<(u8, HMONITOR, RECT)>) };
        monitors.push((index, monitor, info.monitorInfo.rcWork));
    }
    1
}

fn display_number(device: &[u16]) -> Option<u8> {
    let name = device.split(|&word| word == 0).next()?;
    String::from_utf16_lossy(name)
        .rsplit_once("DISPLAY")?
        .1
        .parse()
        .ok()
        .filter(|index| *index != 0)
}

#[allow(unsafe_code)]
fn information(monitor: HMONITOR) -> Option<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = u32::try_from(size_of::<MONITORINFOEXW>()).ok()?;
    // cbSize requests the extended structure with the Windows display name.
    (unsafe { GetMonitorInfoW(monitor, &raw mut info.monitorInfo) } != 0).then_some(info)
}

pub(super) fn placement(area: RECT, position: OsdPosition, size: SIZE, padding: i32) -> POINT {
    let x = [
        area.left + padding,
        area.left + (area.right - area.left - size.cx) / 2,
        area.right - size.cx - padding,
    ];
    let y = [
        area.top + padding,
        area.top + (area.bottom - area.top - size.cy) / 2,
        area.bottom - size.cy - padding,
    ];
    POINT {
        x: x[position as usize % 3],
        y: y[position as usize / 3],
    }
}
