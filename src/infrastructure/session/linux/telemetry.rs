use std::{fs, path::Path};

use domain::{BatteryTelemetry, Observation};

use application::session::remote_status::{Memory, SystemMetrics as Snapshot};
use num_traits::ToPrimitive;
#[derive(Default)]
pub struct SystemTelemetry {
    previous: Option<(u64, u64)>,
}

impl SystemTelemetry {
    pub fn sample(&mut self) -> Snapshot {
        let current = counters();
        let cpu_percent =
            self.previous
                .zip(current)
                .and_then(|((used, total), (next_used, next_total))| {
                    let total = next_total.checked_sub(total)?;
                    let used = next_used.checked_sub(used)?;
                    if total == 0 || used > total {
                        return None;
                    }
                    Some(100.0 * used.to_f64()? / total.to_f64()?)
                });
        self.previous = current;
        Snapshot {
            cpu_percent,
            memory: memory(),
        }
    }
}

fn counters() -> Option<(u64, u64)> {
    let data = fs::read_to_string("/proc/stat").ok()?;
    let mut fields = data.lines().next()?.split_ascii_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let values: Vec<u64> = fields
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    cpu_ticks(&values)
}

fn cpu_ticks(values: &[u64]) -> Option<(u64, u64)> {
    let idle = values.get(3)?.checked_add(*values.get(4)?)?;
    // guest time is already counted in user and nice by the kernel.
    let total = values
        .iter()
        .try_fold(0_u64, |sum, &value| sum.checked_add(value))?;
    Some((total.checked_sub(idle)?, total))
}

fn memory() -> Option<Memory> {
    let fields = fs::read_to_string("/proc/meminfo").ok()?;
    Memory::from_available(
        memory_bytes(&fields, "MemTotal")?,
        memory_bytes(&fields, "MemAvailable")?,
    )
}

fn memory_bytes(fields: &str, key: &str) -> Option<u64> {
    let value = fields
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| *name == key)?
        .1;
    value
        .split_ascii_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

pub fn battery() -> Observation<BatteryTelemetry> {
    let root = Path::new("/sys/class/power_supply");
    let supplies = match fs::read_dir(root) {
        Ok(supplies) => supplies,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Observation::Unsupported;
        }
        Err(_) => return Observation::Unavailable,
    };
    let Some(Supplies { packs, online }) = supplies_state(supplies) else {
        return Observation::Unavailable;
    };
    let path = match packs.as_slice() {
        [] => return Observation::Unsupported,
        [path] => path,
        _ => return Observation::Unverified,
    };
    Observation::Ready(telemetry(path, online))
}

struct Supplies {
    packs: Vec<std::path::PathBuf>,
    online: Option<bool>,
}

fn supplies_state(supplies: fs::ReadDir) -> Option<Supplies> {
    let mut packs = Vec::new();
    let mut online = None;
    for supply in supplies {
        let path = supply.ok()?.path();
        let kind = read(&path, "type")?;
        if kind == "Battery" {
            if read(&path, "present").as_deref() != Some("0") {
                packs.push(path);
            }
        } else if let Some(value) = boolean(&path, "online") {
            online = Some(online.unwrap_or(false) || value);
        }
    }
    Some(Supplies { packs, online })
}

fn telemetry(path: &Path, online: Option<bool>) -> BatteryTelemetry {
    let status = read(path, "status");
    let active = status
        .as_deref()
        .filter(|value| matches!(*value, "Charging" | "Discharging" | "Not charging" | "Full"));
    let voltage = number(path, "voltage_now").map(|value| value / 1_000_000.0);
    BatteryTelemetry {
        online,
        charging: active.map(|state| state == "Charging"),
        discharging: active.map(|state| state == "Discharging"),
        voltage,
        rate_w: power(path, voltage, active),
        percent: capacity(path),
        remaining_wh: energy(path, "energy_now"),
        full_wh: energy(path, "energy_full"),
        design_wh: energy(path, "energy_full_design"),
    }
}

fn capacity(path: &Path) -> Option<u8> {
    read(path, "capacity")
        .and_then(|value| value.parse::<u8>().ok())
        .filter(|value| *value <= 100)
}
fn power(path: &Path, voltage: Option<f64>, active: Option<&str>) -> Option<f64> {
    number(path, "power_now")
        .map(|value| (value / 1_000_000.0).abs())
        .or_else(|| {
            number(path, "current_now")
                .zip(voltage)
                .map(|(value, voltage)| (voltage * value / 1_000_000.0).abs())
        })
        .zip(active)
        .map(|(watts, status)| {
            if status == "Discharging" {
                -watts
            } else {
                watts
            }
        })
}

fn energy(path: &Path, key: &str) -> Option<f64> {
    number(path, key)
        .filter(|value| *value >= 0.0)
        .map(|value| value / 1_000_000.0)
}

fn read(path: &Path, key: &str) -> Option<String> {
    let value = fs::read_to_string(path.join(key)).ok()?;
    Some(value.trim().to_owned())
}

fn boolean(path: &Path, key: &str) -> Option<bool> {
    match read(path, key)?.as_str() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn number(path: &Path, key: &str) -> Option<f64> {
    let value = read(path, key)?.parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}
