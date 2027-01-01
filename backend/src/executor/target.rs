use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

use crate::measurement::model::TaskType;

pub async fn validate_target(
    task_type: TaskType,
    target: &str,
    allow_private_targets: bool,
) -> Result<(), String> {
    if allow_private_targets {
        return Ok(());
    }
    match task_type {
        TaskType::Ping => validate_ping(target).await,
        TaskType::Website | TaskType::Video | TaskType::Download => validate_url(target).await,
    }
}

async fn validate_url(target: &str) -> Result<(), String> {
    let Ok(url) = Url::parse(target) else {
        return Ok(());
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    match url.host() {
        Some(Host::Ipv4(address)) => check_ip(IpAddr::V4(address)),
        Some(Host::Ipv6(address)) => check_ip(IpAddr::V6(address)),
        Some(Host::Domain(domain)) => resolve_and_check(domain, port).await,
        None => Ok(()),
    }
}

async fn validate_ping(target: &str) -> Result<(), String> {
    let host = target.trim_matches(|character| character == '[' || character == ']');
    if let Ok(address) = host.parse::<IpAddr>() {
        return check_ip(address);
    }
    resolve_and_check(host, 80).await
}

async fn resolve_and_check(host: &str, port: u16) -> Result<(), String> {
    let Ok(addresses) = tokio::net::lookup_host((host, port)).await else {
        return Ok(());
    };
    for address in addresses {
        check_ip(address.ip())?;
    }
    Ok(())
}

fn check_ip(address: IpAddr) -> Result<(), String> {
    if is_public_ip(address) {
        Ok(())
    } else {
        Err(format!(
            "目标地址 {address} 属于回环、私网或保留网段，未发起网络访问"
        ))
    }
}

pub fn is_public_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => {
            if let Some(mapped) = address.to_ipv4_mapped() {
                return is_public_v4(mapped);
            }
            is_public_v6(address)
        }
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [first, second, _, _] = address.octets();
    let blocked = first == 0
        || first == 10
        || first == 127
        || first >= 224
        || (first == 100 && (64..=127).contains(&second))
        || (first == 169 && second == 254)
        || (first == 172 && (16..=31).contains(&second))
        || (first == 192 && second == 0 && address.octets()[2] == 0)
        || (first == 192 && second == 168)
        || (first == 192 && second == 0 && address.octets()[2] == 2)
        || (first == 198 && (18..=19).contains(&second))
        || (first == 198 && second == 51 && address.octets()[2] == 100)
        || (first == 203 && second == 0 && address.octets()[2] == 113)
        || address.is_broadcast();
    !blocked
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    if address.is_loopback() || address.is_unspecified() || address.is_multicast() {
        return false;
    }
    if (segments[0] & 0xfe00) == 0xfc00 {
        return false;
    }
    if (segments[0] & 0xffc0) == 0xfe80 || (segments[0] & 0xffc0) == 0xfec0 {
        return false;
    }
    if segments[0] == 0x2001 && segments[1] == 0x0db8 {
        return false;
    }
    if segments[0] == 0x0100 && segments[1] == 0 && segments[2] == 0 && segments[3] == 0 {
        return false;
    }
    true
}
