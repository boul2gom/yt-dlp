//! HTTP [`media_seek::RangeFetcher`] implementation.
//!
//! [`HttpRangeFetcher`] wraps a shared `reqwest::Client` and a target URL, providing
//! byte-range fetches needed by `media_seek::parse()` to resolve container seek indices
//! that lie beyond the initial probe window.

use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, HeaderMap, RANGE};

use crate::error::{Error, Result};

/// Maximum number of bytes accepted for a single range response (16 MB).
const MAX_RANGE_RESPONSE: u64 = 16 * 1024 * 1024;

/// Timeout for individual range requests.
const RANGE_FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Fetches byte ranges over HTTP for `media_seek`.
#[derive(Debug, Clone)]
pub struct HttpRangeFetcher {
    client: Arc<reqwest::Client>,
    url: String,
    headers: HeaderMap,
}

impl HttpRangeFetcher {
    /// Creates a new range fetcher.
    ///
    /// # Arguments
    ///
    /// * `client` - Shared HTTP client.
    /// * `url` - Target URL.
    /// * `headers` - Headers sent with each request.
    pub fn new(client: Arc<reqwest::Client>, url: impl Into<String>, headers: HeaderMap) -> Self {
        Self {
            client,
            url: url.into(),
            headers,
        }
    }

    /// Fetches the inclusive range `[start, end]`, which the end of the file may shorten.
    ///
    /// # Returns
    ///
    /// The bytes and the total size of the file, when the server tells it.
    ///
    /// # Errors
    ///
    /// Returns an error if the request fails, or if the server ignores the range or sends more
    /// than asked.
    pub async fn fetch_with_total(&self, start: u64, end: u64) -> Result<(Vec<u8>, Option<u64>)> {
        let expected = end.saturating_sub(start).saturating_add(1);
        if expected > MAX_RANGE_RESPONSE {
            return Err(Error::invalid_partial_range(format!(
                "{expected} bytes in a single request"
            )));
        }

        let mut response = self
            .client
            .get(&self.url)
            .headers(self.headers.clone())
            .header(RANGE, format!("bytes={start}-{end}"))
            .timeout(RANGE_FETCH_TIMEOUT)
            .send()
            .await?
            .error_for_status()?;
        if response.status() != StatusCode::PARTIAL_CONTENT {
            return Err(Error::UnexpectedStatus {
                status: response.status().as_u16(),
                url: self.url.clone(),
            });
        }

        let total = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|value| value.to_str().ok()?.rsplit('/').next()?.parse().ok());

        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if (bytes.len() + chunk.len()) as u64 > expected {
                return Err(Error::invalid_partial_range(format!(
                    "more than {expected} bytes received"
                )));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((bytes, total))
    }
}

impl media_seek::RangeFetcher for HttpRangeFetcher {
    type Error = Error;

    async fn fetch(&self, start: u64, end: u64) -> Result<Vec<u8>> {
        self.fetch_with_total(start, end).await.map(|(bytes, _)| bytes)
    }
}
