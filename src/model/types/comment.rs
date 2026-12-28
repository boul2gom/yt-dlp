//! Comment-related models.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::utils::serde::json_lenient;

/// Represents a comment on a video.
#[serde_with::apply(Option => #[serde(default, deserialize_with = "json_lenient")])]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    /// The ID of the comment.
    pub id: Option<String>,
    /// The ID of the comment this one replies to, or 'root' for a comment on the video itself.
    pub parent: Option<String>,
    /// The plain text of the comment.
    pub text: Option<String>,
    /// The comment as HTML.
    pub html: Option<String>,
    /// The Unix timestamp of the comment.
    pub timestamp: Option<i64>,
    /// The number of positive ratings.
    pub like_count: Option<i64>,
    /// The number of negative ratings.
    pub dislike_count: Option<i64>,
    /// Whether the uploader of the video marked the comment as a favorite.
    pub is_favorited: Option<bool>,
    /// Whether the comment is pinned to the top of the comments.
    pub is_pinned: Option<bool>,

    /// The name of the author.
    pub author: Option<String>,
    /// The user ID of the author.
    pub author_id: Option<String>,
    /// The URL of the thumbnail of the author.
    pub author_thumbnail: Option<String>,
    /// The URL of the page of the author.
    pub author_url: Option<String>,
    /// Whether the author is verified on the platform.
    pub author_is_verified: Option<bool>,
    /// Whether the author is the uploader of the video.
    pub author_is_uploader: Option<bool>,

    /// When to start displaying the comment, in seconds.
    pub start_time: Option<f64>,
    /// When to stop displaying the comment, in seconds.
    pub end_time: Option<f64>,
}

impl fmt::Display for Comment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Comment(id={}, author={})",
            self.id.as_deref().unwrap_or("unknown"),
            self.author.as_deref().unwrap_or("unknown")
        )
    }
}
