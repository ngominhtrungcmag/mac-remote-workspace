//! The one place that turns a host's saved options into a connection route.
//! SSH, SFTP and tunnels all go through `plan` then `verify`; any failure stops
//! the connection, never downgrading to a direct one.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use workspace_core::{
    ssh::{self, Endpoint, HostKey, HostTrust},
    tunnel::ProxyJumpChain,
};

use super::{
    home::{ConnectionOptions, Host, Protocol},
    theme::t,
};

pub(super) struct Plan {
    pub options: ConnectionOptions,
    /// No hop is trusted yet; only `verify` marks them.
    pub chain: Option<ProxyJumpChain>,
    pub identity: Option<PathBuf>,
}

pub(super) enum Verdict {
    /// Every hop and the destination match their saved keys.
    Trusted(Option<ProxyJumpChain>),
    /// `hop` is the hop index, or `None` for the destination.
    Review {
        key: HostKey,
        prefix: Option<ProxyJumpChain>,
        name: String,
        hop: Option<usize>,
    },
    Changed {
        name: String,
        hop: Option<usize>,
        expected: String,
        observed: String,
    },
}

/// The options that apply to one endpoint. `required` means the caller holds a
/// saved host: it must still exist at this endpoint. Otherwise `id` is only a
/// preference, and saved hosts sharing the endpoint must agree on the route.
pub(super) fn options_for(
    hosts: &[Host],
    id: Option<&str>,
    required: bool,
    endpoint: &Endpoint,
) -> Result<ConnectionOptions, &'static str> {
    let mut matches = hosts.iter().filter(|host| {
        host.profile.protocol == Protocol::Ssh
            && Endpoint::new(&host.profile.address, host.profile.port)
                .is_ok_and(|saved| saved == *endpoint)
    });
    if let Some(host) = matches.clone().find(|host| Some(host.id.as_str()) == id) {
        return Ok(host.options.clone());
    }
    if required {
        return Err(t(
            "The saved host changed or was deleted. Open it again from the host list.",
            "Máy chủ đã lưu đã thay đổi hoặc bị xóa. Hãy mở lại từ danh sách máy chủ.",
        ));
    }
    let Some(first) = matches.next() else {
        return Ok(ConnectionOptions::default());
    };
    if matches.any(|host| host.options != first.options) {
        return Err(t(
            "Several saved hosts use this address with different SSH settings. Open one from the host list.",
            "Nhiều máy chủ đã lưu dùng địa chỉ này với tùy chọn SSH khác nhau. Hãy mở từ danh sách máy chủ.",
        ));
    }
    Ok(first.options.clone())
}

/// `hosts` is the fresh inventory read; an unreadable inventory is an error.
pub(super) fn plan(
    hosts: Result<Vec<Host>, &'static str>,
    id: Option<&str>,
    required: bool,
    endpoint: &Endpoint,
    user: &str,
) -> Result<Plan, &'static str> {
    ssh::validate_user(user)?;
    let options = options_for(&hosts?, id, required, endpoint)?;
    let chain = options
        .proxy_jump
        .as_deref()
        .map(|spec| ProxyJumpChain::parse(spec, user))
        .transpose()?;
    let identity = options
        .identity_path
        .as_deref()
        .map(ssh::validate_identity_file)
        .transpose()?;
    Ok(Plan {
        options,
        chain,
        identity,
    })
}

pub(super) fn machine(user: &str, host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("{user}@[{host}]:{port}")
    } else {
        format!("{user}@{host}:{port}")
    }
}

/// Probes each hop in order, then the destination, each through the verified
/// prefix. Stops at the first key that is not already trusted.
pub(super) fn verify(
    endpoint: &Endpoint,
    user: &str,
    mut chain: Option<ProxyJumpChain>,
    mut probe: impl FnMut(&Endpoint, Option<&ProxyJumpChain>) -> Result<HostTrust, &'static str>,
) -> Result<Verdict, (String, &'static str)> {
    let hops = chain.as_ref().map_or(0, |chain| chain.hops().len());
    for index in 0..=hops {
        let hop = (index < hops).then_some(index);
        let (name, target, prefix) = match (&chain, hop) {
            (Some(chain), Some(index)) => {
                let jump = &chain.hops()[index];
                let name = machine(&jump.user, &jump.host, jump.port);
                let target = Endpoint::new(&jump.host, jump.port).map_err(|e| (name.clone(), e))?;
                let prefix = (index > 0)
                    .then(|| ProxyJumpChain::new(chain.hops()[..index].to_vec()))
                    .transpose()
                    .map_err(|e| (name.clone(), e))?;
                (name, target, prefix)
            }
            _ => (
                machine(user, endpoint.address(), endpoint.port()),
                endpoint.clone(),
                chain.clone(),
            ),
        };
        match probe(&target, prefix.as_ref()).map_err(|e| (name.clone(), e))? {
            HostTrust::Trusted => {
                if let (Some(chain), Some(index)) = (chain.as_mut(), hop) {
                    chain.mark_trusted(index).map_err(|e| (name, e))?;
                }
            }
            HostTrust::Unknown(key) => {
                return Ok(Verdict::Review {
                    key,
                    prefix,
                    name,
                    hop,
                });
            }
            HostTrust::Changed { expected, observed } => {
                return Ok(Verdict::Changed {
                    name,
                    hop,
                    expected,
                    observed,
                });
            }
        }
    }
    Ok(Verdict::Trusted(chain))
}

pub(super) fn probe<'a>(
    store: &'a Path,
    cancelled: &'a Arc<AtomicBool>,
) -> impl FnMut(&Endpoint, Option<&ProxyJumpChain>) -> Result<HostTrust, &'static str> + 'a {
    move |endpoint, prefix| match prefix {
        Some(prefix) => ssh::probe_via_proxy(store, endpoint, prefix, cancelled.clone()),
        None => ssh::probe(store, endpoint),
    }
}

/// For SFTP and tunnels, which never approve keys themselves.
pub(super) fn trusted(
    verdict: Result<Verdict, (String, &'static str)>,
) -> Result<Option<ProxyJumpChain>, String> {
    match verdict {
        Ok(Verdict::Trusted(chain)) => Ok(chain),
        Ok(Verdict::Review { name, .. }) => Err(format!(
            "{}: {name}",
            t(
                "Verify this host key first: open an SSH session to the host and approve the key of",
                "Cần xác minh khóa trước: mở phiên SSH tới máy chủ và chấp nhận khóa của",
            )
        )),
        Ok(Verdict::Changed { name, .. }) => Err(format!(
            "{}: {name}",
            t(
                "Connection blocked, the host key changed on",
                "Đã chặn kết nối, khóa máy chủ đã thay đổi ở",
            )
        )),
        Err((name, error)) => Err(format!("{name}: {}", explain(error))),
    }
}

/// Localizes the core errors a user can act on; others pass through.
pub(super) fn explain(error: &'static str) -> &'static str {
    match error {
        "The SSH key file permissions are too broad; use mode 600 or stricter." => t(
            "The SSH key file permissions are too broad. Run chmod 600 on the key file.",
            "Quyền tệp khóa SSH quá rộng. Hãy chạy chmod 600 cho tệp khóa.",
        ),
        "The SSH key file could not be accessed." => t(
            "The SSH key file could not be accessed.",
            "Không truy cập được tệp khóa SSH.",
        ),
        "Start an SSH agent and load a key before connecting."
        | "SSH tunnels require an SSH agent; password authentication is not supported." => t(
            "Start an SSH agent and load a key with ssh-add. ProxyJump hops always need the agent.",
            "Hãy chạy tác nhân SSH và nạp khóa bằng ssh-add. Chặng ProxyJump luôn cần tác nhân.",
        ),
        "Could not reach the SSH destination through ProxyJump." => t(
            "Could not reach the SSH destination through ProxyJump.",
            "Không tới được đích qua ProxyJump.",
        ),
        "Verify and approve every ProxyJump host key first." => t(
            "Verify and approve every ProxyJump host key first.",
            "Hãy xác minh và chấp nhận khóa của mọi chặng ProxyJump trước.",
        ),
        "Invalid ProxyJump address." => t(
            "Invalid ProxyJump address.",
            "Địa chỉ ProxyJump không hợp lệ.",
        ),
        "The SSH key path must not be a symlink." => t(
            "The SSH key path must not be a symlink.",
            "Đường dẫn khóa SSH không được là liên kết.",
        ),
        other => other,
    }
}

/// Appended where SFTP or a tunnel uses these options, which cannot prompt.
pub(super) fn batch_limits(options: &ConnectionOptions) -> String {
    let mut note = String::new();
    if options.proxy_jump.is_some() {
        note.push(' ');
        note.push_str(t(
            "ProxyJump hops need the SSH agent.",
            "Chặng ProxyJump cần tác nhân SSH.",
        ));
    }
    if options.identity_path.is_some() {
        note.push(' ');
        note.push_str(t(
            "A key with a passphrase must be loaded in the SSH agent (ssh-add) for SFTP and tunnels.",
            "Khóa có passphrase phải được nạp vào tác nhân SSH (ssh-add) để dùng SFTP và đường hầm.",
        ));
    }
    note
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::{Environment, Profile};

    fn host(id: &str, proxy_jump: Option<&str>) -> Host {
        Host {
            id: id.into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: id.into(),
                address: "Target.Example".into(),
                port: 22,
                protocol: Protocol::Ssh,
                environment: Environment::Development,
                tags: String::new(),
            },
            options: ConnectionOptions {
                identity_path: None,
                proxy_jump: proxy_jump.map(str::to_owned),
                keepalive: Default::default(),
            },
        }
    }

    fn target() -> Endpoint {
        Endpoint::new("target.example", 22).unwrap()
    }

    #[test]
    fn unreadable_or_broken_options_never_become_a_direct_route() {
        assert!(plan(Err("read failed"), None, false, &target(), "me").is_err());
        for broken in ["", "hop:0", "a@@b", "hop,"] {
            let hosts = Ok(vec![host("a", Some(broken))]);
            assert!(plan(hosts, Some("a"), true, &target(), "me").is_err());
        }
        let mut missing_key = host("a", None);
        missing_key.options.identity_path = Some("/nonexistent/key".into());
        assert!(plan(Ok(vec![missing_key]), None, false, &target(), "me").is_err());
    }

    #[test]
    fn keepalive_follows_saved_profile_and_ambiguous_quick_connect_fails_closed() {
        let standard = host("a", None);
        let mut off = host("b", None);
        off.options.keepalive = workspace_core::ssh_keepalive::Keepalive::Off;
        let hosts = [standard, off];
        assert_eq!(
            options_for(&hosts, Some("b"), true, &target())
                .unwrap()
                .keepalive,
            workspace_core::ssh_keepalive::Keepalive::Off
        );
        assert!(options_for(&hosts, None, false, &target()).is_err());
    }

    #[test]
    fn options_follow_the_chosen_host_and_reject_ambiguity() {
        let hosts = [host("a", Some("one")), host("b", Some("two"))];
        let route = |id, required| options_for(&hosts, id, required, &target());
        assert_eq!(
            route(Some("b"), true).unwrap().proxy_jump.as_deref(),
            Some("two")
        );
        assert!(route(None, false).is_err());
        assert!(route(Some("deleted"), true).is_err());
        assert_eq!(
            options_for(&hosts[..1], None, false, &target())
                .unwrap()
                .proxy_jump
                .as_deref(),
            Some("one")
        );
        let other = Endpoint::new("elsewhere", 22).unwrap();
        assert_eq!(
            options_for(&hosts, None, false, &other).unwrap(),
            ConnectionOptions::default()
        );
        assert!(options_for(&hosts, Some("a"), true, &other).is_err());
    }

    #[test]
    fn hops_are_verified_in_order_through_the_trusted_prefix() {
        let chain = ProxyJumpChain::parse("one,ops@two:2222", "me").unwrap();
        let mut seen = Vec::new();
        let verdict = verify(&target(), "me", Some(chain), |endpoint, prefix| {
            seen.push((
                endpoint.address().to_owned(),
                prefix.map(|chain| chain.argument().unwrap()),
            ));
            Ok(HostTrust::Trusted)
        });
        assert!(matches!(verdict, Ok(Verdict::Trusted(Some(chain))) if chain.argument().is_ok()));
        let expected = [
            ("one", None),
            ("two", Some("me@one:22")),
            ("target.example", Some("me@one:22,ops@two:2222")),
        ];
        assert_eq!(
            seen,
            expected.map(|(host, prefix)| (host.to_owned(), prefix.map(str::to_owned)))
        );
    }

    #[test]
    fn a_changed_or_failing_hop_stops_and_is_named() {
        let chain = || Some(ProxyJumpChain::parse("one,two", "me").unwrap());
        let mut calls = 0;
        let changed = verify(&target(), "me", chain(), |_, _| {
            calls += 1;
            Ok(HostTrust::Changed {
                expected: "a".into(),
                observed: "b".into(),
            })
        });
        assert_eq!(calls, 1);
        assert!(
            matches!(changed, Ok(Verdict::Changed { name, hop: Some(0), .. }) if name == "me@one:22")
        );
        calls = 0;
        let failed = verify(&target(), "me", chain(), |_, _| {
            calls += 1;
            if calls == 1 {
                Ok(HostTrust::Trusted)
            } else {
                Err("unreachable")
            }
        });
        assert_eq!(calls, 2);
        assert!(trusted(failed).is_err_and(|message| message.starts_with("me@two:22")));
    }
}
