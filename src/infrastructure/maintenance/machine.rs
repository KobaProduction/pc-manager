use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use domain::BuildIdentity;
use interprocess_communication::machine::MachineClient;
use windows_service::{
    service::{
        Service, ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType, ServiceState,
        ServiceType,
    },
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE};

#[path = "machine_policy.rs"]
mod machine_policy;

const BINARY: &str = "pc-manager-core.exe";
pub struct Host {
    manager: ServiceManager,
    name: &'static str,
}

pub struct Previous {
    binary: PathBuf,
    start_type: ServiceStartType,
    running: bool,
}

impl Host {
    pub fn connect(name: &'static str) -> io::Result<Self> {
        let manager = ServiceManager::local_computer(
            None::<&str>,
            ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
        )
        .map_err(io::Error::other)?;
        Ok(Self { manager, name })
    }

    fn service(&self) -> io::Result<Option<Service>> {
        match self.manager.open_service(
            self.name,
            ServiceAccess::QUERY_CONFIG
                | ServiceAccess::CHANGE_CONFIG
                | ServiceAccess::QUERY_STATUS
                | ServiceAccess::START
                | ServiceAccess::STOP
                | ServiceAccess::DELETE,
        ) {
            Ok(service) => Ok(Some(service)),
            Err(windows_service::Error::Winapi(error))
                if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST.cast_signed()) =>
            {
                Ok(None)
            }
            Err(error) => Err(io::Error::other(error)),
        }
    }

    pub fn snapshot(&self, bin: &Path) -> io::Result<Option<Previous>> {
        self.snapshot_binary(bin.join(BINARY))
    }

    pub fn snapshot_binary(&self, binary: PathBuf) -> io::Result<Option<Previous>> {
        let Some(service) = self.service()? else {
            return Ok(None);
        };
        let config = service.query_config().map_err(io::Error::other)?;
        validate_command(&binary, &config.executable_path)?;
        let running = service
            .query_status()
            .map_err(io::Error::other)?
            .current_state
            != ServiceState::Stopped;
        Ok(Some(Previous {
            binary,
            start_type: config.start_type,
            running,
        }))
    }

    pub fn stop(&self) -> io::Result<()> {
        if let Some(service) = self.service()? {
            stop(&service)?;
        }
        Ok(())
    }

    pub fn resume(&self, previous: &Previous) -> io::Result<()> {
        if !previous.running {
            return Ok(());
        }
        let service = self
            .service()?
            .ok_or_else(|| io::Error::other("previous service disappeared"))?;
        let status = service.query_status().map_err(io::Error::other)?;
        if status.current_state == ServiceState::Stopped {
            service.start::<&str>(&[]).map_err(io::Error::other)?;
        }
        wait(&service, ServiceState::Running)
    }

    pub fn restart_existing(&self) -> io::Result<()> {
        let service = self
            .service()?
            .ok_or_else(|| io::Error::other("the machine service is not registered"))?;
        self.stop()?;
        service.start::<&str>(&[]).map_err(io::Error::other)?;
        wait(&service, ServiceState::Running)
    }

    pub fn register(
        &self,
        bin: &Path,
        identity: &BuildIdentity,
        previous: Option<&Previous>,
    ) -> io::Result<bool> {
        machine_policy::protect_policy()?;
        let start_type = previous.map_or(ServiceStartType::AutoStart, |old| old.start_type);
        let service = self.configure(&bin.join(BINARY), start_type)?;
        if previous.is_some_and(|old| !old.running) {
            return Ok(false);
        }
        service.start::<&str>(&[]).map_err(io::Error::other)?;
        wait(&service, ServiceState::Running)?;
        confirm_identity(identity)?;
        Ok(true)
    }

    fn definition(&self, binary: &Path, start_type: ServiceStartType) -> ServiceInfo {
        ServiceInfo {
            name: self.name.into(),
            display_name: "Koba PC Manager Service".into(),
            service_type: ServiceType::OWN_PROCESS,
            start_type,
            error_control: ServiceErrorControl::Normal,
            executable_path: binary.to_owned(),
            launch_arguments: vec!["--service".into()],
            dependencies: Vec::new(),
            account_name: Some("NT AUTHORITY\\LocalService".into()),
            account_password: None,
        }
    }

    fn configure(&self, binary: &Path, start_type: ServiceStartType) -> io::Result<Service> {
        let config = self.definition(binary, start_type);
        if let Some(service) = self.service()? {
            service.change_config(&config).map_err(io::Error::other)?;
            return Ok(service);
        }
        self.manager
            .create_service(&config, ServiceAccess::QUERY_STATUS | ServiceAccess::START)
            .map_err(io::Error::other)
    }

    pub fn restore(&self, previous: Option<&Previous>) -> io::Result<()> {
        let Some(previous) = previous else {
            return self.remove();
        };
        let service = self.configure(&previous.binary, previous.start_type)?;
        if previous.running {
            service.start::<&str>(&[]).map_err(io::Error::other)?;
            wait(&service, ServiceState::Running)?;
        }
        Ok(())
    }

    pub fn remove(&self) -> io::Result<()> {
        if let Some(service) = self.service()? {
            stop(&service)?;
            service.delete().map_err(io::Error::other)?;
        }
        Ok(())
    }
}

fn validate_command(binary: &Path, command: &Path) -> io::Result<()> {
    let expected = format!("\"{}\" --service", binary.display());
    if !expected.eq_ignore_ascii_case(&command.to_string_lossy()) {
        return Err(io::Error::other(
            "unexpected existing machine-service command",
        ));
    }
    Ok(())
}

fn confirm_identity(identity: &BuildIdentity) -> io::Result<()> {
    let reported = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(MachineClient::Installed.identity())?;
    if reported.build != *identity {
        return Err(io::Error::other(
            "installed machine service reported an incompatible build",
        ));
    }
    Ok(())
}

fn stop(service: &Service) -> io::Result<()> {
    let status = service.query_status().map_err(io::Error::other)?;
    if status.current_state == ServiceState::Stopped {
        return Ok(());
    }
    if status.current_state != ServiceState::StopPending {
        match service.stop() {
            Err(windows_service::Error::Winapi(error))
                if error.raw_os_error() == Some(ERROR_SERVICE_NOT_ACTIVE.cast_signed()) => {}
            other => {
                other.map_err(io::Error::other)?;
            }
        }
    }
    wait(service, ServiceState::Stopped)
}

fn wait(service: &Service, desired: ServiceState) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(16);
    loop {
        let observed = service.query_status().map_err(io::Error::other)?;
        if observed.current_state == desired {
            return Ok(());
        }
        if (desired == ServiceState::Running && observed.current_state == ServiceState::Stopped)
            || Instant::now() >= deadline
        {
            return Err(io::Error::other(format!(
                "machine service did not reach {desired:?}: {observed:?}"
            )));
        }
        // Only the elevated setup worker waits on the SCM's bounded state transition.
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_requires_quoted_installed_path_and_only_service_flag() {
        let binary = Path::new(r"C:\Program Files\PC Manager\pc-manager-core.exe");
        let command = format!("\"{}\" --service", binary.display());
        assert!(validate_command(binary, Path::new(&command.to_uppercase())).is_ok());
        for wrong in [
            format!("{command} extra"),
            format!("{} --service", binary.display()),
            command.replace("PC Manager", "other"),
        ] {
            assert!(validate_command(binary, Path::new(&wrong)).is_err());
        }
    }
}
