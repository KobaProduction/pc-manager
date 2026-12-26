use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    process::{Command, Stdio},
};

use sha2::{Digest, Sha256};

const PACKAGE_LIMIT: u64 = 256 * 1024 * 1024;
const PACKAGE_FORMAT: &str = "/usr/lib/pc-manager/package-format";

pub fn run() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [operation, source, digest, length] = args.as_slice() else {
        return Err(invalid("expected a verified package"));
    };
    authorize(operation)?;
    let format = fs::read_to_string(PACKAGE_FORMAT)?;
    let source = Path::new(source);
    validate_source(source, format.trim())?;
    install(
        source,
        format.trim(),
        package_digest(digest)?,
        package_length(length)?,
    )
}

#[allow(unsafe_code)]
fn authorize(operation: &OsStr) -> io::Result<()> {
    if operation != "--install-verified" || unsafe { libc::geteuid() } != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "administrator authorization is required",
        ));
    }
    Ok(())
}

fn package_digest(digest: &OsStr) -> io::Result<&str> {
    digest
        .to_str()
        .filter(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
        .ok_or_else(|| invalid("invalid package digest"))
}

fn package_length(length: &OsStr) -> io::Result<u64> {
    length
        .to_str()
        .and_then(|length| length.parse().ok())
        .filter(|length| (1..=PACKAGE_LIMIT).contains(length))
        .ok_or_else(|| invalid("invalid package size"))
}

fn validate_source(source: &Path, format: &str) -> io::Result<()> {
    if !source.is_absolute() || source.extension().and_then(|value| value.to_str()) != Some(format)
    {
        return Err(invalid(
            "the package format differs from the installed application",
        ));
    }
    Ok(())
}

fn install(source: &Path, format: &str, digest: &str, length: u64) -> io::Result<()> {
    let command = installer(format)?;
    // The package manager consumes a root-owned path. Read access is needed for APT's sandbox.
    let staging = tempfile::Builder::new()
        .prefix("koba-update-")
        .tempdir_in("/var/cache")?;
    fs::set_permissions(staging.path(), fs::Permissions::from_mode(0o755))?;
    let package = staging.path().join(format!("pc-manager.{format}"));
    stage(source, &package, digest, length)?;
    run_installer(command, &package)
}

fn run_installer(mut command: Command, package: &Path) -> io::Result<()> {
    let status = command
        .arg(package)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "package manager exited with {status}"
        )));
    }
    Ok(())
}

fn installer(format: &str) -> io::Result<Command> {
    let (binary, arguments) = match format {
        "deb" => ("/usr/bin/apt-get", ["--yes", "install"]),
        "rpm" => ("/usr/bin/dnf", ["--assumeyes", "install"]),
        _ => return Err(invalid("unknown installed package format")),
    };
    let mut command = Command::new(binary);
    command.args(arguments);
    Ok(command)
}

fn stage(source: &Path, package: &Path, digest: &str, length: u64) -> io::Result<()> {
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(source)
        .map_err(|error| invalid(format!("could not open the downloaded package: {error}")))?;
    let metadata = source.metadata()?;
    if !metadata.is_file() || metadata.len() != length {
        return Err(invalid("the downloaded package has a different size"));
    }
    let mut copy = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o644)
        .open(package)?;
    verify_copy(&mut source, &mut copy, digest, length)?;
    copy.set_permissions(fs::Permissions::from_mode(0o644))?;
    copy.sync_all()
}

fn verify_copy(input: &mut File, copy: &mut File, digest: &str, length: u64) -> io::Result<()> {
    let (read, checked) = copy_bytes(input, copy, length)?;
    if read != length || format!("{:x}", checked.finalize()) != digest {
        return Err(invalid(
            "the downloaded package did not match the published digest",
        ));
    }
    Ok(())
}

fn copy_bytes(input: &mut File, copy: &mut File, length: u64) -> io::Result<(u64, Sha256)> {
    let mut checked = Sha256::new();
    let mut read = 0;
    let mut buffer = vec![0; 65_536];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        read += u64::try_from(count).map_err(io::Error::other)?;
        if read > length {
            return Err(invalid("the downloaded package grew during verification"));
        }
        checked.update(&buffer[..count]);
        copy.write_all(&buffer[..count])?;
    }
    Ok((read, checked))
}

fn invalid(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_pins_the_copied_bytes_and_rejects_a_changed_download() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("package.deb");
        let staged = directory.path().join("verified.deb");
        let digest = format!("{:x}", Sha256::digest(b"release"));
        fs::write(&source, b"release")?;
        stage(&source, &staged, &digest, 7)?;
        fs::write(&source, b"changed")?;
        assert_eq!(fs::read(&staged)?, b"release");
        let result = stage(&source, &directory.path().join("changed.deb"), &digest, 7);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        Ok(())
    }
}
