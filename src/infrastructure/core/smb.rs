use std::io;

use domain::device_profile::DeviceProfile;

const RSMB: u32 = u32::from_be_bytes(*b"RSMB");

pub fn read() -> io::Result<DeviceProfile> {
    parse(&native_table()?)
}

#[allow(unsafe_code)]
fn native_table_size() -> io::Result<u32> {
    use std::ptr;
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
    // The null buffer requests the size of the read-only raw SMBIOS table.
    let len = unsafe { GetSystemFirmwareTable(RSMB, 0, ptr::null_mut(), 0) };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len > 1024 * 1024 {
        return Err(bad_table());
    }
    Ok(len)
}

#[allow(unsafe_code)]
fn native_table() -> io::Result<Vec<u8>> {
    use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
    let len = native_table_size()?;
    let mut buffer = vec![0_u8; len as usize];
    // The initialized allocation provides the complete writable range.
    let actual = unsafe { GetSystemFirmwareTable(RSMB, 0, buffer.as_mut_ptr().cast(), len) };
    if actual == 0 {
        return Err(io::Error::last_os_error());
    }
    if actual > len {
        return Err(bad_table());
    }
    buffer.truncate(actual as usize);
    Ok(buffer)
}

fn parse(data: &[u8]) -> io::Result<DeviceProfile> {
    let raw: [u8; 4] = data
        .get(4..8)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(bad_table)?;
    let length = usize::try_from(u32::from_le_bytes(raw)).map_err(|_| bad_table())?;
    let table = data
        .get(8..)
        .and_then(|body| body.get(..length))
        .filter(|table| !table.is_empty())
        .ok_or_else(bad_table)?;
    let mut profile = DeviceProfile::default();
    parse_structures(&mut profile, table)?;
    Ok(profile)
}

fn parse_structures(profile: &mut DeviceProfile, mut table: &[u8]) -> io::Result<()> {
    while !table.is_empty() {
        let (fields, strings, rest) = structure(table)?;
        if fields[0] == 127 {
            return Ok(());
        }
        observe_structure(profile, fields, strings);
        table = rest;
    }
    Ok(())
}

type Structure<'a> = (&'a [u8], &'a [u8], &'a [u8]);

fn structure(table: &[u8]) -> io::Result<Structure<'_>> {
    let length = table
        .get(1)
        .copied()
        .map(usize::from)
        .filter(|length| *length >= 4)
        .ok_or_else(bad_table)?;
    let (fields, tail) = table.split_at_checked(length).ok_or_else(bad_table)?;
    let end = tail
        .windows(2)
        .position(|pair| pair == [0, 0])
        .ok_or_else(bad_table)?;
    Ok((fields, &tail[..end], &tail[end + 2..]))
}

fn observe_structure(profile: &mut DeviceProfile, fields: &[u8], strings: &[u8]) {
    match (fields[0], fields.len()) {
        (0, 9..) => {
            observe_bios(profile, fields, strings);
        }
        (1, 6..) => {
            profile.manufacturer = text(strings, fields[4]);
            profile.model = text(strings, fields[5]);
        }
        (2, 6..) => profile.board_model = text(strings, fields[5]),
        _ => {}
    }
}

fn observe_bios(profile: &mut DeviceProfile, fields: &[u8], strings: &[u8]) {
    profile.bios_vendor = text(strings, fields[4]);
    profile.bios_version = text(strings, fields[5]);
    profile.bios_date = text(strings, fields[8]);
    if let Some([major, minor]) = fields.get(22..24)
        && *major != 0xff
        && *minor != 0xff
    {
        profile.controller_version = format!("{major}.{minor}");
    }
}

fn text(strings: &[u8], position: u8) -> String {
    usize::from(position)
        .checked_sub(1)
        .and_then(|index| strings.split(|byte| *byte == 0).nth(index))
        .map_or_else(String::new, |field| {
            String::from_utf8_lossy(field)
                .chars()
                .map(|code| if code.is_control() { '?' } else { code })
                .collect()
        })
}

fn bad_table() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid RawSMBIOSData table")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(table: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0, 3, 2, 0];
        bytes.extend((u32::try_from(table.len()).unwrap()).to_le_bytes());
        bytes.extend(table);
        bytes
    }

    #[test]
    fn observes_only_profile_fields_in_properly_delimited_records() {
        let mut table = vec![
            0, 24, 0, 0, 1, 2, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 7,
        ];
        table.extend(b"Vendor\0TestFirmware\x0001/12/2024\0\0");
        table.extend([1, 8, 1, 0, 1, 2, 0, 3]);
        table.extend(b"Vendor\0Notebook\0private-serial\0\0");
        table.extend([2, 6, 2, 0, 1, 2]);
        table.extend(b"Vendor\0Board-1\0\0");
        table.extend([127, 4, 0xff, 0xff, 0, 0]);
        let observed = parse(&envelope(&table)).unwrap();
        assert_eq!(observed.manufacturer, "Vendor");
        assert_eq!(observed.model, "Notebook");
        assert_eq!(observed.board_model, "Board-1");
        assert_eq!(observed.bios_version, "TestFirmware");
        assert_eq!(observed.controller_version, "1.7");
        assert!(!format!("{observed:?}").contains("private-serial"));
    }

    #[test]
    fn rejects_bad_envelopes_and_malformed_structures() {
        assert!(parse(&[0; 7]).is_err());
        assert!(parse(&envelope(&[1, 2, 0, 0, 0, 0])).is_err());
        assert!(parse(&envelope(&[1, 4, 0, 0, 0])).is_err());
        let mut truncated = envelope(&[127, 4, 0xff, 0xff, 0, 0]);
        truncated.pop();
        assert!(parse(&truncated).is_err());
    }
}
