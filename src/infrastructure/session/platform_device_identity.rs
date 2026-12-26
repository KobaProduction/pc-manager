use domain::device_identity::valid_board_serial;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(windows)]
use std::ptr;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    System::{
        Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW},
        SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW, GetSystemFirmwareTable},
    },
};

#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn computer_name() -> Option<String> {
    let mut units = [0_u16; 256];
    let mut size = u32::try_from(units.len()).ok()?;
    // Use the DNS host name for the display label.
    if unsafe { GetComputerNameExW(ComputerNameDnsHostname, units.as_mut_ptr(), &raw mut size) }
        == 0
    {
        return None;
    }
    let label = String::from_utf16_lossy(units.get(..size as usize)?);
    let label = label.trim().chars().take(128).collect::<String>();
    (!label.is_empty()).then_some(label)
}

#[cfg(windows)]
pub(crate) fn machine_guid() -> Option<String> {
    let mut value = [0_u16; 128];
    read_guid(&mut value)?;
    let length = value.iter().position(|unit| *unit == 0)?;
    (length > 0)
        .then(|| String::from_utf16(&value[..length]).ok())
        .flatten()
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn read_guid(value: &mut [u16]) -> Option<()> {
    let key = windows::core::w!("SOFTWARE\\Microsoft\\Cryptography");
    let name = windows::core::w!("MachineGuid");
    let mut size = u32::try_from(std::mem::size_of_val(value)).ok()?;
    // Read the OS machine identity without exposing the raw value.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    (result == ERROR_SUCCESS).then_some(())
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn board_serial() -> Option<String> {
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if !(8..=1_048_576).contains(&size) {
        return None;
    }
    let mut bytes = vec![0u8; size as usize];
    let actual = unsafe { GetSystemFirmwareTable(RSMB, 0, bytes.as_mut_ptr().cast(), size) };
    if actual != size {
        return None;
    }
    smbios_serial(&bytes)
}

#[cfg(windows)]
fn smbios_table(bytes: &[u8]) -> Option<&[u8]> {
    let length = usize::try_from(u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?)).ok()?;
    bytes.get(8..8usize.checked_add(length)?)
}

#[cfg(windows)]
fn smbios_serial(bytes: &[u8]) -> Option<String> {
    let mut table = smbios_table(bytes)?;
    while table.len() >= 4 {
        let kind = table[0];
        let field_len = usize::from(table[1]);
        if field_len < 4 || kind == 127 {
            return None;
        }
        let (fields, tail) = table.split_at_checked(field_len)?;
        let end = tail.windows(2).position(|pair| pair == [0, 0])?;
        if kind == 2
            && let Some(value) = serial_field(fields, &tail[..end])
        {
            return Some(value);
        }
        table = tail.get(end + 2..)?;
    }
    None
}

#[cfg(windows)]
fn serial_field(fields: &[u8], strings: &[u8]) -> Option<String> {
    let index = usize::from(fields.get(7)?.checked_sub(1)?);
    let bytes = strings.split(|b| *b == 0).nth(index)?;
    let serial = String::from_utf8_lossy(bytes).trim().to_owned();
    valid_board_serial(&serial).then_some(serial)
}

#[cfg(target_os = "linux")]
pub(crate) fn board_serial() -> Option<String> {
    let value = std::fs::read_to_string(Path::new("/sys/class/dmi/id/board_serial")).ok()?;
    let value = value.trim();
    valid_board_serial(value).then(|| value.to_owned())
}
#[cfg(target_os = "linux")]
pub(crate) fn computer_name() -> Option<String> {
    std::fs::read_to_string(Path::new("/proc/sys/kernel/hostname"))
        .ok()
        .map(|name| name.trim().chars().take(128).collect())
        .filter(|name: &String| !name.is_empty())
}

#[cfg(target_os = "linux")]
pub(crate) fn machine_guid() -> Option<String> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .into_iter()
        .find_map(|file| {
            std::fs::read_to_string(Path::new(file))
                .ok()
                .and_then(|id| {
                    let id = id.trim();
                    (id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                        .then(|| id.to_owned())
                })
        })
}

pub(crate) struct Machine;

impl ::application::session::device_identity::MachineIdentitySource for Machine {
    fn machine_guid(&self) -> Option<String> {
        machine_guid()
    }
    fn board_serial(&self) -> Option<String> {
        board_serial()
    }
    fn computer_name(&self) -> Option<String> {
        computer_name()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::smbios_serial;
    fn firmware(table: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 4];
        bytes.extend(u32::try_from(table.len()).unwrap().to_le_bytes());
        bytes.extend(table);
        bytes
    }

    #[test]
    fn smbios_skips_invalid_candidates_but_stops_at_end_of_table() {
        let mut table = b"\x02\x08\0\0\0\0\0\x01unknown\0\0".to_vec();
        table.extend(b"\x02\x08\0\0\0\0\0\x02brand\0 serial-001 \0\0");
        assert_eq!(
            smbios_serial(&firmware(&table)).as_deref(),
            Some("serial-001")
        );
        table[0] = 127;
        assert_eq!(smbios_serial(&firmware(&table)), None);
    }

    #[test]
    fn smbios_rejects_truncated_headers_and_unterminated_strings() {
        assert_eq!(smbios_serial(&[0; 7]), None);
        assert_eq!(smbios_serial(&firmware(&[2, 12, 0, 0])), None);
        assert_eq!(
            smbios_serial(&firmware(b"\x02\x08\0\0\0\0\0\x01serial\0")),
            None
        );
    }
}
