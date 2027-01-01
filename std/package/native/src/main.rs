//! Grant-scoped parsers for external standards used by package metadata.
//! The worker has no publication model, repository access or signing keys.
#![forbid(unsafe_code)]

use base64::{engine::general_purpose::STANDARD, Engine};
use std::io;
use transport::{Direction, Limits};
use url::{Host, Url};

#[path = "../../../../crates/terlan/src/runtime/vm/package_native_helper/transport.rs"]
mod transport;

const LIMITS: Limits = Limits {
    frame: 1 << 20,
    transfer: 16 << 20,
};

fn current_license(value: &str) -> bool {
    let Ok(expression) = spdx::Expression::parse(value) else {
        return false;
    };
    let valid = expression.requirements().all(|item| {
        !matches!(item.req.license, spdx::LicenseItem::Spdx { id, .. } if id.is_deprecated())
            && !matches!(item.req.addition, Some(spdx::AdditionItem::Spdx(id)) if id.is_deprecated())
    });
    valid
}

fn valid_public_https_url(value: &str) -> bool {
    value.trim() == value
        && Url::parse(value).is_ok_and(|url| {
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none_or(|port| port == 443)
                && url.host().is_some_and(public_host)
        })
}

fn valid_registry_origin(value: &str) -> bool {
    if valid_public_https_url(value) {
        return true;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    value.trim() == value
        && url.scheme() == "http"
        && matches!(url.host(), Some(Host::Ipv4(address)) if address.is_loopback())
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

fn public_host(host: Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => {
            let domain = domain.trim_end_matches('.').to_ascii_lowercase();
            !domain.is_empty()
                && domain.contains('.')
                && domain != "localhost"
                && !domain.ends_with(".localhost")
                && !domain.ends_with(".local")
                && !domain.ends_with(".internal")
                && !domain.ends_with(".invalid")
        }
        Host::Ipv4(address) => {
            let octets = address.octets();
            !address.is_private()
                && !address.is_loopback()
                && !address.is_link_local()
                && !address.is_unspecified()
                && !address.is_broadcast()
                && !address.is_multicast()
                && octets[0] != 0
                && !(octets[0] == 100 && (64..=127).contains(&octets[1]))
                && !(octets[0] == 192 && octets[1] == 0 && octets[2] == 2)
                && !(octets[0] == 198 && octets[1] == 51 && octets[2] == 100)
                && !(octets[0] == 203 && octets[1] == 0 && octets[2] == 113)
        }
        Host::Ipv6(address) => {
            let segments = address.segments();
            !(address.is_loopback()
                || address.is_unspecified()
                || address.is_multicast()
                || address.is_unicast_link_local()
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] == 0x2001 && segments[1] == 0x0db8))
        }
    }
}

fn invoke(message: &str) -> Option<(u64, bool)> {
    let mut fields = message.split(' ');
    let (Some("call"), Some(id), Some(op), Some(arg), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return None;
    };
    let id = id.parse::<u64>().ok().filter(|n| *n != 0)?;
    let argument = STANDARD.decode(arg.strip_prefix("s:")?).ok()?;
    if argument.len() > LIMITS.transfer {
        return None;
    }
    let text = std::str::from_utf8(&argument).ok()?;
    let valid = match STANDARD.decode(op).ok()?.as_slice() {
        b"std.package.standards.version" => {
            semver::Version::parse(text).is_ok_and(|v| v.to_string() == text)
        }
        b"std.package.standards.requirement" => semver::VersionReq::parse(text).is_ok(),
        b"std.package.standards.license" => current_license(text),
        b"std.package.standards.public_https" => valid_public_https_url(text),
        b"std.package.standards.registry_origin" => valid_registry_origin(text),
        _ => return None,
    };
    Some((id, valid))
}

fn main() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    while let Some(line) = transport::read_message(&mut input, Direction::Call, None, LIMITS)? {
        let (id, valid) = invoke(&line).ok_or(io::ErrorKind::InvalidData)?;
        transport::write_message(
            &mut output,
            &format!("reply {id} 1 ok_bool {valid}"),
            id,
            Direction::Reply,
            LIMITS,
        )?;
    }
    Ok(())
}
