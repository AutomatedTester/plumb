//! How long each tool command takes. With `PLUMB_TIMINGS` set (CI sets
//! it), every cargo and npm command Plumb runs is logged to stderr with
//! its time, so a slow run says where the time went.

use std::ffi::OsStr;
use std::time::Duration;

/// The log line for one command: `plumb: <secs>s <tool> <args>`.
pub(crate) fn line<'a>(
    tool: &str,
    args: impl IntoIterator<Item = &'a OsStr>,
    took: Duration,
) -> String {
    let _ = (tool, args, took);
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_names_the_command_and_its_time_in_seconds() {
        let args = ["nextest", "run", "-p", "plumb-build"].map(OsStr::new);
        assert_eq!(
            line("cargo", args, Duration::from_millis(12_345)),
            "plumb:   12.3s cargo nextest run -p plumb-build"
        );
        assert_eq!(
            line("npm", [OsStr::new("test")], Duration::from_millis(400)),
            "plumb:    0.4s npm test"
        );
    }
}
