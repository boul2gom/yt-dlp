//! Thumbnails-related models.

use std::fmt;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};

use crate::model::format::HttpHeaders;
use crate::model::utils::serde::json_lenient;

/// Represents a thumbnail of a YouTube video.
#[serde_with::apply(Option => #[serde(default, deserialize_with = "json_lenient")])]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thumbnail {
    /// The URL of the thumbnail.
    pub url: String,
    /// The preference index of the thumbnail, e.g. '-35' or '0'.
    #[serde(default, deserialize_with = "json_lenient")]
    pub preference: i64,

    /// The ID of the thumbnail. Empty for the entries of a playlist.
    #[serde(default)]
    pub id: String,
    /// The height of the thumbnail, can be `None`.
    pub height: Option<i64>,
    /// The width of the thumbnail, can be `None`.
    pub width: Option<i64>,
    /// The resolution of the thumbnail, can be `None`, e.g. '1920x1080'.
    pub resolution: Option<String>,
    /// The extension of the image, when the URL does not show it.
    pub ext: Option<String>,
    /// The size of the image, in bytes.
    pub filesize: Option<i64>,
    /// The HTTP headers needed to download the image.
    pub http_headers: Option<HttpHeaders>,
}

// Implementation of the Display trait for Thumbnail
impl fmt::Display for Thumbnail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Thumbnail(id={}, resolution={})",
            self.id,
            self.resolution.as_deref().unwrap_or("unknown")
        )
    }
}

// Implementation of Hash for Thumbnail
impl Hash for Thumbnail {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
        self.url.hash(state);
        self.preference.hash(state);
    }
}
