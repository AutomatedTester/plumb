//! The names this crate used while it drove only Chrome. Use
//! [`crate::browser`] instead, which drives Chrome and Firefox.

pub use crate::browser::{remote_value_to_json, Browser as Chromium, LaunchOptions, PROBE_CHANNEL};
