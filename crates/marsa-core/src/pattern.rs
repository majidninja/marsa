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
///
/// One pass with a single place to go back to (the last `*`): a pattern of
/// many stars, as a file from someone else may hold, costs no more than
/// pattern times text.
pub(crate) fn wildcard_match(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    // The last `*` seen, and the text position tried for what follows it.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(&c) if c == b'?' || c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((at, tried)) => {
                    star = Some((at, tried + 1));
                    p = at + 1;
                    t = tried + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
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
