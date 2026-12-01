use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use pretty_assertions::assert_eq;
use yt_dlp::client::proxy::{ProxyConfig, ProxyScope, ProxyType};

/// Number of `ProxyType` enum variants.
const EXPECTED_PROXY_TYPE_COUNT: usize = 3;
/// Number of `ProxyScope` enum variants.
const EXPECTED_PROXY_SCOPE_COUNT: usize = 3;
/// Expected count for two-entry `no_proxy` lists.
const EXPECTED_TWO_NO_PROXY_ENTRIES: usize = 2;
/// Expected count for single-entry `no_proxy` lists.
const EXPECTED_ONE_NO_PROXY_ENTRY: usize = 1;
/// Number of distinct configs inserted in the `HashSet` equality test.
const EXPECTED_DISTINCT_CONFIG_COUNT: usize = 4;

/// Representative HTTP proxy URL for unit tests.
const HTTP_PROXY_URL: &str = "http://proxy.example.com:8080";
/// Representative HTTPS proxy URL for unit tests.
const HTTPS_PROXY_URL: &str = "https://proxy.example.com:8443";
/// Representative SOCKS5 proxy URL for unit tests.
const SOCKS5_PROXY_URL: &str = "socks5://proxy.example.com:1080";
/// Malformed proxy URL rejected by `reqwest::Proxy`.
const INVALID_PROXY_URL: &str = "http://[::1";

/// Pairing of a `ProxyType` with a representative URL for matrix tests.
struct ProxyTypeCase {
    proxy_type: ProxyType,
    url: &'static str,
}

/// All `ProxyType` variants paired with typical URLs.
const PROXY_TYPE_CASES: &[ProxyTypeCase] = &[
    ProxyTypeCase {
        proxy_type: ProxyType::Http,
        url: HTTP_PROXY_URL,
    },
    ProxyTypeCase {
        proxy_type: ProxyType::Https,
        url: HTTPS_PROXY_URL,
    },
    ProxyTypeCase {
        proxy_type: ProxyType::Socks5,
        url: SOCKS5_PROXY_URL,
    },
];

/// All `ProxyScope` variants for exhaustive tests.
const ALL_PROXY_SCOPES: &[ProxyScope] = &[ProxyScope::All, ProxyScope::HttpOnly, ProxyScope::HttpsOnly];

fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn assert_all_scopes_build_reqwest_proxy(case: &ProxyTypeCase) {
    for &scope in ALL_PROXY_SCOPES {
        let config = ProxyConfig::new(case.proxy_type, case.url).with_scope(scope);
        assert!(
            config.to_reqwest_proxy().is_ok(),
            "expected to_reqwest_proxy to succeed for type={} scope={}",
            case.proxy_type,
            scope,
        );
    }
}

// ============================== ProxyConfig ==============================

#[test]
fn proxy_config_new() {
    let config = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL);
    assert_eq!(*config.proxy_type(), ProxyType::Http);
    assert_eq!(config.scope(), ProxyScope::All);
    assert_eq!(config.url(), HTTP_PROXY_URL);
    assert!(config.username().is_none());
    assert!(config.password().is_none());
    assert!(config.no_proxy().is_empty());
}

#[test]
fn proxy_config_new_defaults_to_all_scope() {
    for case in PROXY_TYPE_CASES {
        let config = ProxyConfig::new(case.proxy_type, case.url);
        assert_eq!(config.scope(), ProxyScope::All);
    }
}

#[test]
fn proxy_config_with_scope_sets_all_variants() {
    let base = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL);

    let http_only = base.clone().with_scope(ProxyScope::HttpOnly);
    assert_eq!(http_only.scope(), ProxyScope::HttpOnly);

    let https_only = http_only.with_scope(ProxyScope::HttpsOnly);
    assert_eq!(https_only.scope(), ProxyScope::HttpsOnly);

    let back_to_all = https_only.with_scope(ProxyScope::All);
    assert_eq!(back_to_all.scope(), ProxyScope::All);
}

#[test]
fn proxy_config_with_scope_chaining_preserves_all_fields() {
    let no_proxy = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    let config = ProxyConfig::new(ProxyType::Https, HTTPS_PROXY_URL)
        .with_scope(ProxyScope::HttpsOnly)
        .with_auth("alice", "secret")
        .with_no_proxy(no_proxy.clone());

    assert_eq!(*config.proxy_type(), ProxyType::Https);
    assert_eq!(config.scope(), ProxyScope::HttpsOnly);
    assert_eq!(config.url(), HTTPS_PROXY_URL);
    assert_eq!(config.username(), Some("alice"));
    assert_eq!(config.password(), Some("secret"));
    assert_eq!(config.no_proxy(), no_proxy.as_slice());
}

#[test]
fn proxy_config_with_auth() {
    let config = ProxyConfig::new(ProxyType::Socks5, "socks5://proxy:1080").with_auth("user", "pass");
    assert_eq!(config.username(), Some("user"));
    assert_eq!(config.password(), Some("pass"));
}

#[test]
fn proxy_config_with_no_proxy() {
    let config = ProxyConfig::new(ProxyType::Http, "http://proxy:8080")
        .with_no_proxy(vec!["localhost".to_string(), "127.0.0.1".to_string()]);
    assert_eq!(config.no_proxy().len(), EXPECTED_TWO_NO_PROXY_ENTRIES);
    assert_eq!(config.no_proxy(), &["localhost".to_string(), "127.0.0.1".to_string()]);
}

#[test]
fn proxy_config_build_url_no_auth() {
    let config = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL);
    assert_eq!(config.build_url(), HTTP_PROXY_URL);
}

#[test]
fn proxy_config_build_url_with_auth() {
    let config = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL).with_auth("user", "pass");
    assert_eq!(config.build_url(), "http://user:pass@proxy.example.com:8080");
}

#[test]
fn proxy_config_build_url_encodes_special_chars() {
    let config = ProxyConfig::new(ProxyType::Http, "http://proxy:8080").with_auth("user@domain", "p@ss word+1");
    assert_eq!(config.build_url(), "http://user%40domain:p%40ss%20word%2B1@proxy:8080");
}

#[test]
fn proxy_config_build_url_replaces_embedded_userinfo() {
    let config = ProxyConfig::new(ProxyType::Http, "http://old:oldpass@proxy:8080").with_auth("new", "newpass");
    assert_eq!(config.build_url(), "http://new:newpass@proxy:8080");
}

#[test]
fn proxy_config_build_url_no_scheme() {
    let config = ProxyConfig::new(ProxyType::Http, "proxy:8080").with_auth("user", "pass");
    assert_eq!(config.build_url(), "user:pass@proxy:8080");
}

#[test]
fn proxy_config_build_url_ipv6_and_edge_cases() {
    let ipv6 = ProxyConfig::new(ProxyType::Http, "http://[::1]:8080").with_auth("alice", "pw");
    assert_eq!(ipv6.build_url(), "http://alice:pw@[::1]:8080");

    let ipv6_replace = ProxyConfig::new(ProxyType::Http, "http://old:oldpw@[::1]:8080").with_auth("new", "newpw");
    assert_eq!(ipv6_replace.build_url(), "http://new:newpw@[::1]:8080");

    let schemeless_replace = ProxyConfig::new(ProxyType::Http, "old:oldpw@proxy:8080").with_auth("new", "newpw");
    assert_eq!(schemeless_replace.build_url(), "new:newpw@proxy:8080");

    let query_at = ProxyConfig::new(ProxyType::Http, "http://proxy:8080?x=a:b@c").with_auth("u", "p");
    assert_eq!(query_at.build_url(), "http://u:p@proxy:8080?x=a:b@c");

    let path_scheme = ProxyConfig::new(ProxyType::Http, "proxy:8080/http://foo:bar@baz").with_auth("u", "p");
    assert_eq!(path_scheme.build_url(), "u:p@proxy:8080/http://foo:bar@baz");
}

#[test]
fn proxy_config_ytdlp_arg_no_auth() {
    let config = ProxyConfig::new(ProxyType::Http, "http://proxy:8080");
    assert_eq!(config.to_ytdlp_arg(), "http://proxy:8080");
}

#[test]
fn proxy_config_ytdlp_arg_with_auth() {
    let config = ProxyConfig::new(ProxyType::Socks5, "socks5://proxy:1080").with_auth("user", "pass");
    assert_eq!(config.to_ytdlp_arg(), "socks5://user:pass@proxy:1080");
}

#[test]
fn proxy_config_ytdlp_arg_is_independent_of_scope() {
    let expected = "http://alice:secret@proxy.example.com:8080";
    for &scope in ALL_PROXY_SCOPES {
        let config = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL)
            .with_scope(scope)
            .with_auth("alice", "secret");
        assert_eq!(config.to_ytdlp_arg(), expected);
    }
}

#[test]
fn proxy_config_to_reqwest_proxy_all_combinations_succeed() {
    for case in PROXY_TYPE_CASES {
        assert_all_scopes_build_reqwest_proxy(case);
    }
}

#[test]
fn proxy_config_to_reqwest_proxy_with_auth_and_no_proxy_succeeds() {
    let config = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL)
        .with_scope(ProxyScope::All)
        .with_auth("alice", "p@ss word")
        .with_no_proxy(vec!["localhost".to_string(), "127.0.0.1".to_string()]);
    assert!(config.to_reqwest_proxy().is_ok());
}

#[test]
fn proxy_config_to_reqwest_proxy_invalid_url_returns_error() {
    for &scope in ALL_PROXY_SCOPES {
        let config = ProxyConfig::new(ProxyType::Http, INVALID_PROXY_URL).with_scope(scope);
        assert!(
            config.to_reqwest_proxy().is_err(),
            "expected to_reqwest_proxy to reject invalid URL for scope={scope}",
        );
    }
}

#[test]
fn proxy_config_chaining() {
    let config = ProxyConfig::new(ProxyType::Http, "http://proxy:8080")
        .with_auth("user", "pass")
        .with_no_proxy(vec!["localhost".to_string()]);
    assert_eq!(config.username(), Some("user"));
    assert_eq!(config.no_proxy().len(), EXPECTED_ONE_NO_PROXY_ENTRY);
}

#[test]
fn proxy_config_eq_and_hash_match_for_equal_configs() {
    let first = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL)
        .with_scope(ProxyScope::HttpOnly)
        .with_auth("alice", "secret")
        .with_no_proxy(vec!["localhost".to_string()]);
    let second = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL)
        .with_scope(ProxyScope::HttpOnly)
        .with_auth("alice", "secret")
        .with_no_proxy(vec!["localhost".to_string()]);

    assert_eq!(first, second);
    assert_eq!(hash_of(&first), hash_of(&second));
}

#[test]
fn proxy_config_eq_and_hash_distinguish_scope_auth_and_type() {
    let base = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL);
    let different_scope = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL).with_scope(ProxyScope::HttpsOnly);
    let different_auth = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL).with_auth("alice", "secret");
    let different_type = ProxyConfig::new(ProxyType::Https, HTTP_PROXY_URL);

    assert_ne!(base, different_scope);
    assert_ne!(base, different_auth);
    assert_ne!(base, different_type);

    let mut set = HashSet::new();
    set.insert(base);
    set.insert(different_scope);
    set.insert(different_auth);
    set.insert(different_type);
    assert_eq!(set.len(), EXPECTED_DISTINCT_CONFIG_COUNT);
}

// ============================== ProxyScope ==============================

#[test]
fn proxy_scope_default_is_all() {
    assert_eq!(ProxyScope::default(), ProxyScope::All);
}

#[test]
fn proxy_scope_display_formats_all_variants() {
    assert_eq!(format!("{}", ProxyScope::All), "All");
    assert_eq!(format!("{}", ProxyScope::HttpOnly), "HttpOnly");
    assert_eq!(format!("{}", ProxyScope::HttpsOnly), "HttpsOnly");
}

#[test]
fn proxy_scope_eq_distinguishes_variants() {
    assert_eq!(ProxyScope::All, ProxyScope::All);
    assert_ne!(ProxyScope::All, ProxyScope::HttpOnly);
    assert_ne!(ProxyScope::HttpOnly, ProxyScope::HttpsOnly);
    assert_ne!(ProxyScope::All, ProxyScope::HttpsOnly);
}

#[test]
fn proxy_scope_hash_stores_all_distinct_variants() {
    let mut set = HashSet::new();
    for &scope in ALL_PROXY_SCOPES {
        set.insert(scope);
    }
    assert_eq!(set.len(), EXPECTED_PROXY_SCOPE_COUNT);
    assert!(set.contains(&ProxyScope::All));
    assert!(set.contains(&ProxyScope::HttpOnly));
    assert!(set.contains(&ProxyScope::HttpsOnly));
}

// ============================== ProxyType ==============================

#[test]
fn proxy_type_display_http() {
    assert_eq!(format!("{}", ProxyType::Http), "Http");
}

#[test]
fn proxy_type_display_https() {
    assert_eq!(format!("{}", ProxyType::Https), "Https");
}

#[test]
fn proxy_type_display_socks5() {
    assert_eq!(format!("{}", ProxyType::Socks5), "Socks5");
}

#[test]
fn proxy_type_eq() {
    assert_eq!(ProxyType::Http, ProxyType::Http);
    assert_ne!(ProxyType::Http, ProxyType::Https);
    assert_ne!(ProxyType::Https, ProxyType::Socks5);
}

#[test]
fn proxy_type_hash() {
    let mut set = HashSet::new();
    set.insert(ProxyType::Http);
    set.insert(ProxyType::Https);
    set.insert(ProxyType::Socks5);
    assert_eq!(set.len(), EXPECTED_PROXY_TYPE_COUNT);
    assert!(set.contains(&ProxyType::Http));
}

// ============================== ProxyConfig Display & Debug ==============================

#[test]
fn proxy_config_display_no_auth() {
    let config = ProxyConfig::new(ProxyType::Http, "http://proxy:8080");
    let display = format!("{config}");
    assert_eq!(
        display,
        "ProxyConfig(type=Http, scope=All, url=http://proxy:8080, auth=false)"
    );
}

#[test]
fn proxy_config_display_with_auth() {
    let config = ProxyConfig::new(ProxyType::Socks5, "socks5://proxy:1080").with_auth("user", "pass");
    let display = format!("{config}");
    assert_eq!(
        display,
        "ProxyConfig(type=Socks5, scope=All, url=socks5://proxy:1080, auth=true)"
    );
}

#[test]
fn proxy_config_display_with_non_default_scopes() {
    let http_only = ProxyConfig::new(ProxyType::Http, "http://proxy:8080").with_scope(ProxyScope::HttpOnly);
    assert_eq!(
        format!("{http_only}"),
        "ProxyConfig(type=Http, scope=HttpOnly, url=http://proxy:8080, auth=false)"
    );

    let https_only = ProxyConfig::new(ProxyType::Https, "https://proxy:8443")
        .with_scope(ProxyScope::HttpsOnly)
        .with_auth("alice", "secret");
    assert_eq!(
        format!("{https_only}"),
        "ProxyConfig(type=Https, scope=HttpsOnly, url=https://proxy:8443, auth=true)"
    );
}

#[test]
fn proxy_config_debug() {
    let config = ProxyConfig::new(ProxyType::Http, "http://proxy:8080");
    let debug = format!("{config:?}");
    assert!(debug.contains("ProxyConfig"));
    assert!(debug.contains("Http"));
}

#[test]
fn proxy_config_debug_redacts_password() {
    let config = ProxyConfig::new(ProxyType::Http, HTTP_PROXY_URL).with_auth("alice", "super-secret-password");
    let debug = format!("{config:?}");

    assert!(debug.contains("alice"));
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("super-secret-password"));
}

#[test]
fn proxy_config_display_and_debug_redact_embedded_url_password() {
    let config = ProxyConfig::new(ProxyType::Http, "http://alice:embedded-secret@proxy:8080");
    let display = format!("{config}");
    let debug = format!("{config:?}");

    assert_eq!(
        display,
        "ProxyConfig(type=Http, scope=All, url=http://alice:[REDACTED]@proxy:8080, auth=false)"
    );
    assert!(display.contains("[REDACTED]"));
    assert!(!display.contains("embedded-secret"));

    assert!(debug.contains("alice"));
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("embedded-secret"));
}

#[test]
fn proxy_config_display_redacts_embedded_password_edge_cases() {
    let ipv6 = ProxyConfig::new(ProxyType::Http, "http://user:pass@[::1]:8080");
    assert_eq!(
        format!("{ipv6}"),
        "ProxyConfig(type=Http, scope=All, url=http://user:[REDACTED]@[::1]:8080, auth=false)"
    );

    let user_only = ProxyConfig::new(ProxyType::Http, "http://user@proxy:8080");
    assert_eq!(
        format!("{user_only}"),
        "ProxyConfig(type=Http, scope=All, url=http://user@proxy:8080, auth=false)"
    );

    let empty_pw = ProxyConfig::new(ProxyType::Http, "http://user:@proxy:8080");
    assert_eq!(
        format!("{empty_pw}"),
        "ProxyConfig(type=Http, scope=All, url=http://user:[REDACTED]@proxy:8080, auth=false)"
    );

    let special_pw = ProxyConfig::new(ProxyType::Http, "http://user:p:a@ss@proxy:8080");
    assert_eq!(
        format!("{special_pw}"),
        "ProxyConfig(type=Http, scope=All, url=http://user:[REDACTED]@proxy:8080, auth=false)"
    );

    let schemeless = ProxyConfig::new(ProxyType::Http, "user:secret@proxy:8080");
    assert_eq!(
        format!("{schemeless}"),
        "ProxyConfig(type=Http, scope=All, url=user:[REDACTED]@proxy:8080, auth=false)"
    );

    let malformed_prefix = ProxyConfig::new(ProxyType::Http, "user:secret@http://proxy:8080");
    assert_eq!(
        format!("{malformed_prefix}"),
        "ProxyConfig(type=Http, scope=All, url=user:[REDACTED]@http://proxy:8080, auth=false)"
    );

    let query_token = ProxyConfig::new(ProxyType::Http, "http://proxy:8080?x=a:b@c");
    assert_eq!(
        format!("{query_token}"),
        "ProxyConfig(type=Http, scope=All, url=http://proxy:8080?x=a:b@c, auth=false)"
    );
}
