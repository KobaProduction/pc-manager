use std::{ffi::CStr, io, net::Ipv4Addr, path::Path, ptr};

pub use super::link::Link;

struct Ifaces(*mut libc::ifaddrs);

impl Drop for Ifaces {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.0.is_null() {
            // getifaddrs owns and frees the nested records in the returned list.
            unsafe { libc::freeifaddrs(self.0) };
        }
    }
}

#[allow(unsafe_code)]
pub fn links() -> io::Result<Vec<Link>> {
    let mut list = Ifaces(ptr::null_mut());
    // The address list stays alive while we copy individual IPv4 records.
    if unsafe { libc::getifaddrs(&raw mut list.0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(collect(&list))
}

#[allow(unsafe_code)]
fn collect(list: &Ifaces) -> Vec<Link> {
    let mut result = Vec::new();
    let mut next = list.0;
    for _ in 0..256 {
        let Some(address) = (unsafe { next.as_ref() }) else {
            break;
        };
        next = address.ifa_next;
        if let Some(link) = record(address)
            && !result.contains(&link)
        {
            result.push(link);
        }
    }
    result
}

fn record(entry: &libc::ifaddrs) -> Option<Link> {
    let device = physical_device(entry)?;
    let ip = ipv4(entry.ifa_addr)?;
    if ip.is_link_local() {
        return None;
    }
    let mask = u32::from(ipv4(entry.ifa_netmask)?);
    let prefix = mask.leading_ones();
    if mask.trailing_zeros() + prefix != 32 {
        return None;
    }
    Link::new(ip, u8::try_from(prefix).ok()?, mac(&device))
}

fn active_multicast(flags: libc::c_uint) -> bool {
    let flags = flags.cast_signed();
    let required = libc::IFF_UP | libc::IFF_MULTICAST;
    flags & required == required && flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) == 0
}
#[allow(unsafe_code)]
fn physical_device(entry: &libc::ifaddrs) -> Option<std::path::PathBuf> {
    if !active_multicast(entry.ifa_flags) || entry.ifa_name.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(entry.ifa_name) }.to_str().ok()?;
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return None;
    }
    let device = Path::new("/sys/class/net").join(name);
    if !device.join("device").exists() && !device.join("wireless").is_dir() {
        return None;
    }
    Some(device)
}

#[allow(unsafe_code)]
fn ipv4(address: *const libc::sockaddr) -> Option<Ipv4Addr> {
    // ifaddrs provides a sockaddr_in whenever sa_family is AF_INET.
    let header = unsafe { address.as_ref() }?;
    if i32::from(header.sa_family) != libc::AF_INET {
        return None;
    }
    let address = unsafe { address.cast::<libc::sockaddr_in>().read_unaligned() };
    Some(Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes()))
}

fn mac(device: &Path) -> Option<[u8; 6]> {
    let address = std::fs::read_to_string(device.join("address")).ok()?;
    let bytes: Vec<_> = address
        .trim()
        .split(':')
        .map(|part| u8::from_str_radix(part, 16))
        .collect::<Result<_, _>>()
        .ok()?;
    bytes.try_into().ok()
}
