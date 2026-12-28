//! Finding web, file and mail addresses in terminal text.

/// The schemes recognised, lowercase.
const SCHEMES: &[&str] = &["https://", "http://", "ftp://", "file://", "mailto:"];

/// The addresses in `text` as `start..end` character index ranges, in
/// order. An address starts with one of the schemes (any case) at the start
/// of a word and runs to the first blank or character that cannot be part
/// of it; trailing punctuation and unmatched closing brackets are left out.
pub(crate) fn find(text: &[char]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let starts_word = i == 0 || !text[i - 1].is_alphanumeric();
        let scheme = if starts_word { scheme_at(text, i) } else { None };
        let Some(scheme) = scheme else {
            i += 1;
            continue;
        };
        let mut end = i + scheme;
        while end < text.len() && in_address(text[end]) {
            end += 1;
        }
        end = trim(text, i, end);
        if end > i + scheme {
            found.push((i, end));
            i = end;
        } else {
            i += scheme;
        }
    }
    found
}

/// The length of the scheme starting at `at`, if one does.
fn scheme_at(text: &[char], at: usize) -> Option<usize> {
    SCHEMES.iter().find_map(|scheme| {
        let len = scheme.len();
        let rest = text.get(at..at + len)?;
        let same = scheme.chars().zip(rest).all(|(a, b)| a == b.to_ascii_lowercase());
        same.then_some(len)
    })
}

fn in_address(c: char) -> bool {
    !c.is_whitespace() && !c.is_control() && !"<>\"'`{}|\\^".contains(c)
}

/// `end` moved back over trailing punctuation and closing brackets that
/// have no opening one inside the address.
fn trim(text: &[char], start: usize, mut end: usize) -> usize {
    // Counted once and kept up to date: a line of nothing but brackets is
    // otherwise counted again for each of them.
    let count = |wanted: char| text[start..end].iter().filter(|&&c| c == wanted).count();
    let mut round = (count('('), count(')'));
    let mut square = (count('['), count(']'));
    while end > start {
        let last = text[end - 1];
        let drop = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => round.1 > round.0,
            ']' => square.1 > square.0,
            _ => false,
        };
        if !drop {
            break;
        }
        match last {
            ')' => round.1 -= 1,
            ']' => square.1 -= 1,
            _ => {}
        }
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(text: &str) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        find(&chars).into_iter().map(|(start, end)| chars[start..end].iter().collect()).collect()
    }

    #[test]
    fn finds_each_scheme() {
        let text = "see https://a.example/x?q=1 and http://b ftp://c/d file:///etc/hosts \
                    mailto:me@example.org";
        let found = links(text);
        assert_eq!(
            found,
            [
                "https://a.example/x?q=1",
                "http://b",
                "ftp://c/d",
                "file:///etc/hosts",
                "mailto:me@example.org"
            ]
        );
    }

    #[test]
    fn trailing_punctuation_and_brackets_are_left_out() {
        assert_eq!(links("(see http://a.example/b)."), ["http://a.example/b"]);
        assert_eq!(
            links("http://en.wikipedia.org/wiki/Rust_(language), ok"),
            ["http://en.wikipedia.org/wiki/Rust_(language)"]
        );
        assert_eq!(links("<https://a.example>"), ["https://a.example"]);
        assert_eq!(links("\"http://a.example/q\""), ["http://a.example/q"]);
    }

    #[test]
    fn schemes_alone_or_inside_words_are_not_links() {
        assert!(links("http:// mailto: xhttp://a").is_empty());
        assert_eq!(links("HTTPS://A.EXAMPLE"), ["HTTPS://A.EXAMPLE"]);
    }

    #[test]
    fn wide_text_around_a_link() {
        assert_eq!(links("日本 https://例え.jp/パス 終わり"), ["https://例え.jp/パス"]);
    }
}
