//! Custom host mappings (`curl --resolve`): per-project and global hostname
//! to IP address overrides for desktop GUI and `cyberapi-cli`.
//!
//! Pure domain matching, template evaluation, IPv4/IPv6 validation, and CLI
//! `--resolve` parsing. Never used on `cyberapi-bridge`.

use crate::send::PrepareError;
use crate::template::TemplateError;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv6Addr};

fn default_true() -> bool {
    true
}

/// A single domain-to-IP mapping rule (like `curl --resolve`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HostMapping {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub address: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl Default for HostMapping {
    fn default() -> Self {
        Self {
            enabled: true,
            host: String::new(),
            port: None,
            address: String::new(),
            description: String::new(),
        }
    }
}

/// Returns whether `host` is a valid host mapping pattern:
/// an exact hostname, a subdomain wildcard (`*.example.com`), or `*` (which
/// only matches when a port is also specified).
pub fn is_valid_host_pattern(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) || trimmed.contains(['/', ':', '?', '#']) {
        return false;
    }
    if trimmed == "*" {
        return true;
    }
    if let Some(suffix) = trimmed.strip_prefix("*.") {
        return !suffix.is_empty()
            && !suffix.starts_with('.')
            && !suffix.ends_with('.')
            && !suffix.contains('*')
            && !suffix.contains("..");
    }
    !trimmed.contains('*') && !trimmed.starts_with('.') && !trimmed.ends_with('.') && !trimmed.contains("..")
}

/// Parses an IPv4 or IPv6 address literal (allowing optional `[...]` brackets
/// around an IPv6 address).
pub fn parse_ip_literal(text: &str) -> Option<IpAddr> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        return inner.trim().parse::<Ipv6Addr>().ok().map(IpAddr::V6);
    }
    trimmed.parse::<IpAddr>().ok()
}

fn normalize_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

/// Scores how specifically `rule` matches normalized `host` and `port`
/// (`None` if disabled, invalid, or unmatched).
///
/// Specificity order: exact host > `*.domain` wildcard > `*` (requires
/// `port.is_some()`), and within each host kind, exact `Some(port)` > `None`.
fn match_score(rule: &HostMapping, normalized_host: &str, port: u16) -> Option<u8> {
    if !rule.enabled {
        return None;
    }
    if let Some(rule_port) = rule.port
        && rule_port != port
    {
        return None;
    }
    let pattern = rule.host.trim();
    if !is_valid_host_pattern(pattern) {
        return None;
    }
    let pattern = pattern.to_ascii_lowercase();
    let host_score = if pattern == "*" {
        if rule.port.is_some() { 0 } else { return None }
    } else if let Some(suffix) = pattern.strip_prefix("*.") {
        let matches = normalized_host.len() > suffix.len() + 1
            && normalized_host.ends_with(suffix)
            && normalized_host.as_bytes()[normalized_host.len() - suffix.len() - 1] == b'.';
        if matches { 1 } else { return None }
    } else if pattern == normalized_host {
        2
    } else {
        return None;
    };
    let port_score = u8::from(rule.port.is_some());
    Some(host_score * 2 + port_score)
}

fn best_in<'a>(rules: &'a [HostMapping], normalized_host: &str, port: u16) -> Option<&'a HostMapping> {
    let mut best: Option<(u8, &'a HostMapping)> = None;
    for rule in rules {
        let Some(score) = match_score(rule, normalized_host, port) else {
            continue;
        };
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, rule));
        }
    }
    best.map(|(_, rule)| rule)
}

/// Returns the winning enabled rule for `(host, port)`, checking `project_rules`
/// before `global_rules`.
pub fn matching_rule<'a>(
    project_rules: &'a [HostMapping],
    global_rules: &'a [HostMapping],
    host: &str,
    port: u16,
) -> Option<&'a HostMapping> {
    let normalized = normalize_host(host);
    if normalized.is_empty() || normalized.parse::<IpAddr>().is_ok() {
        return None;
    }
    best_in(project_rules, &normalized, port).or_else(|| best_in(global_rules, &normalized, port))
}

/// Resolves the target IP override for `(host, port)`.
///
/// Project rules take precedence over global `SendPrefs` rules. Template
/// expressions inside the winning rule's `address` (such as `{{GRAY_IP}}`) are
/// evaluated via `eval` and validated as an IPv4 or IPv6 `IpAddr`.
pub fn resolve_host_mapping(
    project_rules: &[HostMapping],
    global_rules: &[HostMapping],
    host: &str,
    port: u16,
    eval: impl Fn(&str) -> Result<String, TemplateError>,
) -> Result<Option<IpAddr>, PrepareError> {
    let Some(rule) = matching_rule(project_rules, global_rules, host, port) else {
        return Ok(None);
    };
    let evaluated = eval(&rule.address).map_err(|source| PrepareError::Template { source })?;
    let ip = parse_ip_literal(&evaluated).ok_or_else(|| PrepareError::HostMapping {
        host: host.trim().to_string(),
        address: evaluated.trim().to_string(),
    })?;
    Ok(Some(ip))
}

/// Parses a CLI `--resolve <HOST:PORT:IP>` argument (curl syntax), supporting
/// exact hosts, `*.domain` wildcards, `*` host, IPv4, bracketed IPv6 (`[::1]`),
/// and unbracketed IPv6 (`::1`).
pub fn parse_resolve(spec: &str) -> Result<HostMapping, String> {
    let trimmed = spec.trim();
    let Some((raw_host, rest)) = trimmed.split_once(':') else {
        return Err(format!("{spec:?} must be HOST:PORT:IP"));
    };
    let Some((raw_port, raw_addr)) = rest.split_once(':') else {
        return Err(format!("{spec:?} must be HOST:PORT:IP"));
    };
    let host = raw_host.trim();
    if !is_valid_host_pattern(host) {
        return Err(format!("{spec:?}: invalid host pattern {host:?}"));
    }
    let port: u16 = raw_port
        .trim()
        .parse()
        .map_err(|_| format!("{spec:?}: invalid port {raw_port:?}"))?;
    if port == 0 {
        return Err(format!("{spec:?}: port must be between 1 and 65535"));
    }
    let ip = parse_ip_literal(raw_addr).ok_or_else(|| format!("{spec:?}: invalid IP address {raw_addr:?}"))?;
    Ok(HostMapping {
        enabled: true,
        host: host.to_string(),
        port: Some(port),
        address: ip.to_string(),
        description: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn rule(host: &str, port: Option<u16>, address: &str) -> HostMapping {
        HostMapping {
            enabled: true,
            host: host.into(),
            port,
            address: address.into(),
            description: String::new(),
        }
    }

    fn no_tpl(text: &str) -> Result<String, TemplateError> {
        Ok(text.to_string())
    }

    #[test]
    fn exact_wildcard_and_star_host_and_port_matching_rules() {
        let rules = vec![
            rule("*.example.com", None, "10.0.0.1"),
            rule("API.Example.Com", Some(8443), "10.0.0.2"),
            rule("*", Some(9000), "10.0.0.3"),
            HostMapping {
                enabled: false,
                ..rule("disabled.example.com", None, "10.0.0.4")
            },
            // `*` without a port must never match.
            rule("*", None, "10.0.0.99"),
        ];

        assert_eq!(
            resolve_host_mapping(&rules, &[], "api.example.com", 8443, no_tpl).expect("ok"),
            Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)))
        );
        // Port 443 does not match `:8443`, falls back to wildcard `*.example.com`.
        assert_eq!(
            resolve_host_mapping(&rules, &[], "api.example.com", 443, no_tpl).expect("ok"),
            Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)))
        );
        assert_eq!(
            resolve_host_mapping(&rules, &[], "sub.a.example.com", 80, no_tpl).expect("ok"),
            Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)))
        );
        // Bare domain must NOT match `*.example.com`.
        assert_eq!(
            resolve_host_mapping(&rules, &[], "example.com", 443, no_tpl).expect("ok"),
            None
        );
        // `*` matches only when port matches `Some(9000)`.
        assert_eq!(
            resolve_host_mapping(&rules, &[], "example.com", 9000, no_tpl).expect("ok"),
            Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 3)))
        );
        // Disabled rule is skipped, falls back to wildcard `*.example.com`.
        assert_eq!(
            resolve_host_mapping(&rules, &[], "disabled.example.com", 443, no_tpl).expect("ok"),
            Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)))
        );
        // IP literals never trigger DNS host overrides.
        assert_eq!(
            resolve_host_mapping(&rules, &[], "127.0.0.1", 9000, no_tpl).expect("ok"),
            None
        );
    }

    #[test]
    fn project_rules_take_precedence_over_global_rules_and_support_templates() {
        let project = vec![rule("*.example.com", None, " {{GRAY_IP}} ")];
        let global = vec![
            rule("api.example.com", Some(443), "10.0.0.99"),
            rule("other.test", None, "[::1]"),
        ];
        let eval = |text: &str| Ok(text.replace("{{GRAY_IP}}", "192.168.10.20"));

        // Project wildcard takes precedence over global exact match.
        assert_eq!(
            resolve_host_mapping(&project, &global, "api.example.com", 443, eval).expect("ok"),
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 10, 20)))
        );
        // Unmatched in project falls back to global (bracketed IPv6).
        assert_eq!(
            resolve_host_mapping(&project, &global, "other.test", 80, eval).expect("ok"),
            Some(IpAddr::V6(Ipv6Addr::LOCALHOST))
        );
        // Invalid IP after template evaluation surfaces PrepareError::HostMapping.
        let bad = vec![rule("bad.test", None, "{{GRAY_IP}}")];
        let err = resolve_host_mapping(&bad, &[], "bad.test", 80, |_| Ok("not-an-ip".into())).expect_err("bad ip");
        assert_eq!(
            err,
            PrepareError::HostMapping {
                host: "bad.test".into(),
                address: "not-an-ip".into()
            }
        );
        // Template error propagates as PrepareError::Template.
        let err = resolve_host_mapping(&bad, &[], "bad.test", 80, |_| {
            Err(TemplateError::EnvUnset { name: "GRAY_IP".into() })
        })
        .expect_err("tpl err");
        assert!(matches!(err, PrepareError::Template { .. }));
    }

    #[test]
    fn cli_resolve_parses_ipv4_bracketed_and_unbracketed_ipv6_and_star_host() {
        assert_eq!(
            parse_resolve("api.example.com:443:127.0.0.1").expect("ipv4"),
            rule("api.example.com", Some(443), "127.0.0.1")
        );
        assert_eq!(
            parse_resolve("example.com:443:[::1]").expect("bracketed ipv6"),
            rule("example.com", Some(443), "::1")
        );
        assert_eq!(
            parse_resolve("example.com:443:::1").expect("unbracketed ipv6"),
            rule("example.com", Some(443), "::1")
        );
        assert_eq!(
            parse_resolve("example.com:8080:2001:db8::1").expect("unbracketed v6"),
            rule("example.com", Some(8080), "2001:db8::1")
        );
        assert_eq!(
            parse_resolve("*:443:127.0.0.1").expect("star host"),
            rule("*", Some(443), "127.0.0.1")
        );
        assert_eq!(
            parse_resolve("*.example.com:8443:10.0.0.5").expect("wildcard"),
            rule("*.example.com", Some(8443), "10.0.0.5")
        );

        for invalid in [
            "",
            "example.com:443",
            ":443:127.0.0.1",
            "example.com:0:127.0.0.1",
            "example.com:abc:127.0.0.1",
            "example.com:443:not-an-ip",
            "example.com:443:[::1",
            "example.com:443:[127.0.0.1]",
            "*bad.com:443:127.0.0.1",
        ] {
            assert!(parse_resolve(invalid).is_err(), "expected error for {invalid:?}");
        }
    }

    #[test]
    fn host_mapping_json_defaults_enabled_true() {
        let parsed: HostMapping =
            serde_json::from_str(r#"{"host":"api.example.com","address":"127.0.0.1"}"#).expect("json");
        assert!(parsed.enabled);
        assert_eq!(parsed.port, None);
        assert_eq!(parsed.description, "");
    }
}
