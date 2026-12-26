use std::mem::size_of;

use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{GetActiveProcessorGroupCount, GetSystemTimes},
    },
};

use application::session::remote_status::{Memory, SystemMetrics as Snapshot};
use num_traits::ToPrimitive;
#[derive(Default)]
pub struct SystemTelemetry {
    previous: Option<Times>,
}

impl SystemTelemetry {
    pub fn sample(&mut self) -> Snapshot {
        let current = times();
        let cpu_percent = self
            .previous
            .zip(current)
            .and_then(|(previous, current)| utilization(previous, current));
        self.previous = current;
        Snapshot {
            cpu_percent,
            memory: memory(),
        }
    }
}

#[derive(Clone, Copy)]
struct Times {
    idle: u64,
    kernel: u64,
    user: u64,
}

fn utilization(previous: Times, current: Times) -> Option<f64> {
    let idle = current.idle.checked_sub(previous.idle)?;
    let kernel = current.kernel.checked_sub(previous.kernel)?;
    let user = current.user.checked_sub(previous.user)?;
    let total = kernel.checked_add(user)?;
    let busy = total.checked_sub(idle)?;
    if total == 0 {
        return None;
    }
    Some(100.0 * busy.to_f64()? / total.to_f64()?)
}

#[allow(unsafe_code)]
fn times() -> Option<Times> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // GetSystemTimes is system-wide only for one processor group.
    unsafe {
        if GetActiveProcessorGroupCount() != 1
            || GetSystemTimes(&raw mut idle, &raw mut kernel, &raw mut user) == 0
        {
            return None;
        }
    }
    let ticks =
        |value: FILETIME| (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime);
    Some(Times {
        idle: ticks(idle),
        kernel: ticks(kernel),
        user: ticks(user),
    })
}

#[allow(unsafe_code)]
fn memory() -> Option<Memory> {
    let mut sample = MEMORYSTATUSEX {
        dwLength: u32::try_from(size_of::<MEMORYSTATUSEX>()).ok()?,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&raw mut sample) } == 0 {
        return None;
    }
    Memory::from_available(sample.ullTotalPhys, sample.ullAvailPhys)
}

#[test]
fn rejects_reset_cpu_counters_and_zero_duration() {
    let initial = Times {
        idle: 5,
        kernel: 10,
        user: 5,
    };
    assert_eq!(utilization(initial, initial), None);
    let next = Times {
        idle: 10,
        kernel: 15,
        user: 10,
    };
    assert_eq!(utilization(initial, next), Some(50.0));
    assert_eq!(utilization(next, initial), None);
}
