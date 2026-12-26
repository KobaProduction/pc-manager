use std::{mem::size_of, ptr};

use domain::controls::Outcome;
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, LocalFree,
            WIN32_ERROR,
        },
        System::Power::{
            ACCESS_SCHEME, PowerEnumerate, PowerGetActiveScheme, PowerReadFriendlyName,
            PowerSetActiveScheme,
        },
    },
    core::GUID,
};

pub struct PowerSchemes {
    pub active: String,
    pub entries: Vec<(String, String)>,
}

pub fn observe() -> Result<PowerSchemes, Outcome> {
    let active = guid_text(&active()?);
    let entries = enumerate()?
        .into_iter()
        .map(|id| {
            let text = guid_text(&id);
            let label = friendly(&id).unwrap_or_else(|| text.clone());
            (text, label)
        })
        .collect();
    Ok(PowerSchemes { active, entries })
}

pub fn select(requested: &str) -> Outcome {
    let choice = match scheme(requested) {
        Ok(choice) => choice,
        Err(outcome) => return outcome,
    };
    if is_active(&choice) {
        return Outcome::Confirmed;
    }
    let status = activate(&choice);
    if status != ERROR_SUCCESS {
        return map_error(status);
    }
    if is_active(&choice) {
        Outcome::Confirmed
    } else {
        Outcome::Unconfirmed
    }
}

fn scheme(requested: &str) -> Result<GUID, Outcome> {
    enumerate()?
        .into_iter()
        .find(|id| guid_text(id).eq_ignore_ascii_case(requested))
        .ok_or(Outcome::Invalid)
}

fn is_active(choice: &GUID) -> bool {
    active().is_ok_and(|observed| guid_text(&observed) == guid_text(choice))
}

#[allow(unsafe_code)]
fn activate(choice: &GUID) -> WIN32_ERROR {
    unsafe { PowerSetActiveScheme(ptr::null_mut(), choice) }
}

fn enumerate() -> Result<Vec<GUID>, Outcome> {
    let mut entries = Vec::new();
    for index in 0..128 {
        match enumerate_at(index)? {
            Some(scheme) => entries.push(scheme),
            None => return Ok(entries),
        }
    }
    Err(Outcome::Failed)
}

#[allow(unsafe_code)]
fn enumerate_at(index: u32) -> Result<Option<GUID>, Outcome> {
    let mut id = GUID::from_u128(0);
    let mut bytes = u32::try_from(size_of::<GUID>()).map_err(|_| Outcome::Failed)?;
    let buffer = ptr::from_mut(&mut id).cast();
    let result = unsafe {
        PowerEnumerate(
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ACCESS_SCHEME,
            index,
            buffer,
            &raw mut bytes,
        )
    };
    decode_scheme(result, bytes, id)
}

fn decode_scheme(result: WIN32_ERROR, bytes: u32, id: GUID) -> Result<Option<GUID>, Outcome> {
    match result {
        ERROR_NO_MORE_ITEMS => Ok(None),
        ERROR_SUCCESS if bytes as usize == size_of::<GUID>() => Ok(Some(id)),
        other => Err(map_error(other)),
    }
}

#[allow(unsafe_code)]
fn active() -> Result<GUID, Outcome> {
    let mut value = ptr::null_mut();
    // The API allocates the current scheme's GUID in the local allocator.
    let status = unsafe { PowerGetActiveScheme(ptr::null_mut(), &raw mut value) };
    if status != ERROR_SUCCESS || value.is_null() {
        return Err(map_error(status));
    }
    let id = unsafe { value.read() };
    unsafe { LocalFree(value.cast()) };
    Ok(id)
}

#[allow(unsafe_code)]
fn friendly(id: &GUID) -> Option<String> {
    let mut size = friendly_size(id)?;
    let mut buffer = vec![0_u16; (size as usize).div_ceil(2) + 1];
    let data = buffer.as_mut_ptr().cast();
    let status = unsafe {
        PowerReadFriendlyName(
            ptr::null_mut(),
            id,
            ptr::null(),
            ptr::null(),
            data,
            &raw mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = buffer.iter().position(|unit| *unit == 0)?;
    (length != 0).then(|| String::from_utf16_lossy(&buffer[..length]))
}

#[allow(unsafe_code)]
fn friendly_size(id: &GUID) -> Option<u32> {
    let mut size = 0;
    let status = unsafe {
        PowerReadFriendlyName(
            ptr::null_mut(),
            id,
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            &raw mut size,
        )
    };
    (matches!(status, ERROR_SUCCESS | ERROR_MORE_DATA) && (1..=4096).contains(&size))
        .then_some(size)
}

fn guid_text(id: &GUID) -> String {
    let tail = u64::from_be_bytes(id.data4);
    let group = tail >> 48;
    let node = tail & 0x0000_ffff_ffff_ffff;
    format!(
        "{{{:08x}-{:04x}-{:04x}-{group:04x}-{node:012x}}}",
        id.data1, id.data2, id.data3
    )
}

#[test]
fn scheme_key_preserves_windows_guid_byte_order() {
    let id = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
    assert_eq!(guid_text(&id), "{381b4222-f694-41f0-9685-ff5bb260df2e}");
}

fn map_error(status: WIN32_ERROR) -> Outcome {
    if status == ERROR_ACCESS_DENIED {
        Outcome::Denied
    } else {
        Outcome::Failed
    }
}
