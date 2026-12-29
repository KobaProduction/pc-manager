//! Per-user device keys. Only the resident session decrypts this file.
use interprocess_communication::integrations::PhoneDevice;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::Path,
    ptr,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Entry {
    pub device: PhoneDevice,
    pub key: String,
}

pub(super) fn load(path: &Path) -> io::Result<Vec<Entry>> {
    let sealed = match std::fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let bytes = transform(sealed, false)?;
    let entries: Vec<Entry> = serde_json::from_slice(&bytes)?;
    if entries.len() > 32
        || entries
            .iter()
            .any(|e| !phone_protocol::valid_id(&e.device.id) || e.key.len() != 64)
    {
        return Err(io::Error::other("invalid paired devices"));
    }
    Ok(entries)
}

pub(super) fn save(path: &Path, entries: &[Entry]) -> io::Result<()> {
    let protected = transform(serde_json::to_vec(entries)?, true)?;
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    temporary.write_all(&protected)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[allow(unsafe_code)]
fn transform(mut data: Vec<u8>, seal: bool) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data
            .len()
            .try_into()
            .map_err(|_| io::ErrorKind::InvalidInput)?,
        pbData: data.as_mut_ptr(),
    };
    let mut blob = CRYPT_INTEGER_BLOB::default();
    let ok = apply_dpapi(&input, &mut blob, seal);
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // DPAPI owns the returned buffer until it is released with LocalFree.
    unsafe {
        let bytes = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        LocalFree(blob.pbData.cast());
        Ok(bytes)
    }
}

#[allow(unsafe_code)]
fn apply_dpapi(input: &CRYPT_INTEGER_BLOB, out: &mut CRYPT_INTEGER_BLOB, seal: bool) -> i32 {
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    let description = ptr::null_mut();
    let entropy = ptr::null();
    let reserved = ptr::null();
    let prompt = ptr::null();
    // The input slice stays alive throughout the synchronous current-user DPAPI call.
    unsafe {
        if seal {
            CryptProtectData(input, ptr::null(), entropy, reserved, prompt, flags, out)
        } else {
            CryptUnprotectData(input, description, entropy, reserved, prompt, flags, out)
        }
    }
}
