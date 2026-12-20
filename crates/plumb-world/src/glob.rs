//! The glob `[world]` uses for URLs and test names: `*` matches any run of
//! characters, `/` and `?` included, and every other character only
//! itself.

/// Whether `glob` matches the whole of `text`.
pub fn matches(glob: &str, text: &str) -> bool {
    let _ = (glob, text);
    false
}

/// How specific a glob is: its characters that are not `*`. When several
/// fixtures fit a request, the most specific wins.
pub fn specificity(glob: &str) -> usize {
    let _ = glob;
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glob_without_stars_matches_only_itself() {
        assert!(matches("https://a.test/x", "https://a.test/x"));
        assert!(!matches("https://a.test/x", "https://a.test/xy"));
        assert!(!matches("https://a.test/x", "https://a.test/"));
    }

    #[test]
    fn a_star_matches_any_run_including_slashes_and_queries() {
        let glob = "http://127.0.0.1:*/timelines/*/events.json?from=*";
        assert!(matches(
            glob,
            "http://127.0.0.1:7778/timelines/run-1/events.json?from=0"
        ));
        assert!(matches(
            glob,
            "http://127.0.0.1:1/timelines/a/b/events.json?from="
        ));
        assert!(!matches(glob, "http://127.0.0.1:1/timelines/a/events.json"));
        assert!(matches("*", ""));
        assert!(matches("a*b*c", "abc"));
        assert!(matches("a*b*c", "a-b-b-c"));
        assert!(!matches("a*b*c", "a-c-b"));
    }

    #[test]
    fn nothing_but_the_star_is_special() {
        assert!(matches("https://a.test/?q=[1]", "https://a.test/?q=[1]"));
        assert!(!matches("https://a.test/?", "https://a.test/x"));
        assert!(!matches("https://a.test/.", "https://a.test/x"));
    }

    #[test]
    fn specificity_counts_what_is_not_a_star() {
        assert_eq!(specificity("*"), 0);
        assert_eq!(specificity("http://*/x"), 9);
        assert_eq!(specificity("abc"), 3);
    }

    #[test]
    fn many_stars_do_not_blow_up() {
        let glob = "*a*a*a*a*a*a*a*a*a*a*a*a*b";
        let text = "a".repeat(200);
        assert!(!matches(glob, &text));
    }
}
