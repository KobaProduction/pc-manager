use interprocess_communication::installed::machine_policy_directory;
use std::io;
use std::{os::windows::ffi::OsStrExt, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, LocalFree},
    Security::{
        ACL,
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
            SetNamedSecurityInfoW,
        },
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR,
    },
};

pub(super) fn protect_policy() -> io::Result<()> {
    let path = machine_policy_directory()?;
    std::fs::create_dir_all(&path)?;
    for ancestor in path.ancestors().take(3) {
        crate::payload::directory(ancestor)?;
    }
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    Descriptor::new()?.apply(&path)
}

struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    #[allow(unsafe_code)]
    fn new() -> io::Result<Self> {
        let sddl = windows_sys::w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;LS)");
        let mut descriptor = ptr::null_mut();
        // Windows allocates the descriptor on success. Drop releases it with LocalFree.
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl,
                SDDL_REVISION_1,
                &raw mut descriptor,
                ptr::null_mut(),
            )
        };
        if converted == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    #[allow(unsafe_code)]
    fn dacl(&self) -> io::Result<*mut ACL> {
        let mut acl = ptr::null_mut();
        let mut present = 0;
        let mut defaulted = 0;
        let found = unsafe {
            GetSecurityDescriptorDacl(self.0, &raw mut present, &raw mut acl, &raw mut defaulted)
        };
        if found == 0 || present == 0 || acl.is_null() {
            return Err(io::Error::other(
                "could not initialize machine policy permissions",
            ));
        }
        Ok(acl)
    }

    #[allow(unsafe_code)]
    fn apply(&self, path: &[u16]) -> io::Result<()> {
        let acl = self.dacl()?;
        // The path is NUL terminated by protect_policy. The ACL lives inside self.
        let status = unsafe {
            SetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                acl,
                ptr::null_mut(),
            )
        };
        match status {
            ERROR_SUCCESS => Ok(()),
            code => Err(io::Error::from_raw_os_error(code.cast_signed())),
        }
    }
}

impl Drop for Descriptor {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn machine_policy_has_an_explicit_access_list() -> std::io::Result<()> {
        let descriptor = super::Descriptor::new()?;
        assert!(!descriptor.dacl()?.is_null());
        Ok(())
    }
}
