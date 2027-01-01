pub mod error;
pub mod events;
pub mod executor;
pub mod lifecycle;
pub mod overview;
pub mod queries;

#[cfg(test)]
mod tests;

use chrono::{SecondsFormat, Utc};

pub fn now_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
