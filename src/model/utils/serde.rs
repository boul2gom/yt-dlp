//! Serde utilities for serializing and deserializing data.

use serde::{Deserialize, Deserializer, Serialize};

/// Fix issue with 'none' string in JSON.
pub fn json_none<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let string: Option<String> = Option::deserialize(deserializer)?;

    match string.as_deref() {
        Some("none") => Ok(None),
        _ => Ok(string),
    }
}

/// Reads an integer that some extractors send as a float, e.g. `1700000000.0`.
pub fn json_integer<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let number: Option<f64> = Option::deserialize(deserializer)?;
    Ok(number.map(|n| n as i64))
}

/// Logs the list items skipped because they do not have the expected shape.
///
/// One malformed format or thumbnail must not make the whole video unusable.
pub(crate) struct LogSkipped;

impl serde_with::InspectError for LogSkipped {
    fn inspect_error(error: impl serde::de::Error) {
        tracing::warn!(error = %error, "Skipping malformed item in yt-dlp output");
    }
}

/// Serializes a value to a JSON string, returning an empty string on failure.
///
/// # Arguments
///
/// * `value` - The value to serialize
///
/// # Returns
///
/// The JSON string representation, or an empty string if serialization fails.
pub fn serialize_json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// Serializes an optional value to an optional JSON string, returning `None` if the input is `None`.
///
/// # Arguments
///
/// * `value` - The optional value to serialize
///
/// # Returns
///
/// `Some(json_string)` if the value is `Some`, `None` otherwise.
/// On serialization failure, returns `Some("")`.
pub fn serialize_json_opt<T: Serialize>(value: Option<T>) -> Option<String> {
    value.map(|v| serde_json::to_string(&v).unwrap_or_default())
}
