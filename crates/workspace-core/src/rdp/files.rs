//! US-021/030, FR-021, SEC-T06: exchange only a validated endpoint. Never
//! forward the original document, even when all its settings are understood.
use super::Endpoint;
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
};

const MAX_BYTES: usize = 64 * 1024;
const MAX_LINES: usize = 128;
const MAX_LINE: usize = 512;
const SAFE_SETTINGS: &[(&str, &str)] = &[
    ("authentication level", "i:1"),
    ("enablecredsspsupport", "i:1"),
    ("negotiate security layer", "i:1"),
    ("prompt for credentials", "i:1"),
    ("autoreconnection enabled", "i:0"),
    ("redirectclipboard", "i:0"),
    ("redirectprinters", "i:0"),
    ("redirectcomports", "i:0"),
    ("redirectsmartcards", "i:0"),
    ("redirectwebauthn", "i:0"),
    ("redirectdrives", "i:0"),
    ("drivestoredirect", "s:"),
    ("devicestoredirect", "s:"),
    ("camerastoredirect", "s:"),
    ("audiomode", "i:2"),
    ("audiocapturemode", "i:0"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    TooLarge,
    Exists,
    Io,
}

fn number(value: &str) -> Result<u16, Error> {
    if value.len() > 5 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Invalid);
    }
    value.parse().map_err(|_| Error::Invalid)
}

fn address(value: &str) -> Result<(&str, Option<u16>), Error> {
    if let Some(rest) = value.strip_prefix('[') {
        let (ip, suffix) = rest.split_once(']').ok_or(Error::Invalid)?;
        ip.parse::<Ipv6Addr>().map_err(|_| Error::Invalid)?;
        return Ok((
            ip,
            if suffix.is_empty() {
                None
            } else {
                Some(number(suffix.strip_prefix(':').ok_or(Error::Invalid)?)?)
            },
        ));
    }
    if let Some((host, port)) = value.split_once(':')
        && !port.contains(':')
    {
        return Ok((host, Some(number(port)?)));
    }
    Ok((value, None))
}

fn checked(host: &str, port: u16) -> Result<Endpoint, Error> {
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') && host.parse::<Ipv4Addr>().is_err() {
        return Err(Error::Invalid);
    }
    Endpoint::new(host, port).map_err(|_| Error::Invalid)
}

pub fn parse(bytes: &[u8]) -> Result<Endpoint, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let decoded;
    let text = if let Some(body) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let (pairs, remainder) = body.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(Error::Invalid);
        }
        decoded = char::decode_utf16(pairs.iter().copied().map(u16::from_le_bytes))
            .collect::<Result<String, _>>()
            .map_err(|_| Error::Invalid)?;
        decoded.as_str()
    } else {
        std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
            .map_err(|_| Error::Invalid)?
    };
    let mut seen = HashSet::new();
    let mut target = None;
    let mut server_port = None;
    for (index, line) in text.lines().enumerate() {
        if index >= MAX_LINES || line.len() > MAX_LINE {
            return Err(Error::TooLarge);
        }
        if line.is_empty() {
            continue;
        }
        if !line.bytes().all(|b| (32..=126).contains(&b)) {
            return Err(Error::Invalid);
        }
        let (key, field) = line.split_once(':').ok_or(Error::Invalid)?;
        let key = key.to_ascii_lowercase();
        if !seen.insert(key.clone()) {
            return Err(Error::Invalid);
        }
        match key.as_str() {
            "full address" => {
                target = Some(address(field.strip_prefix("s:").ok_or(Error::Invalid)?)?)
            }
            "server port" => {
                server_port = Some(number(field.strip_prefix("i:").ok_or(Error::Invalid)?)?)
            }
            // Display hints are checked, then discarded. They cannot resize a session.
            "desktopwidth" | "desktopheight" => {
                if !(1..=16384).contains(&number(field.strip_prefix("i:").ok_or(Error::Invalid)?)?)
                {
                    return Err(Error::Invalid);
                }
            }
            "screen mode id" if matches!(field, "i:1" | "i:2") => (),
            "session bpp" if matches!(field, "i:8" | "i:15" | "i:16" | "i:24" | "i:32") => (),
            _ if SAFE_SETTINGS.contains(&(key.as_str(), field)) => (),
            _ => return Err(Error::Unsupported),
        }
    }
    let (host, inline) = target.ok_or(Error::Invalid)?;
    if inline.is_some() && server_port.is_some() {
        return Err(Error::Invalid);
    }
    checked(host, inline.or(server_port).unwrap_or(3389))
}

fn check_path(path: &Path) -> Result<(), Error> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rdp"))
    {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

pub fn read(path: &Path) -> Result<Endpoint, Error> {
    check_path(path)?;
    if !fs::symlink_metadata(path).map_err(|_| Error::Io)?.is_file() {
        return Err(Error::Io);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| Error::Io)?;
    if !file.metadata().map_err(|_| Error::Io)?.is_file() {
        return Err(Error::Io);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Io)?;
    parse(&bytes)
}

pub fn export(path: &Path, endpoint: &Endpoint) -> Result<(), Error> {
    check_path(path)?;
    let endpoint = checked(&endpoint.address, endpoint.port)?;
    let host = if endpoint.address.contains(':') {
        format!("[{}]", endpoint.address)
    } else {
        endpoint.address
    };
    let mut text = format!("\u{feff}full address:s:{host}:{}\r\n", endpoint.port);
    for (key, field) in SAFE_SETTINGS {
        text.push_str(&format!("{key}:{field}\r\n"));
    }
    let bytes: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(Error::Invalid)?)
        .map_err(|_| Error::Io)?;
    file.write_all(&bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| Error::Io)?;
    file.persist_noclobber(path)
        .map_err(|err| match err.error.kind() {
            std::io::ErrorKind::AlreadyExists => Error::Exists,
            _ => Error::Io,
        })?;
    Ok(())
}
