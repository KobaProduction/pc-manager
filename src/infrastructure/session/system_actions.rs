use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};

use domain::controls::Outcome;
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_NO_TOKEN, ERROR_PRIVILEGE_NOT_HELD, ERROR_SUCCESS,
        ERROR_TIMEOUT, GetLastError, SetLastError,
    },
    Security::{
        AdjustTokenPrivileges, DuplicateTokenEx, LookupPrivilegeValueW, RevertToSelf,
        SE_PRIVILEGE_ENABLED, SecurityImpersonation, TOKEN_ADJUST_PRIVILEGES, TOKEN_DUPLICATE,
        TOKEN_IMPERSONATE, TOKEN_PRIVILEGES, TOKEN_QUERY, TokenImpersonation,
    },
    System::{
        Shutdown::{
            EWX_POWEROFF, ExitWindowsEx, LockWorkStation, SHTDN_REASON_FLAG_PLANNED,
            SHTDN_REASON_MAJOR_APPLICATION, SHTDN_REASON_MINOR_OTHER,
        },
        Threading::{
            GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken, SetThreadToken,
        },
    },
};

#[allow(unsafe_code)]
pub fn lock() -> Outcome {
    // The resident user session requests its own lock screen.
    if unsafe { LockWorkStation() } != 0 {
        Outcome::Accepted
    } else {
        native_failure()
    }
}

#[allow(unsafe_code)]
pub fn sleep() -> Outcome {
    let Ok(_identity) = ShutdownIdentity::enter() else {
        return Outcome::Denied;
    };
    // SAFETY: request ordinary sleep, respecting wake events and application state.
    if unsafe { windows_sys::Win32::System::Power::SetSuspendState(false, false, false) } {
        Outcome::Accepted
    } else {
        native_failure()
    }
}

#[allow(unsafe_code)]
pub fn shutdown() -> Outcome {
    let Ok(_identity) = ShutdownIdentity::enter() else {
        return Outcome::Denied;
    };
    // The planned shutdown lets applications save work and does not force any process to close.
    if unsafe {
        ExitWindowsEx(
            EWX_POWEROFF,
            SHTDN_REASON_MAJOR_APPLICATION | SHTDN_REASON_MINOR_OTHER | SHTDN_REASON_FLAG_PLANNED,
        )
    } != 0
    {
        Outcome::Accepted
    } else {
        native_failure()
    }
}

#[allow(unsafe_code)]
fn native_failure() -> Outcome {
    // Invoke immediately after a failed Win32 command.
    match unsafe { GetLastError() } {
        ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD => Outcome::Denied,
        ERROR_TIMEOUT => Outcome::TimedOut,
        _ => Outcome::Failed,
    }
}

struct ShutdownIdentity {
    previous: Option<OwnedHandle>,
}

impl ShutdownIdentity {
    #[allow(unsafe_code)]
    fn enter() -> Result<Self, ()> {
        // Enable the shutdown right only on a duplicated impersonation token.
        let temporary = duplicate_process_token()?;
        enable_shutdown(&temporary)?;
        let previous = thread_token()?;
        if unsafe { SetThreadToken(ptr::null(), temporary.as_raw_handle()) } == 0 {
            return Err(());
        }
        Ok(Self { previous })
    }
}

#[allow(unsafe_code)]
fn process_token() -> Result<OwnedHandle, ()> {
    unsafe {
        let mut original = ptr::null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &raw mut original,
        ) == 0
        {
            return Err(());
        }
        Ok(OwnedHandle::from_raw_handle(original))
    }
}

#[allow(unsafe_code)]
fn duplicate_process_token() -> Result<OwnedHandle, ()> {
    let original = process_token()?;
    unsafe {
        let mut temporary = ptr::null_mut();
        if DuplicateTokenEx(
            original.as_raw_handle(),
            TOKEN_IMPERSONATE | TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
            ptr::null(),
            SecurityImpersonation,
            TokenImpersonation,
            &raw mut temporary,
        ) == 0
        {
            return Err(());
        }
        Ok(OwnedHandle::from_raw_handle(temporary))
    }
}

#[allow(unsafe_code)]
fn shutdown_privilege() -> Result<TOKEN_PRIVILEGES, ()> {
    let mut privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        ..Default::default()
    };
    let name = windows_sys::w!("SeShutdownPrivilege");
    let luid = &raw mut privileges.Privileges[0].Luid;
    if unsafe { LookupPrivilegeValueW(ptr::null(), name, luid) } == 0 {
        return Err(());
    }
    privileges.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    Ok(privileges)
}

#[allow(unsafe_code)]
fn enable_shutdown(temporary: &OwnedHandle) -> Result<(), ()> {
    let privileges = shutdown_privilege()?;
    unsafe {
        SetLastError(ERROR_SUCCESS);
        if AdjustTokenPrivileges(
            temporary.as_raw_handle(),
            0,
            &raw const privileges,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
        ) == 0
            || GetLastError() != ERROR_SUCCESS
        {
            return Err(());
        }
    }
    Ok(())
}

#[allow(unsafe_code)]
fn thread_token() -> Result<Option<OwnedHandle>, ()> {
    unsafe {
        let mut previous = ptr::null_mut();
        if OpenThreadToken(
            GetCurrentThread(),
            TOKEN_IMPERSONATE | TOKEN_QUERY,
            1,
            &raw mut previous,
        ) != 0
        {
            Ok(Some(OwnedHandle::from_raw_handle(previous)))
        } else if GetLastError() == ERROR_NO_TOKEN {
            Ok(None)
        } else {
            Err(())
        }
    }
}

impl Drop for ShutdownIdentity {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        let previous = self
            .previous
            .as_ref()
            .map_or(ptr::null_mut(), AsRawHandle::as_raw_handle);
        // A worker must never return to the pool with the temporary identity still installed.
        if unsafe { SetThreadToken(ptr::null(), previous) == 0 && RevertToSelf() == 0 } {
            std::process::abort();
        }
    }
}
