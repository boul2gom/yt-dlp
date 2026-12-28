//! HTTP utilities and connection pooling.
//!
//! This module provides HTTP client utilities with connection pooling
//! and optimal configuration for the library.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use reqwest::header::HeaderMap;

use crate::client::proxy::ProxyConfig;
use crate::error::{Error, Result};

// HTTP connection pool configuration
const HTTP_POOL_IDLE_TIMEOUT_SECS: u64 = 90;
const HTTP_POOL_MAX_IDLE_PER_HOST: usize = 32;
const HTTP_TCP_KEEPALIVE_SECS: u64 = 60;
const READ_TIMEOUT_SECS: u64 = 60;
const CONNECT_TIMEOUT_SECS: u64 = 10;

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36";

/// Configuration for building an HTTP client.
#[derive(Debug, Clone, Default)]
pub struct HttpClientConfig<'a> {
    pub proxy: Option<&'a ProxyConfig>,
    /// Limit for a whole request, body included. By default only a silent server is given up on,
    /// so that large files can take as long as they need.
    pub timeout: Option<Duration>,
    pub user_agent: Option<String>,
    pub default_headers: Option<HeaderMap>,
    /// Cookies, only sent to the servers they are meant for.
    pub cookies: Option<Arc<reqwest::cookie::Jar>>,
    pub http2_adaptive_window: bool,
}

impl fmt::Display for HttpClientConfig<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "HttpClientConfig(proxy={}, timeout={}, http2={})",
            self.proxy.is_some(),
            self.timeout
                .map_or("default".to_string(), |d| format!("{}s", d.as_secs())),
            self.http2_adaptive_window
        )
    }
}

/// Creates a new HTTP client with optimal pooling configuration.
///
/// # Arguments
///
/// * `config` - Client configuration (proxy, timeout, headers, etc.)
///
/// # Returns
///
/// An Arc-wrapped HTTP client configured with connection pooling
///
/// # Errors
///
/// Returns an error if the proxy configuration is invalid or the HTTP client cannot be built.
pub fn build_http_client(config: HttpClientConfig) -> Result<Arc<Client>> {
    tracing::debug!(
        has_proxy = config.proxy.is_some(),
        timeout_secs = ?config.timeout.map(|t| t.as_secs()),
        pool_idle_timeout_secs = HTTP_POOL_IDLE_TIMEOUT_SECS,
        max_idle_per_host = HTTP_POOL_MAX_IDLE_PER_HOST,
        http2 = config.http2_adaptive_window,
        "⚙️ Creating HTTP client with connection pooling"
    );

    let mut builder = Client::builder()
        .read_timeout(Duration::from_secs(READ_TIMEOUT_SECS))
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .pool_idle_timeout(Duration::from_secs(HTTP_POOL_IDLE_TIMEOUT_SECS))
        .pool_max_idle_per_host(HTTP_POOL_MAX_IDLE_PER_HOST)
        .tcp_keepalive(Duration::from_secs(HTTP_TCP_KEEPALIVE_SECS))
        .tcp_nodelay(true)
        .user_agent(
            config
                .user_agent
                .as_deref()
                .filter(|ua| !ua.is_empty())
                .unwrap_or(DEFAULT_USER_AGENT),
        );

    if let Some(timeout) = config.timeout {
        builder = builder.timeout(timeout);
    }

    if config.http2_adaptive_window {
        builder = builder.http2_adaptive_window(true);
    }

    if let Some(headers) = config.default_headers {
        builder = builder.default_headers(headers);
    }

    if let Some(cookies) = config.cookies {
        builder = builder.cookie_provider(cookies);
    }

    if let Some(proxy_config) = config.proxy {
        let proxy = proxy_config
            .to_reqwest_proxy()
            .map_err(|e| Error::http(proxy_config.redacted_url(), "Invalid proxy configuration", e))?;
        tracing::debug!(
            proxy_type = ?proxy_config.proxy_type(),
            proxy_scope = ?proxy_config.scope(),
            "⚙️ Adding proxy configuration to HTTP client"
        );
        builder = builder.proxy(proxy);
    }

    let client = builder.build()?;

    tracing::debug!("✅ HTTP client created successfully");

    Ok(Arc::new(client))
}

/// Creates a new HTTP client with optimal pooling configuration (simple API).
///
/// # Arguments
///
/// * `proxy` - Optional proxy configuration
///
/// # Returns
///
/// An Arc-wrapped HTTP client configured with connection pooling
///
/// # Errors
///
/// Returns an error if the proxy configuration is invalid or the HTTP client cannot be built.
pub fn create_http_client(proxy: Option<&ProxyConfig>) -> Result<Arc<Client>> {
    build_http_client(HttpClientConfig {
        proxy,
        ..Default::default()
    })
}
