use std::{io, mem::size_of, net::Ipv4Addr, ptr};

use windows_sys::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, ERROR_SUCCESS},
    NetworkManagement::{
        IpHelper::{
            GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
            GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_ETHERNET_CSMACD,
            IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_UNICAST_ADDRESS_LH,
        },
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{AF_INET, SOCKADDR, SOCKADDR_IN},
};

pub use super::link::Link;

pub fn links() -> io::Result<Vec<Link>> {
    let mut size = 16_384_u32;
    for _ in 0..3 {
        let mut buffer = vec![0_usize; (size as usize).div_ceil(size_of::<usize>())];
        let status = query(&mut buffer, &mut size);
        match status {
            ERROR_NO_DATA => return Ok(Vec::new()),
            ERROR_SUCCESS => return Ok(collect(&buffer)),
            ERROR_BUFFER_OVERFLOW if size <= 1_048_576 => {}
            _ => return Err(io::Error::from_raw_os_error(status.cast_signed())),
        }
    }
    Err(io::Error::other(
        "network interfaces changed during enumeration",
    ))
}

#[allow(unsafe_code)]
fn query(buffer: &mut [usize], size: &mut u32) -> u32 {
    let head = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // The aligned allocation owns all records and their nested pointers.
    unsafe {
        GetAdaptersAddresses(
            u32::from(AF_INET),
            GAA_FLAG_INCLUDE_GATEWAYS
                | GAA_FLAG_SKIP_ANYCAST
                | GAA_FLAG_SKIP_MULTICAST
                | GAA_FLAG_SKIP_DNS_SERVER,
            ptr::null(),
            head,
            size,
        )
    }
}

fn collect(buffer: &[usize]) -> Vec<Link> {
    let mut links = Vec::new();
    let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    for _ in 0..128 {
        let Some(adapter) = element(buffer, next) else {
            break;
        };
        next = adapter.Next;
        if adapter.OperStatus != IfOperStatusUp
            || !matches!(adapter.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
        {
            continue;
        }
        append_addresses(&mut links, buffer, adapter);
        if links.len() >= 32 {
            break;
        }
    }
    links
}

fn append_addresses(links: &mut Vec<Link>, buffer: &[usize], adapter: &IP_ADAPTER_ADDRESSES_LH) {
    let mac = physical_address(adapter);
    let mut unicast = adapter.FirstUnicastAddress.cast_const();
    for _ in 0..32 {
        let Some(entry) = element(buffer, unicast) else {
            break;
        };
        unicast = entry.Next;
        if let Some(mut link) = ipv4_link(buffer, entry, mac)
            && !links.iter().any(|observed: &Link| observed.ip == link.ip)
        {
            link.has_gateway = !adapter.FirstGatewayAddress.is_null();
            links.push(link);
            if links.len() >= 32 {
                break;
            }
        }
    }
}

fn physical_address(adapter: &IP_ADAPTER_ADDRESSES_LH) -> Option<[u8; 6]> {
    let size = usize::try_from(adapter.PhysicalAddressLength).ok()?;
    adapter.PhysicalAddress.get(..size)?.try_into().ok()
}

fn ipv4_link(
    buffer: &[usize],
    entry: &IP_ADAPTER_UNICAST_ADDRESS_LH,
    mac: Option<[u8; 6]>,
) -> Option<Link> {
    if usize::try_from(entry.Address.iSockaddrLength).ok()? < size_of::<SOCKADDR_IN>() {
        return None;
    }
    let address = element(buffer, entry.Address.lpSockaddr.cast_const())?;
    if address.sa_family != AF_INET {
        return None;
    }
    Link::new(ipv4_address(address), entry.OnLinkPrefixLength, mac)
}

fn ipv4_address(address: &SOCKADDR) -> Ipv4Addr {
    // Use WinSock's declared offsets. A generic SOCKADDR need not be aligned like SOCKADDR_IN.
    const FIRST: usize =
        std::mem::offset_of!(SOCKADDR_IN, sin_addr) - std::mem::offset_of!(SOCKADDR, sa_data);
    Ipv4Addr::from(std::array::from_fn::<_, 4, _>(|index| {
        address.sa_data[FIRST + index].to_ne_bytes()[0]
    }))
}

#[cfg(test)]
#[test]
fn sockaddr_decodes_network_byte_order_after_port() {
    let mut address = SOCKADDR::default();
    address.sa_data[..6].copy_from_slice(&[0x12, 0x34, -64, -88, 42, 1]);
    assert_eq!(ipv4_address(&address), Ipv4Addr::new(192, 168, 42, 1));
}

#[allow(unsafe_code)]
fn element<T>(buffer: &[usize], pointer: *const T) -> Option<&T> {
    let start = buffer.as_ptr().addr();
    let end = start + std::mem::size_of_val(buffer);
    let address = pointer.addr();
    if address < start || address.checked_add(size_of::<T>())? > end || !pointer.is_aligned() {
        return None;
    }
    // Every record is aligned and completely inside the live Windows allocation.
    unsafe { pointer.as_ref() }
}
