use std::{io, path::Path};

use windows::{
    Win32::System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        TaskScheduler::{
            ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_GROUP,
            TASK_RUN_USE_SESSION_ID, TaskScheduler,
        },
        Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BSTR, VariantClear},
    },
    core::{BSTR, HRESULT},
};

use crate::com::Apartment;

pub const NAME: &str = "KobaProduction.PCManager.Session";

pub struct Task {
    root: ITaskFolder,
    name: &'static str,
    _apartment: Apartment,
}

impl Task {
    pub fn connect(name: &'static str) -> io::Result<Self> {
        let apartment = Apartment::enter()?;
        let root = scheduler_root(&apartment)?;
        Ok(Self {
            root,
            name,
            _apartment: apartment,
        })
    }

    #[allow(unsafe_code)]
    pub fn snapshot(&self) -> io::Result<Option<BSTR>> {
        // Capture the complete task definition for rollback before modifying it.
        unsafe {
            match self.root.GetTask(&BSTR::from(self.name)) {
                Ok(task) => task.Xml().map(Some).map_err(io::Error::other),
                Err(error) if missing(&error) => Ok(None),
                Err(error) => Err(io::Error::other(error)),
            }
        }
    }

    #[allow(unsafe_code)]
    pub fn disable(&self) -> io::Result<()> {
        // A disabled logon trigger cannot start a second session during the swap.
        unsafe {
            match self.root.GetTask(&BSTR::from(self.name)) {
                Ok(task) => task
                    .SetEnabled(windows::Win32::Foundation::VARIANT_BOOL(0))
                    .map_err(io::Error::other),
                Err(error) if missing(&error) => Ok(()),
                Err(error) => Err(io::Error::other(error)),
            }
        }
    }

    pub fn register(&self, bin: &Path) -> io::Result<()> {
        let executable = xml_escape(&bin.join("pc-manager-session.exe").to_string_lossy());
        let bin = xml_escape(&bin.to_string_lossy());
        let xml = format!(
            r#"<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<RegistrationInfo><Author>Koba Production</Author><Description>Koba PC Manager session</Description></RegistrationInfo>
<Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
<Principals><Principal id="User"><GroupId>S-1-5-32-545</GroupId><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
<AllowHardTerminate>false</AllowHardTerminate><StartWhenAvailable>true</StartWhenAvailable>
<RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable><Enabled>true</Enabled>
<RunOnlyIfIdle>false</RunOnlyIfIdle><ExecutionTimeLimit>PT0S</ExecutionTimeLimit></Settings>
<Actions Context="User"><Exec><Command>{executable}</Command><Arguments>--with-tray</Arguments><WorkingDirectory>{bin}</WorkingDirectory></Exec></Actions></Task>"#
        );
        self.write(&BSTR::from(xml))
    }

    #[allow(unsafe_code)]
    fn write(&self, xml: &BSTR) -> io::Result<()> {
        let empty = VARIANT::default();
        let group = GroupPrincipal::users();
        // The group principal runs interactively as the signed-in user without elevation.
        let result = unsafe {
            self.root.RegisterTask(
                &BSTR::from(self.name),
                xml,
                TASK_CREATE_OR_UPDATE.0,
                &group.0,
                &empty,
                TASK_LOGON_GROUP,
                &empty,
            )
        };
        result.map(|_| ()).map_err(io::Error::other)
    }

    #[allow(unsafe_code)]
    pub fn start_console_session(&self) -> io::Result<bool> {
        // Task Scheduler resolves the user logged on to this validated Windows session.
        unsafe {
            let Some(session) = active_console() else {
                return Ok(false);
            };
            let task = self
                .root
                .GetTask(&BSTR::from(self.name))
                .map_err(io::Error::other)?;
            task.RunEx(
                &VARIANT::default(),
                TASK_RUN_USE_SESSION_ID.0,
                session,
                &BSTR::new(),
            )
            .map_err(io::Error::other)?;
            Ok(is_caller_session(session))
        }
    }

    pub fn restore(&self, previous: Option<&BSTR>) -> io::Result<()> {
        previous.map_or_else(|| self.remove(), |xml| self.write(xml))
    }

    #[allow(unsafe_code)]
    pub fn remove(&self) -> io::Result<()> {
        match unsafe { self.root.DeleteTask(&BSTR::from(self.name), 0) } {
            Ok(()) => Ok(()),
            Err(error) if missing(&error) => Ok(()),
            Err(error) => Err(io::Error::other(error)),
        }
    }
}

#[allow(unsafe_code)]
fn scheduler_root(_apartment: &Apartment) -> io::Result<ITaskFolder> {
    let empty = VARIANT::default();
    // Task Scheduler is a local typed COM service.
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)
            .map_err(io::Error::other)?;
        service
            .Connect(&empty, &empty, &empty, &empty)
            .map_err(io::Error::other)?;
        service
            .GetFolder(&BSTR::from("\\"))
            .map_err(io::Error::other)
    }
}

struct GroupPrincipal(VARIANT);

impl GroupPrincipal {
    fn users() -> Self {
        Self(VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_BSTR,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: VARIANT_0_0_0 {
                        bstrVal: std::mem::ManuallyDrop::new(BSTR::from("S-1-5-32-545")),
                    },
                }),
            },
        })
    }
}

impl Drop for GroupPrincipal {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // Release the SID string owned by the VT_BSTR variant.
        let _ = unsafe { VariantClear(&raw mut self.0) };
    }
}

#[allow(unsafe_code)]
fn active_console() -> Option<i32> {
    let id = unsafe { windows_sys::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId() };
    i32::try_from(id).ok().filter(|id| *id != 0)
}

#[allow(unsafe_code)]
fn is_caller_session(session: i32) -> bool {
    let mut caller_session = 0;
    let found = unsafe {
        windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(
            std::process::id(),
            &raw mut caller_session,
        )
    };
    found != 0 && caller_session == session.cast_unsigned()
}

fn missing(error: &windows::core::Error) -> bool {
    error.code() == HRESULT(0x8007_0002_u32.cast_signed())
}

fn xml_escape(path: &str) -> String {
    path.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
