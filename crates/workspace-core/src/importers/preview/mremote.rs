//! Bounded, non-resolving mRemoteNG XML metadata preview.
use super::{
    Fields, FindingKind, ImportError, MAX_TEXT, Preview, Protocol, field_name, finish, push_row,
    report, row, text_value,
};
use super::{Finding, MAX_GROUP_DEPTH, PreviewRow};

#[derive(Clone, Copy, Default)]
struct XmlEffective<'a> {
    hostname: Option<&'a str>,
    port: Option<&'a str>,
    protocol: Option<&'a str>,
    username: Option<&'a str>,
    domain: Option<&'a str>,
    route_unsupported: bool,
}
fn yes(raw: Option<&str>) -> bool {
    raw.is_some_and(|s| s.eq_ignore_ascii_case("true") || s == "1")
}
fn active(raw: Option<&str>) -> bool {
    raw.is_some_and(|s| {
        !s.is_empty()
            && !matches!(
                s.to_ascii_lowercase().as_str(),
                "false" | "none" | "0" | "never"
            )
    })
}

fn xml_value<'a>(
    node: roxmltree::Node<'a, 'a>,
    field: &str,
    inherit: &str,
    parent: Option<&'a str>,
) -> Option<&'a str> {
    if yes(node.attribute(inherit)) {
        parent
    } else {
        node.attribute(field).filter(|s| !s.is_empty())
    }
}

fn xml_effective<'a>(node: roxmltree::Node<'a, 'a>, parent: XmlEffective<'a>) -> XmlEffective<'a> {
    XmlEffective {
        hostname: xml_value(node, "Hostname", "InheritHostname", parent.hostname),
        port: xml_value(node, "Port", "InheritPort", parent.port),
        protocol: xml_value(node, "Protocol", "InheritProtocol", parent.protocol),
        username: xml_value(node, "Username", "InheritUsername", parent.username),
        domain: xml_value(node, "Domain", "InheritDomain", parent.domain),
        route_unsupported: parent.route_unsupported
            || active(node.attribute("UseRDGateway"))
            || active(node.attribute("RDGatewayUsageMethod"))
            || active(node.attribute("GatewayUsageMethod"))
            || active(node.attribute("ProxyType"))
            || active(node.attribute("RDGatewayHostname"))
            || active(node.attribute("GatewayHostname"))
            || active(node.attribute("Proxy"))
            || active(node.attribute("ProxyHostname"))
            || active(node.attribute("ProxyHost"))
            || active(node.attribute("SSHOptions")),
    }
}

fn inspect_xml_fields(node: roxmltree::Node<'_, '_>, row: &mut PreviewRow) {
    for attr in node.attributes() {
        let name = attr.name().to_ascii_lowercase();
        match name.as_str() {
            "name" | "type" | "hostname" | "port" | "protocol" | "username" | "domain"
            | "inheritusername" | "inheritdomain" | "inherithostname" | "inheritport"
            | "inheritprotocol" => {}
            _ if name.contains("password")
                || name.contains("passphrase")
                || name.contains("credential") =>
            {
                row.report("Credentials", FindingKind::CredentialIgnored, false)
            }
            _ if name.contains("trusted")
                || name.contains("fingerprint")
                || name.contains("hostkey") =>
            {
                row.report("HostTrust", FindingKind::TrustIgnored, false)
            }
            _ if name.contains("command") && active(Some(attr.value())) => {
                row.report("Command", FindingKind::CommandIgnored, true)
            }
            "userdgateway"
            | "rdgatewayusagemethod"
            | "gatewayusagemethod"
            | "rdgatewayhostname"
            | "gatewayhostname"
            | "proxy"
            | "proxytype"
            | "proxyhostname"
            | "proxyhost"
                if active(Some(attr.value())) =>
            {
                row.report("Gateway/Proxy", FindingKind::RouteRequiresReview, true)
            }
            _ => row.report(
                field_name(attr.name()),
                FindingKind::UnsupportedField,
                false,
            ),
        }
    }
}

pub(super) fn parse(content: &str, result: &mut Preview) -> Result<(), ImportError> {
    // This already-locked parser has no external loader. DTDs are prohibited,
    // including internal entity definitions and external system identifiers.
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 20_000,
            ..Default::default()
        },
    )
    .map_err(|error| {
        if matches!(
            error,
            roxmltree::Error::NodesLimitReached
                | roxmltree::Error::AttributesLimitReached
                | roxmltree::Error::NamespacesLimitReached
        ) {
            ImportError::TooLarge
        } else {
            ImportError::InvalidDocument
        }
    })?;
    let root = doc.root_element();
    if root.tag_name().name() != "Connections"
        || root
            .tag_name()
            .namespace()
            .is_some_and(|ns| ns != "http://mremoteng.org" && ns != "https://mremoteng.org")
    {
        return Err(ImportError::InvalidDocument);
    }
    if active(root.attribute("FullFileEncryption"))
        || root
            .children()
            .any(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("EncryptedData"))
    {
        return Err(ImportError::EncryptedDocument);
    }
    if root.attribute("Protected").is_some() {
        report(
            &mut result.findings,
            "Protection metadata",
            FindingKind::CredentialIgnored,
            false,
        );
    }
    let mut root_row = row(Some("Connections".into()));
    inspect_xml_fields(root, &mut root_row);
    result.findings.extend(root_row.findings);
    let inherited = result.findings.clone();
    let parent = xml_effective(root, XmlEffective::default());
    for child in root.children().filter(|n| n.is_element()) {
        xml_node(child, parent, &[], &inherited, 0, result)?;
    }
    Ok(())
}
fn xml_node<'a>(
    node: roxmltree::Node<'a, 'a>,
    parent: XmlEffective<'a>,
    groups: &[String],
    inherited: &[Finding],
    depth: usize,
    result: &mut Preview,
) -> Result<(), ImportError> {
    if depth > MAX_GROUP_DEPTH {
        return Err(ImportError::TooDeep);
    }
    if node.tag_name().name() != "Node" {
        return Err(ImportError::InvalidDocument);
    }
    let effective = xml_effective(node, parent);
    let mut row = row(node.attribute("Name").and_then(|s| text_value(s, MAX_TEXT)));
    let invalid_name = !row.findings.is_empty();
    row.findings.extend_from_slice(inherited);
    inspect_xml_fields(node, &mut row);
    match node.attribute("Type") {
        Some("Container") => {
            // If a group name is invalid, fail instead of folding its children
            // into the wrong group.
            if invalid_name {
                return Err(ImportError::InvalidDocument);
            }
            let mut nested = groups.to_vec();
            nested.push(row.label);
            for child in node.children().filter(|n| n.is_element()) {
                xml_node(child, effective, &nested, &row.findings, depth + 1, result)?;
            }
        }
        Some("Connection") => {
            if node.children().any(|n| n.is_element()) {
                row.report("Connection children", FindingKind::InvalidRecord, true);
            }
            let protocol = match effective.protocol {
                Some("SSH2" | "SSH") => Some(Protocol::Ssh),
                Some("RDP") => Some(Protocol::Rdp),
                _ => None,
            };
            let port = effective
                .port
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|p| *p > 0);
            if effective.port.is_some() && port.is_none() {
                row.report("Port", FindingKind::InvalidField, true);
            }
            for name in ["Hostname", "Port", "Protocol", "Username", "Domain"] {
                if yes(node.attribute(format!("Inherit{name}").as_str())) {
                    let value = match name {
                        "Hostname" => effective.hostname,
                        "Port" => effective.port,
                        "Protocol" => effective.protocol,
                        "Username" => effective.username,
                        _ => effective.domain,
                    };
                    if value.is_none() {
                        row.report("Inherited field", FindingKind::ContextNotEvaluated, true);
                    }
                }
            }
            if effective.route_unsupported {
                row.report("Gateway/Proxy", FindingKind::RouteRequiresReview, true);
            }
            let fields = Fields {
                protocol,
                host: effective.hostname.map(str::to_owned),
                port: if effective.port.is_some() && port.is_none() {
                    Some(0)
                } else {
                    port
                },
                account: effective.username.map(str::to_owned),
                domain: effective.domain.map(str::to_owned),
                ..Default::default()
            };
            push_row(result, finish(row, fields, groups.to_vec()))?;
        }
        _ => {
            row.report("Type", FindingKind::InvalidRecord, true);
            push_row(result, row)?;
        }
    }
    Ok(())
}
