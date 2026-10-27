use crate::domain::{validate_endpoint_address, AppError, AppErrorCode};

pub trait RdpLauncher: Send + Sync {
    fn available(&self) -> bool;
    fn launch(&self, endpoint: &str) -> Result<(), AppError>;
}

pub struct MacOsRdpLauncher;

impl RdpLauncher for MacOsRdpLauncher {
    fn available(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            let roots = [
                Some(std::path::PathBuf::from("/Applications")),
                std::env::var_os("HOME").map(|p| std::path::PathBuf::from(p).join("Applications")),
            ];
            roots.into_iter().flatten().any(|root| {
                ["Windows App.app", "Microsoft Remote Desktop.app"]
                    .iter()
                    .any(|name| {
                        let info = root.join(name).join("Contents/Info.plist");
                        std::process::Command::new("/usr/libexec/PlistBuddy")
                            .args(["-c", "Print :CFBundleIdentifier"])
                            .arg(info)
                            .output()
                            .is_ok_and(|out| {
                                out.status.success() && out.stdout == b"com.microsoft.rdc.macos\n"
                            })
                    })
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn launch(&self, endpoint: &str) -> Result<(), AppError> {
        let uri = rdp_uri(endpoint)?;
        #[cfg(target_os = "macos")]
        {
            let result = std::process::Command::new("/usr/bin/open")
                .args(["-b", "com.microsoft.rdc.macos", &uri])
                .output();
            if result.is_ok_and(|out| out.status.success()) {
                return Ok(());
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = uri;
        Err(AppError::new(
            AppErrorCode::RdpLaunchFailed,
            "Could not open Windows App. Copy the endpoint and open your RDP client manually.",
            true,
        ))
    }
}

/// Only an endpoint is handed to the OS; credentials and arbitrary URI attributes never cross this boundary.
pub fn rdp_uri(endpoint: &str) -> Result<String, AppError> {
    let (address, port) = endpoint
        .rsplit_once(':')
        .ok_or_else(|| AppError::new(AppErrorCode::InvalidInput, "Invalid RDP endpoint", false))?;
    let address = address
        .strip_prefix('[')
        .and_then(|a| a.strip_suffix(']'))
        .unwrap_or(address);
    if address != address.trim() {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Invalid RDP address",
            false,
        ));
    }
    validate_endpoint_address(address)?;
    let port: u16 = port
        .parse()
        .map_err(|_| AppError::new(AppErrorCode::InvalidInput, "Invalid RDP port", false))?;
    if port == 0 {
        return Err(AppError::new(
            AppErrorCode::InvalidInput,
            "Invalid RDP port",
            false,
        ));
    }
    let address = if address.contains(':') {
        let ip: std::net::Ipv6Addr = address.parse().map_err(|_| {
            AppError::new(AppErrorCode::InvalidInput, "Invalid IPv6 address", false)
        })?;
        format!("[{ip}]")
    } else {
        address.to_string()
    };
    let endpoint = format!("{address}:{port}")
        .replace(':', "%3A")
        .replace('[', "%5B")
        .replace(']', "%5D");
    Ok(format!("rdp://full%20address=s%3A{endpoint}"))
}
