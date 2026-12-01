//! Proxy configuration for HTTP, HTTPS, and SOCKS5 proxies.
//!
//! This module provides proxy configuration for both the in-process `reqwest` HTTP client
//! and the `yt-dlp` command-line tool.

use std::borrow::Cow;
use std::fmt;

use reqwest::{NoProxy, Proxy};
use url::form_urlencoded;

/// Delimiter separating a URL scheme from its authority component.
const SCHEME_SEPARATOR: &str = "://";
/// Delimiter separating userinfo from host in a URL authority.
const USERINFO_DELIMITER: char = '@';
/// Delimiter separating username from password in URL userinfo.
const CREDENTIAL_DELIMITER: char = ':';
/// Characters that terminate a URL authority component.
const AUTHORITY_DELIMITERS: &[char] = &['/', '?', '#'];
/// Placeholder substituted for passwords in logs, `Debug`, and `Display` output.
const REDACTED_PASSWORD: &str = "[REDACTED]";

/// Percent-encodes a URL userinfo component using RFC 3986 space encoding (`%20`).
fn percent_encode_userinfo(input: &str) -> String {
    form_urlencoded::byte_serialize(input.as_bytes())
        .map(|chunk| if chunk == "+" { "%20" } else { chunk })
        .collect()
}

/// Returns the authority prefix (up to the first `/`, `?`, or `#`) of `rest`.
fn authority_slice(rest: &str) -> &str {
    rest.find(AUTHORITY_DELIMITERS).map_or(rest, |end| &rest[..end])
}

/// Strips any existing `userinfo@` prefix from the authority portion of `rest`.
fn strip_userinfo(rest: &str) -> &str {
    let authority = authority_slice(rest);
    authority
        .rfind(USERINFO_DELIMITER)
        .map_or(rest, |at| &rest[at + USERINFO_DELIMITER.len_utf8()..])
}

/// Returns `true` when `scheme` conforms to RFC 3986 (`ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`).
fn is_valid_scheme(scheme: &str) -> bool {
    let Some((&first, rest)) = scheme.as_bytes().split_first() else {
        return false;
    };
    let valid_first = first.is_ascii_alphabetic();
    let valid_rest = rest
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    valid_first && valid_rest
}

/// Finds the byte offset of the scheme separator when it precedes any authority delimiter
/// and is preceded by a syntactically valid RFC 3986 scheme.
fn scheme_separator_index(url: &str) -> Option<usize> {
    let idx = url.find(SCHEME_SEPARATOR)?;
    let authority_end = url.find(AUTHORITY_DELIMITERS).unwrap_or(url.len());
    (idx < authority_end && is_valid_scheme(&url[..idx])).then_some(idx)
}

/// Redacts any embedded password in a proxy URL (`scheme://user:pass@host` or `user:pass@host`).
///
/// Borrows `url` without allocating when no embedded password is present.
fn redact_url_credentials(url: &str) -> Cow<'_, str> {
    let (prefix, rest) = match scheme_separator_index(url) {
        Some(idx) => url.split_at(idx + SCHEME_SEPARATOR.len()),
        None => ("", url),
    };

    let authority = authority_slice(rest);
    let Some(at) = authority.rfind(USERINFO_DELIMITER) else {
        return Cow::Borrowed(url);
    };

    let userinfo = &authority[..at];
    let Some((user, _password)) = userinfo.split_once(CREDENTIAL_DELIMITER) else {
        return Cow::Borrowed(url);
    };

    let host_and_rest = &rest[at + USERINFO_DELIMITER.len_utf8()..];
    Cow::Owned(format!("{prefix}{user}:{REDACTED_PASSWORD}@{host_and_rest}"))
}

/// Proxy authentication credentials with redacted `Debug` output.
#[derive(Clone, Hash, PartialEq, Eq)]
struct ProxyAuth {
    username: String,
    password: String,
}

impl fmt::Debug for ProxyAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyAuth")
            .field("username", &self.username)
            .field("password", &REDACTED_PASSWORD)
            .finish()
    }
}

/// Outbound request scheme scope for the in-process `reqwest` HTTP client.
///
/// `ProxyScope` controls which outbound request schemes (`http://`, `https://`, or both)
/// are routed through the proxy when converting a [`ProxyConfig`] via
/// [`ProxyConfig::to_reqwest_proxy`].
///
/// Note that `yt-dlp`'s `--proxy` CLI flag always routes all HTTP and HTTPS traffic through
/// the configured proxy URL regardless of `ProxyScope`.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub enum ProxyScope {
    /// Routes both `http://` and `https://` requests through the proxy (default).
    #[default]
    All,
    /// Routes only `http://` requests through the proxy (`https://` requests go direct).
    HttpOnly,
    /// Routes only `https://` requests through the proxy (`http://` requests go direct).
    HttpsOnly,
}

/// Kind of proxy server configured in a [`ProxyConfig`].
///
/// The proxy URL scheme (`http://`, `https://`, `socks5://`) controls the proxy transport
/// protocol, while `ProxyType` describes the server kind. Neither restricts which outbound
/// request schemes are intercepted: by default, all proxy types route both `http://` and
/// `https://` requests through the proxy ([`ProxyScope::All`]). Callers can restrict
/// in-process `reqwest` routing to a single scheme with [`ProxyConfig::with_scope`].
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum ProxyType {
    /// HTTP proxy server (typically `http://host:port`; tunnels HTTPS via `CONNECT`).
    Http,
    /// HTTPS proxy server (TLS-encrypted connection to the proxy itself, typically `https://host:port`).
    Https,
    /// SOCKS5 proxy server (typically `socks5://host:port` or `socks5h://host:port`).
    ///
    /// `yt-dlp --proxy` supports SOCKS5 natively; in-process `reqwest` SOCKS5 routing
    /// requires enabling `reqwest`'s `socks` feature.
    Socks5,
}

/// Proxy configuration supporting HTTP, HTTPS, and SOCKS5 proxies.
///
/// By default, a [`ProxyConfig`] uses [`ProxyScope::All`], routing both `http://` and
/// `https://` requests through the proxy for both `reqwest` and `yt-dlp`.
///
/// # Examples
///
/// ```rust
/// use yt_dlp::client::proxy::{ProxyConfig, ProxyScope, ProxyType};
///
/// // Default scope (`ProxyScope::All`): routes both http:// and https:// requests
/// let proxy = ProxyConfig::new(ProxyType::Http, "http://proxy.example.com:8080");
/// assert_eq!(proxy.scope(), ProxyScope::All);
/// assert_eq!(*proxy.proxy_type(), ProxyType::Http);
///
/// // Restrict reqwest to proxy only https:// requests (http:// goes direct)
/// let https_only = ProxyConfig::new(ProxyType::Https, "https://proxy.example.com:8443")
///     .with_scope(ProxyScope::HttpsOnly);
/// assert_eq!(https_only.scope(), ProxyScope::HttpsOnly);
///
/// // Restrict reqwest to proxy only http:// requests (https:// goes direct)
/// let http_only = ProxyConfig::new(ProxyType::Http, "http://proxy.example.com:8080")
///     .with_scope(ProxyScope::HttpOnly);
/// assert_eq!(http_only.scope(), ProxyScope::HttpOnly);
///
/// // SOCKS5 proxy with authentication and no-proxy bypass list
/// let socks5 = ProxyConfig::new(ProxyType::Socks5, "socks5://proxy.example.com:1080")
///     .with_auth("username", "password")
///     .with_no_proxy(vec!["localhost".to_string(), "127.0.0.1".to_string()]);
/// assert_eq!(*socks5.proxy_type(), ProxyType::Socks5);
/// assert_eq!(socks5.no_proxy(), &["localhost", "127.0.0.1"]);
/// ```
#[derive(Clone, Hash, PartialEq, Eq)]
pub struct ProxyConfig {
    proxy_type: ProxyType,
    scope: ProxyScope,
    url: String,
    auth: Option<ProxyAuth>,
    no_proxy: Vec<String>,
}

impl ProxyConfig {
    /// Creates a new proxy configuration with [`ProxyScope::All`] as the default scope.
    ///
    /// # Arguments
    ///
    /// * `proxy_type` - The proxy server kind (`Http`, `Https`, or `Socks5`).
    /// * `url` - The proxy URL (e.g., `"http://proxy.example.com:8080"`).
    ///
    /// # Returns
    ///
    /// A new [`ProxyConfig`] instance routing all HTTP and HTTPS traffic by default.
    #[must_use]
    pub fn new(proxy_type: ProxyType, url: impl Into<String>) -> Self {
        let url = url.into();

        tracing::debug!(
            proxy_type = ?proxy_type,
            url = %redact_url_credentials(&url),
            "🔧 Creating proxy config"
        );

        Self {
            proxy_type,
            scope: ProxyScope::All,
            url,
            auth: None,
            no_proxy: Vec::new(),
        }
    }

    /// Sets the outbound request scheme scope for the in-process `reqwest` HTTP client.
    ///
    /// This only affects [`ProxyConfig::to_reqwest_proxy`]; `yt-dlp`'s `--proxy` CLI flag
    /// always routes all HTTP and HTTPS traffic through the proxy URL.
    ///
    /// # Arguments
    ///
    /// * `scope` - Which outbound request schemes (`All`, `HttpOnly`, or `HttpsOnly`) to route through the proxy.
    ///
    /// # Returns
    ///
    /// `Self` for method chaining.
    #[must_use]
    pub fn with_scope(mut self, scope: ProxyScope) -> Self {
        tracing::debug!(scope = ?scope, "🔧 Setting proxy scope");

        self.scope = scope;
        self
    }

    /// Adds authentication credentials to the proxy.
    ///
    /// # Arguments
    ///
    /// * `username` - The proxy username.
    /// * `password` - The proxy password.
    ///
    /// # Returns
    ///
    /// `Self` for method chaining.
    #[must_use]
    pub fn with_auth(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        let username = username.into();

        tracing::debug!(
            username = %username,
            "🔧 Adding proxy authentication"
        );

        self.auth = Some(ProxyAuth {
            username,
            password: password.into(),
        });
        self
    }

    /// Sets the list of domains that should bypass the proxy.
    ///
    /// This only applies to the in-process `reqwest` HTTP client ([`ProxyConfig::to_reqwest_proxy`])
    /// and is not forwarded as a `yt-dlp` CLI flag (`yt-dlp` uses the `NO_PROXY` environment variable).
    ///
    /// # Arguments
    ///
    /// * `no_proxy` - List of domains to bypass (e.g., `["localhost", "127.0.0.1"]`).
    ///
    /// # Returns
    ///
    /// `Self` for method chaining.
    #[must_use]
    pub fn with_no_proxy(mut self, no_proxy: Vec<String>) -> Self {
        tracing::debug!(
            no_proxy = ?no_proxy,
            count = no_proxy.len(),
            "🔧 Setting no-proxy list"
        );

        self.no_proxy = no_proxy;
        self
    }

    /// Returns the proxy type.
    ///
    /// # Returns
    ///
    /// A reference to the configured [`ProxyType`].
    #[must_use]
    pub fn proxy_type(&self) -> &ProxyType {
        &self.proxy_type
    }

    /// Returns the configured outbound request scheme scope.
    ///
    /// # Returns
    ///
    /// The configured [`ProxyScope`].
    #[must_use]
    pub fn scope(&self) -> ProxyScope {
        self.scope
    }

    /// Returns the proxy URL.
    ///
    /// # Returns
    ///
    /// The proxy URL as a string slice.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Returns the username if authentication is configured.
    ///
    /// # Returns
    ///
    /// The proxy username, or `None` if no authentication is set.
    #[must_use]
    pub fn username(&self) -> Option<&str> {
        self.auth.as_ref().map(|auth| auth.username.as_str())
    }

    /// Returns the password if authentication is configured.
    ///
    /// # Returns
    ///
    /// The proxy password, or `None` if no authentication is set.
    #[must_use]
    pub fn password(&self) -> Option<&str> {
        self.auth.as_ref().map(|auth| auth.password.as_str())
    }

    /// Returns the no-proxy list.
    ///
    /// # Returns
    ///
    /// A slice of domain strings that should bypass the proxy.
    #[must_use]
    pub fn no_proxy(&self) -> &[String] {
        &self.no_proxy
    }

    /// Returns the proxy URL with any embedded password redacted as `[REDACTED]`.
    pub(crate) fn redacted_url(&self) -> Cow<'_, str> {
        redact_url_credentials(&self.url)
    }

    /// Builds the complete proxy URL with authentication if configured.
    ///
    /// Replaces any existing `userinfo@` prefix in the URL authority when explicit
    /// credentials have been configured via [`ProxyConfig::with_auth`].
    ///
    /// # Returns
    ///
    /// The proxy URL with embedded RFC 3986 percent-encoded authentication credentials if provided.
    #[must_use]
    pub fn build_url(&self) -> String {
        tracing::debug!(has_auth = self.auth.is_some(), "🔧 Building proxy URL");

        let Some(auth) = &self.auth else {
            return self.url.clone();
        };

        let username_enc = percent_encode_userinfo(&auth.username);
        let password_enc = percent_encode_userinfo(&auth.password);

        if let Some(idx) = scheme_separator_index(&self.url) {
            let scheme = &self.url[..idx];
            let host_and_rest = strip_userinfo(&self.url[idx + SCHEME_SEPARATOR.len()..]);
            format!("{scheme}{SCHEME_SEPARATOR}{username_enc}:{password_enc}@{host_and_rest}")
        } else {
            let host_and_rest = strip_userinfo(&self.url);
            format!("{username_enc}:{password_enc}@{host_and_rest}")
        }
    }

    /// Converts this configuration into a [`reqwest::Proxy`].
    ///
    /// Dispatches on [`ProxyConfig::scope`] (`All`, `HttpOnly`, or `HttpsOnly`), applies
    /// HTTP basic authentication when configured, and attaches the no-proxy bypass list
    /// when non-empty.
    ///
    /// # Returns
    ///
    /// A configured [`reqwest::Proxy`] instance.
    ///
    /// # Errors
    ///
    /// Returns a [`reqwest::Error`] if the proxy URL is invalid.
    pub fn to_reqwest_proxy(&self) -> reqwest::Result<Proxy> {
        tracing::debug!(
            proxy_type = ?self.proxy_type,
            scope = ?self.scope,
            has_auth = self.auth.is_some(),
            no_proxy_count = self.no_proxy.len(),
            "🔧 Converting to reqwest proxy"
        );

        let mut proxy = match self.scope {
            ProxyScope::All => Proxy::all(&self.url)?,
            ProxyScope::HttpOnly => Proxy::http(&self.url)?,
            ProxyScope::HttpsOnly => Proxy::https(&self.url)?,
        };

        if let Some(auth) = &self.auth {
            proxy = proxy.basic_auth(&auth.username, &auth.password);
        }

        if !self.no_proxy.is_empty() {
            proxy = proxy.no_proxy(NoProxy::from_string(&self.no_proxy.join(",")));
        }

        Ok(proxy)
    }

    /// Converts this configuration into the argument value expected by `yt-dlp --proxy`.
    ///
    /// Note that `yt-dlp --proxy` always routes all HTTP and HTTPS traffic through the
    /// returned proxy URL regardless of [`ProxyConfig::scope`].
    ///
    /// # Returns
    ///
    /// The proxy URL with embedded authentication credentials if configured.
    #[must_use]
    pub fn to_ytdlp_arg(&self) -> String {
        self.build_url()
    }
}

impl fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("proxy_type", &self.proxy_type)
            .field("scope", &self.scope)
            .field("url", &self.redacted_url())
            .field("auth", &self.auth)
            .field("no_proxy", &self.no_proxy)
            .finish()
    }
}

impl fmt::Display for ProxyScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::All => f.write_str("All"),
            Self::HttpOnly => f.write_str("HttpOnly"),
            Self::HttpsOnly => f.write_str("HttpsOnly"),
        }
    }
}

impl fmt::Display for ProxyType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http => f.write_str("Http"),
            Self::Https => f.write_str("Https"),
            Self::Socks5 => f.write_str("Socks5"),
        }
    }
}

impl fmt::Display for ProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ProxyConfig(type={}, scope={}, url={}, auth={})",
            self.proxy_type,
            self.scope,
            self.redacted_url(),
            self.auth.is_some()
        )
    }
}
