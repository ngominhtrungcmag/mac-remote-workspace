use workspace_core::support_report::{BundleVersion, Category, render};

#[test]
fn report_has_an_exact_schema_and_no_untrusted_diagnostic_data() {
    let canaries = [
        "private-host.example",
        "192.0.2.12",
        "private-user",
        "/home/private-user/.ssh/secret",
        "access_token=sentinel-secret",
        "private-terminal-output",
        "abcd0123456789ef",
        "1.2.3\nCredential: sentinel-secret",
    ];
    let baseline = render(Category::HostTrust, BundleVersion::default());
    for canary in canaries {
        let report = render(
            Category::HostTrust,
            BundleVersion::parse(Some(canary), Some(canary)),
        );
        assert_eq!(report, baseline, "malformed metadata must be discarded");
        assert!(!report.contains(canary));
    }
    let keys = baseline
        .lines()
        .filter_map(|line| line.split_once(": ").map(|(key, _)| key))
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [
            "Selected problem",
            "Package version",
            "Bundle version",
            "Bundle build",
            "Target OS",
            "Target architecture",
            "Debug assertions",
            "SSH / SFTP / SSH tunnels",
            "macOS native RDP / serial / AI bridge",
        ]
    );
    assert!(baseline.contains("Selected problem: host-trust"));
    assert!(baseline.contains("Bundle version: unavailable"));
    assert!(baseline.contains("Bundle build: unavailable"));
    assert!(baseline.contains("Problem category is self-reported; no checks were run."));
    assert!(baseline.len() < 1024);
}

#[test]
fn bundle_values_are_numeric_and_bounded() {
    let report = render(
        Category::Other,
        BundleVersion::parse(Some("1.2.0"), Some("1234")),
    );
    assert!(report.contains("Bundle version: 1.2.0\n"));
    assert!(report.contains("Bundle build: 1234\n"));
    assert!(report.contains("Selected problem: other-or-unknown\n"));
    for malformed in ["", "1.2", "1.2.0.0", "1.2.65536", "1.2.0-dev", "1.2. 0"] {
        assert!(
            render(Category::Other, BundleVersion::parse(Some(malformed), None))
                .contains("Bundle version: unavailable")
        );
    }
    for malformed in ["", "+1", "4294967296", "00000000000", "123\n"] {
        assert!(
            render(Category::Other, BundleVersion::parse(None, Some(malformed)))
                .contains("Bundle build: unavailable")
        );
    }
}

#[test]
fn every_category_has_a_distinct_bounded_code_and_platform_flags_are_honest() {
    let categories = [
        Category::Dns,
        Category::Tcp,
        Category::SshHandshake,
        Category::HostTrust,
        Category::Authentication,
        Category::Terminal,
        Category::Files,
        Category::Tunnel,
        Category::RemoteDesktop,
        Category::Inventory,
        Category::Other,
    ];
    let reports = categories.map(|category| render(category, BundleVersion::default()));
    let unique = reports.iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), categories.len());
    for report in reports {
        assert!(report.contains(&format!("Target OS: {}\n", std::env::consts::OS)));
        assert!(report.contains(&format!(
            "Target architecture: {}\n",
            std::env::consts::ARCH
        )));
        assert!(
            report.contains(if cfg!(any(target_os = "macos", target_os = "linux")) {
                "SSH / SFTP / SSH tunnels: included"
            } else {
                "SSH / SFTP / SSH tunnels: not included"
            })
        );
        assert!(report.contains(if cfg!(target_os = "macos") {
            "macOS native RDP / serial / AI bridge: included"
        } else {
            "macOS native RDP / serial / AI bridge: not included"
        }));
    }
}
