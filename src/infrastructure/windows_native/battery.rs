//! System battery selection and conversion of Windows readings to domain units.
mod interfaces;
mod query;

use interfaces::DeviceList;
use query::query;
use std::{
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr,
    time::{Duration, Instant},
};

use domain::{BatteryTelemetry, Observation};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    },
    System::Power::{
        BATTERY_CAPACITY_RELATIVE, BATTERY_CHARGING, BATTERY_DISCHARGING, BATTERY_INFORMATION,
        BATTERY_POWER_ON_LINE, BATTERY_QUERY_INFORMATION, BATTERY_STATUS, BATTERY_SYSTEM_BATTERY,
        BATTERY_UNKNOWN_CAPACITY, BATTERY_UNKNOWN_RATE, BATTERY_UNKNOWN_VOLTAGE,
        BATTERY_WAIT_STATUS, BatteryInformation, IOCTL_BATTERY_QUERY_INFORMATION,
        IOCTL_BATTERY_QUERY_STATUS, IOCTL_BATTERY_QUERY_TAG,
    },
};

const DISCOVERY_VALIDITY: Duration = Duration::from_mins(1);
const MAX_INTERFACES: u32 = 32;

#[derive(Default)]
pub struct Battery {
    selected: Option<(Instant, Device)>,
}

impl Battery {
    pub fn read(&mut self) -> Observation<BatteryTelemetry> {
        if let Some((selected_at, device)) = self.selected.as_ref()
            && selected_at.elapsed() < DISCOVERY_VALIDITY
        {
            if let Ok(telemetry) = device.read() {
                return Observation::Ready(telemetry);
            }
            self.selected = None;
            return Observation::Failed;
        }
        self.refresh_device()
    }
    fn refresh_device(&mut self) -> Observation<BatteryTelemetry> {
        self.selected = None;
        match discover() {
            Ok(Some((device, telemetry))) => {
                self.selected = Some((Instant::now(), device));
                Observation::Ready(telemetry)
            }
            Ok(None) => Observation::Unavailable,
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Observation::Denied,
            Err(_) => Observation::Failed,
        }
    }
}

#[derive(Default)]
struct Candidates {
    selected: Option<(Device, BatteryTelemetry)>,
    access_denied: bool,
}

impl Candidates {
    fn consider(&mut self, path: &[u16]) -> io::Result<bool> {
        match Device::open(path) {
            Ok(Some(device)) => {
                if self.selected.is_some() {
                    return Ok(false);
                }
                let telemetry = device.read()?;
                self.selected = Some((device, telemetry));
            }
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                self.access_denied = true;
            }
            _ => {}
        }
        Ok(true)
    }

    fn finish(self) -> io::Result<Option<(Device, BatteryTelemetry)>> {
        if self.selected.is_none() && self.access_denied {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(self.selected)
    }
}

fn discover() -> io::Result<Option<(Device, BatteryTelemetry)>> {
    let list = DeviceList::new()?;
    let mut candidates = Candidates::default();
    for index in 0..MAX_INTERFACES {
        let Some(path) = list.path(index)? else {
            return candidates.finish();
        };
        if !candidates.consider(&path)? {
            return Ok(None);
        }
    }
    if list.path(MAX_INTERFACES)?.is_some() {
        return Ok(None);
    }
    candidates.finish()
}

/// Open the terminated interface path returned by the device list.
#[allow(unsafe_code)]
fn open_device(path: &[u16]) -> io::Result<OwnedHandle> {
    if path.last() != Some(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

struct Device {
    handle: OwnedHandle,
    tag: u32,
    information: BATTERY_INFORMATION,
}

impl Device {
    #[allow(unsafe_code)]
    fn open(path: &[u16]) -> io::Result<Option<Self>> {
        let handle = open_device(path)?;
        // These control codes have fixed POD buffers specified by the battery class API.
        let tag: u32 = unsafe { query(&handle, IOCTL_BATTERY_QUERY_TAG, &0u32) }?;
        if tag == 0 {
            return Ok(None);
        }
        let information = information(&handle, tag)?;
        Ok(
            (information.Capabilities & BATTERY_SYSTEM_BATTERY != 0).then_some(Self {
                handle,
                tag,
                information,
            }),
        )
    }

    #[allow(unsafe_code)]
    fn read(&self) -> io::Result<BatteryTelemetry> {
        let wait = BATTERY_WAIT_STATUS {
            BatteryTag: self.tag,
            ..Default::default()
        };
        // The documented status query uses BATTERY_WAIT_STATUS and returns BATTERY_STATUS.
        let status: BATTERY_STATUS =
            unsafe { query(&self.handle, IOCTL_BATTERY_QUERY_STATUS, &wait) }?;
        Ok(measured(&self.information, &status))
    }
}

#[allow(unsafe_code)]
fn information(handle: &OwnedHandle, tag: u32) -> io::Result<BATTERY_INFORMATION> {
    let request = BATTERY_QUERY_INFORMATION {
        BatteryTag: tag,
        InformationLevel: BatteryInformation,
        AtRate: 0,
    };
    // The information level fixes the output type.
    unsafe { query(handle, IOCTL_BATTERY_QUERY_INFORMATION, &request) }
}

fn charge_percent(remaining: u32, full: u32) -> Option<u8> {
    let divisor = u64::from(full);
    let scaled = u64::from(remaining) * 100 + divisor / 2;
    u8::try_from(scaled.checked_div(divisor)?.min(100)).ok()
}

fn measured(info: &BATTERY_INFORMATION, status: &BATTERY_STATUS) -> BatteryTelemetry {
    let full = known_capacity(info.FullChargedCapacity).filter(|value| *value > 0);
    let remaining = known_capacity(status.Capacity);
    let relative = info.Capabilities & BATTERY_CAPACITY_RELATIVE != 0;
    let wh = |capacity: Option<u32>| capacity.filter(|_| !relative).map(to_base_unit);
    BatteryTelemetry {
        online: Some(status.PowerState & BATTERY_POWER_ON_LINE != 0),
        charging: Some(status.PowerState & BATTERY_CHARGING != 0),
        discharging: Some(status.PowerState & BATTERY_DISCHARGING != 0),
        percent: remaining
            .zip(full)
            .and_then(|(remaining, full)| charge_percent(remaining, full)),
        remaining_wh: wh(remaining),
        full_wh: wh(full),
        design_wh: wh(known_capacity(info.DesignedCapacity)),
        voltage: (status.Voltage != BATTERY_UNKNOWN_VOLTAGE).then(|| to_base_unit(status.Voltage)),
        rate_w: (!relative && status.Rate != BATTERY_UNKNOWN_RATE.cast_signed())
            .then(|| f64::from(status.Rate) / 1000.0),
    }
}

fn known_capacity(value: u32) -> Option<u32> {
    (value != BATTERY_UNKNOWN_CAPACITY).then_some(value)
}

fn to_base_unit(value: u32) -> f64 {
    f64::from(value) / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_rounds_half_up_and_handles_large_or_invalid_capacities() {
        assert_eq!(charge_percent(1, 8), Some(13));
        assert_eq!(charge_percent(1, 0), None);
        assert_eq!(charge_percent(u32::MAX - 1, u32::MAX - 2), Some(100));
        assert_eq!(charge_percent(4, 9), Some(44));
    }
    fn relative_sample() -> BatteryTelemetry {
        let information = BATTERY_INFORMATION {
            FullChargedCapacity: 100,
            DesignedCapacity: BATTERY_UNKNOWN_CAPACITY,
            Capabilities: BATTERY_SYSTEM_BATTERY | BATTERY_CAPACITY_RELATIVE,
            ..Default::default()
        };
        let status = BATTERY_STATUS {
            Capacity: 76,
            Rate: BATTERY_UNKNOWN_RATE.cast_signed(),
            Voltage: BATTERY_UNKNOWN_VOLTAGE,
            PowerState: BATTERY_DISCHARGING,
        };
        measured(&information, &status)
    }
    #[test]
    fn preserves_relative_and_unknown_battery_measurements() {
        let result = relative_sample();
        assert_eq!(result.percent, Some(76));
        assert_eq!(result.discharging, Some(true));
        assert_eq!(result.full_wh, None);
        assert_eq!(result.remaining_wh, None);
        assert_eq!(result.voltage, None);
        assert_eq!(result.rate_w, None);
    }
}
