//! Host name patterns as OpenSSH writes them in `known_hosts` and
//! `ssh_config`: `*` and `?` wildcards, and `!` to exclude.

/// Does a list of patterns cover `name`? At least one pattern must match and
/// no `!negated` one may. Case is ignored, as host names have none.
pub(crate) fn matches_any<'a>(patterns: impl Iterator<Item = &'a str>, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let patterns: Vec<String> = patterns.map(str::to_ascii_lowercase).collect();
    matches_any_exact(patterns.iter().map(String::as_str), &name)
}

/// Like [`matches_any`], but case matters (user names, file names).
pub(crate) fn matches_any_exact<'a>(patterns: impl Iterator<Item = &'a str>, name: &str) -> bool {
    let mut matched = false;
    for pattern in patterns {
        match pattern.strip_prefix('!') {
            Some(negated) if wildcard_match(negated.as_bytes(), name.as_bytes()) => return false,
            Some(_) => {}
            None => matched |= wildcard_match(pattern.as_bytes(), name.as_bytes()),
        }
    }
    matched
}

/// `*` matches any run of characters, `?` exactly one.
pub(crate) fn wildcard_match(pattern: &[u8], text: &[u8]) -> bool {
    match (pattern.split_first(), text.split_first()) {
        (None, _) => text.is_empty(),
        (Some((b'*', rest)), _) => (0..=text.len()).any(|at| wildcard_match(rest, &text[at..])),
        (Some((p, rest)), Some((t, tail))) => (*p == b'?' || p == t) && wildcard_match(rest, tail),
        (Some(_), None) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_negation_and_case() {
        let covers = |patterns: &str, name| matches_any(patterns.split(' '), name);
        assert!(covers("alpha", "alpha") && covers("Alpha", "aLPHA"));
        assert!(!covers("alpha", "alphabet") && !covers("alphabet", "alpha"));
        assert!(covers("*", "anything") && covers("*", ""));
        assert!(covers("a*c*e", "abcde") && !covers("a*c*e", "abcd"));
        assert!(covers("node?", "node1") && !covers("node?", "node") && !covers("node?", "node12"));
        assert!(covers("*.test !gw.test", "db.test") && !covers("*.test !gw.test", "gw.test"));
        assert!(!covers("!gw.test", "db.test"), "a negation alone matches nothing");
        assert!(matches_any_exact(["Root", "!adm*"].into_iter(), "Root"));
        assert!(!matches_any_exact(["Root"].into_iter(), "root"));
    }
}
