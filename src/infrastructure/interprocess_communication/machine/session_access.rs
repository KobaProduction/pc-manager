//! Permit the machine service to validate the image of this resident session.
use std::{io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, HANDLE, LocalFree},
    Security::{
        ACL,
        Authorization::{
            BuildTrusteeWithNameW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo,
            SE_KERNEL_OBJECT, SetEntriesInAclW, SetSecurityInfo,
        },
        DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    },
    System::Threading::{GetCurrentProcess, PROCESS_QUERY_LIMITED_INFORMATION},
};

/// Grant only process identity queries to our own service SID, retaining the existing ACL.
/// # Errors
/// Returns the Windows error if the session ACL cannot be read or updated.
#[allow(unsafe_code)]
pub fn allow_service_identity_check() -> io::Result<()> {
    let mut descriptor = null_mut();
    let mut acl = null_mut();
    // The returned DACL borrows the security descriptor until LocalFree.
    unsafe {
        let process = GetCurrentProcess();
        read_acl(process, &raw mut acl, &raw mut descriptor)?;
        let result = if acl.is_null() {
            Ok(()) // A null DACL already allows the identity query.
        } else {
            extend_acl(process, acl)
        };
        LocalFree(descriptor);
        result
    }
}

#[allow(unsafe_code)]
unsafe fn extend_acl(
    process: windows_sys::Win32::Foundation::HANDLE,
    acl: *mut windows_sys::Win32::Security::ACL,
) -> io::Result<()> {
    let account: Vec<_> = format!("NT SERVICE\\{}\0", super::SERVICE_NAME)
        .encode_utf16()
        .collect();
    let mut entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: PROCESS_QUERY_LIMITED_INFORMATION,
        grfAccessMode: GRANT_ACCESS,
        ..Default::default()
    };
    let mut updated = null_mut();
    // The trustee name lives through SetEntriesInAclW. Windows allocates the merged ACL.
    unsafe {
        BuildTrusteeWithNameW(&raw mut entry.Trustee, account.as_ptr());
        check(SetEntriesInAclW(1, &raw const entry, acl, &raw mut updated))?;
        let result = apply_acl(process, updated);
        LocalFree(updated.cast());
        result
    }
}

fn check(status: u32) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status.cast_signed()))
    }
}

#[allow(unsafe_code)]
unsafe fn read_acl(
    process: HANDLE,
    acl: *mut *mut ACL,
    descriptor: *mut PSECURITY_DESCRIPTOR,
) -> io::Result<()> {
    // The caller supplies live output slots and owns the resulting descriptor.
    unsafe {
        check(GetSecurityInfo(
            process,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null_mut(),
            descriptor,
        ))
    }
}

#[allow(unsafe_code)]
unsafe fn apply_acl(process: HANDLE, acl: *const ACL) -> io::Result<()> {
    // SetSecurityInfo copies the merged DACL before the caller frees it.
    unsafe {
        check(SetSecurityInfo(
            process,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null_mut(),
        ))
    }
}
