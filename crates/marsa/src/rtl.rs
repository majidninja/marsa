//! Right-to-left text in a row of terminal cells: Arabic letters take the
//! shape their neighbours call for (initial, medial, final, isolated, from
//! the Unicode presentation forms), and each stretch of Arabic or Hebrew is
//! shown right to left. A letter keeps one cell, so the grid, the cursor
//! and what the program wrote stay as they are: only the drawing changes.
//!
//! This is a small part of the Unicode bidirectional algorithm (UAX #9):
//! each row is a left-to-right paragraph without explicit embeddings, the
//! weak and neutral rules (W1-W7, N1-N2) place numbers and punctuation, so
//! numbers inside right-to-left text still read left to right. Lam
//! followed by an alef is drawn as the lam-alef ligature in the lam's
//! cell, the alef's cell left blank.

/// How a letter joins: `Dual` to both sides, `Right` only to the letter
/// before it (in reading order), `Causing` joins without changing shape
/// (tatweel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Join {
    Dual,
    Right,
    Causing,
}

/// The letter's joining and its isolated form; the final, initial and
/// medial forms follow it (only final for `Right` letters).
fn forms(c: char) -> Option<(Join, u32)> {
    use Join::{Dual, Right};
    let (join, isolated) = match c {
        '\u{0622}' => (Right, 0xFE81),
        '\u{0623}' => (Right, 0xFE83),
        '\u{0624}' => (Right, 0xFE85),
        '\u{0625}' => (Right, 0xFE87),
        '\u{0626}' => (Dual, 0xFE89),
        '\u{0627}' => (Right, 0xFE8D),
        '\u{0628}' => (Dual, 0xFE8F),
        '\u{0629}' => (Right, 0xFE93),
        '\u{062A}' => (Dual, 0xFE95),
        '\u{062B}' => (Dual, 0xFE99),
        '\u{062C}' => (Dual, 0xFE9D),
        '\u{062D}' => (Dual, 0xFEA1),
        '\u{062E}' => (Dual, 0xFEA5),
        '\u{062F}' => (Right, 0xFEA9),
        '\u{0630}' => (Right, 0xFEAB),
        '\u{0631}' => (Right, 0xFEAD),
        '\u{0632}' => (Right, 0xFEAF),
        '\u{0633}' => (Dual, 0xFEB1),
        '\u{0634}' => (Dual, 0xFEB5),
        '\u{0635}' => (Dual, 0xFEB9),
        '\u{0636}' => (Dual, 0xFEBD),
        '\u{0637}' => (Dual, 0xFEC1),
        '\u{0638}' => (Dual, 0xFEC5),
        '\u{0639}' => (Dual, 0xFEC9),
        '\u{063A}' => (Dual, 0xFECD),
        '\u{0640}' => return Some((Join::Causing, 0x0640)),
        '\u{0641}' => (Dual, 0xFED1),
        '\u{0642}' => (Dual, 0xFED5),
        '\u{0643}' => (Dual, 0xFED9),
        '\u{0644}' => (Dual, 0xFEDD),
        '\u{0645}' => (Dual, 0xFEE1),
        '\u{0646}' => (Dual, 0xFEE5),
        '\u{0647}' => (Dual, 0xFEE9),
        '\u{0648}' => (Right, 0xFEED),
        '\u{0649}' => (Right, 0xFEEF),
        '\u{064A}' => (Dual, 0xFEF1),
        // Persian and Urdu letters.
        '\u{067E}' => (Dual, 0xFB56),
        '\u{0686}' => (Dual, 0xFB7A),
        '\u{0698}' => (Right, 0xFB8A),
        '\u{06A9}' => (Dual, 0xFB8E),
        '\u{06AF}' => (Dual, 0xFB92),
        '\u{06CC}' => (Dual, 0xFBFC),
        _ => return None,
    };
    Some((join, isolated))
}

/// Whether `c` is written right to left (Hebrew, Arabic and their
/// presentation forms).
pub fn is_rtl(c: char) -> bool {
    matches!(c,
        '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
        && !c.is_ascii_digit()
        && !matches!(c, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}')
}

/// Bidirectional character types (Unicode UAX #9), the ones this file
/// tells apart. Everything that is not a letter, digit or one of the
/// listed separators is a neutral (`On`, spaces included).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Left to right.
    L,
    /// Right to left (Hebrew).
    R,
    /// Arabic letter: right to left, and turns European digits after it
    /// into Arabic numbers (rule W2).
    Al,
    /// European number (ASCII and Persian digits).
    En,
    /// Arabic number (Arabic-Indic digits and their separators).
    An,
    /// Number separator inside European numbers (`+`, `-`).
    Es,
    /// Number terminator (`#`, `$`, `%`).
    Et,
    /// Common number separator (`,`, `.`, `:`, `/`).
    Cs,
    /// Neutral.
    On,
}

fn class(c: char) -> Class {
    match c {
        '0'..='9' | '\u{06F0}'..='\u{06F9}' => Class::En,
        '\u{0660}'..='\u{0669}' | '\u{066B}' | '\u{066C}' => Class::An,
        '+' | '-' => Class::Es,
        '#' | '$' | '%' | '\u{066A}' => Class::Et,
        ',' | '.' | ':' | '/' | '\u{060C}' | '\u{00A0}' => Class::Cs,
        '\u{0590}'..='\u{05FF}' | '\u{FB1D}'..='\u{FB4F}' => Class::R,
        c if is_rtl(c) => Class::Al,
        c if c.is_alphanumeric() => Class::L,
        _ => Class::On,
    }
}

/// The embedding level of each character of a left-to-right row: 0 left
/// to right, 1 right to left, 2 a number inside right-to-left text. Rules
/// W1-W7, N1-N2 and I1 of UAX #9 for a paragraph of level 0 without
/// explicit embeddings.
fn levels(chars: &[char]) -> Vec<u8> {
    use Class::*;
    let n = chars.len();
    let mut t: Vec<Class> = chars.iter().map(|&c| class(c)).collect();
    // W2: a European number after an Arabic letter is an Arabic number;
    // W3: Arabic letters are then plain right to left.
    let mut strong = L;
    for x in t.iter_mut() {
        match *x {
            L | R | Al => strong = *x,
            En if strong == Al => *x = An,
            _ => {}
        }
        if *x == Al {
            *x = R;
        }
    }
    // W4: one separator between two numbers of the same kind joins them.
    for i in 1..n.saturating_sub(1) {
        let (before, after) = (t[i - 1], t[i + 1]);
        t[i] = match t[i] {
            Es if before == En && after == En => En,
            Cs if before == after && matches!(before, En | An) => before,
            x => x,
        };
    }
    // W5: terminators next to a European number belong to it.
    let mut i = 0;
    while i < n {
        if t[i] != Et {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && t[i] == Et {
            i += 1;
        }
        if (start > 0 && t[start - 1] == En) || (i < n && t[i] == En) {
            t[start..i].fill(En);
        }
    }
    // W6: separators and terminators left over are neutrals; W7: a European
    // number in left-to-right text is left to right.
    let mut strong = L;
    for x in t.iter_mut() {
        match *x {
            Es | Et | Cs => *x = On,
            L | R => strong = *x,
            En if strong == L => *x = L,
            _ => {}
        }
    }
    // N1/N2: neutrals between two of the same direction (numbers count as
    // right to left) take it, otherwise the row's (left to right).
    let direction = |x: Class| if x == L { L } else { R };
    let mut i = 0;
    while i < n {
        if t[i] != On {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && t[i] == On {
            i += 1;
        }
        let before = if start == 0 { L } else { direction(t[start - 1]) };
        let after = if i == n { L } else { direction(t[i]) };
        t[start..i].fill(if before == after { before } else { L });
    }
    // I1.
    t.into_iter()
        .map(|x| match x {
            L => 0,
            R => 1,
            _ => 2,
        })
        .collect()
}

/// The shape of letter `i` of `chars` (logical order) given its neighbours.
fn shaped(chars: &[char], i: usize) -> char {
    let Some((join, isolated)) = forms(chars[i]) else { return chars[i] };
    if join == Join::Causing {
        return chars[i];
    }
    // The letter before joins forward if it is dual-joining (or tatweel);
    // the one after joins back if it is any joining letter.
    let before = i.checked_sub(1).and_then(|b| forms(chars[b]));
    let joins_before = before.is_some_and(|(j, _)| j != Join::Right);
    let after = chars.get(i + 1).and_then(|&c| forms(c));
    let joins_after = join == Join::Dual && after.is_some();
    let offset = match (joins_before, joins_after) {
        (false, false) => 0,
        (true, false) => 1,
        (false, true) => 2,
        (true, true) => 3,
    };
    char::from_u32(isolated + offset).unwrap_or(chars[i])
}

/// The order to draw a row's cells in: `order[k]` is the logical index
/// shown at position `k`. Each right-to-left stretch (right-to-left
/// characters, with the spaces, punctuation and numbers between them) is
/// reversed, and numbers inside it are turned back to read left to right
/// (rule L2).
fn visual_order(chars: &[char]) -> Vec<usize> {
    let levels = levels(chars);
    let n = chars.len();
    let mut order: Vec<usize> = (0..n).collect();
    for level in [2, 1] {
        let mut k = 0;
        while k < n {
            if levels[order[k]] < level {
                k += 1;
                continue;
            }
            let start = k;
            while k < n && levels[order[k]] >= level {
                k += 1;
            }
            order[start..k].reverse();
        }
    }
    order
}

/// A row of characters (logical order, one per cell) as it is to be drawn:
/// for each cell position, the logical index of the character shown there
/// and the character itself (in its joined shape). `None` when the row has
/// no right-to-left text, the common case, so nothing changes.
pub fn display(chars: &[char]) -> Option<Vec<(usize, char)>> {
    if !chars.iter().any(|&c| is_rtl(c)) {
        return None;
    }
    let order = visual_order(chars);
    Some(
        order
            .into_iter()
            .map(|i| (i, ligated(chars, i).unwrap_or_else(|| shaped(chars, i))))
            .collect(),
    )
}

/// The isolated lam-alef ligature for an alef (with madda, hamza above,
/// hamza below, plain); the final form is the next code point.
fn lam_alef(alef: char) -> Option<u32> {
    match alef {
        '\u{0622}' => Some(0xFEF5),
        '\u{0623}' => Some(0xFEF7),
        '\u{0625}' => Some(0xFEF9),
        '\u{0627}' => Some(0xFEFB),
        _ => None,
    }
}

/// Lam followed by an alef is one glyph, the lam-alef ligature, drawn in
/// the lam's cell (on the right, next to the letter it may join); the
/// alef's cell is left blank. `None` for every other letter.
fn ligated(chars: &[char], i: usize) -> Option<char> {
    const LAM: char = '\u{0644}';
    let next = chars.get(i + 1).copied();
    if chars[i] == LAM
        && let Some(isolated) = next.and_then(lam_alef)
    {
        let before = i.checked_sub(1).and_then(|b| forms(chars[b]));
        let joins_before = before.is_some_and(|(j, _)| j != Join::Right);
        return char::from_u32(isolated + u32::from(joins_before));
    }
    let after_lam = i.checked_sub(1).is_some_and(|b| chars[b] == LAM);
    (after_lam && lam_alef(chars[i]).is_some()).then_some(' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        match display(&chars) {
            Some(cells) => cells.into_iter().map(|(_, c)| c).collect(),
            None => text.to_owned(),
        }
    }

    #[test]
    fn latin_rows_are_left_alone() {
        let chars: Vec<char> = "ls -la /tmp".chars().collect();
        assert_eq!(display(&chars), None);
    }

    #[test]
    fn arabic_letters_join_and_read_right_to_left() {
        // سلم: seen initial, lam medial, meem final; then reversed.
        let expected: String = ['\u{FEE2}', '\u{FEE0}', '\u{FEB3}'].iter().collect();
        assert_eq!(shown("سلم"), expected);
    }

    #[test]
    fn lam_alef_is_one_glyph_in_the_lam_cell() {
        // سلام: seen initial, lam-alef final (joined to the seen) in the
        // lam's cell, the alef's cell blank, meem isolated; then reversed.
        let expected: String = ['\u{FEE1}', ' ', '\u{FEFC}', '\u{FEB3}'].iter().collect();
        assert_eq!(shown("سلام"), expected);
        // Alone, isolated; each alef has its own ligature.
        assert_eq!(shown("لا"), " \u{FEFB}");
        assert_eq!(shown("لأ"), " \u{FEF7}");
        assert_eq!(shown("لإ"), " \u{FEF9}");
        assert_eq!(shown("لآ"), " \u{FEF5}");
        // The alef's cell still maps to the alef (selection, cursor).
        assert_eq!(order("لا"), [1, 0]);
        // After a letter that does not join forward (dal), isolated.
        assert_eq!(shown("دلا"), [' ', '\u{FEFB}', '\u{FEA9}'].iter().collect::<String>());
    }

    #[test]
    fn stretches_take_inner_spaces_but_not_latin_text() {
        // "echo " stays, the two Arabic words swap places, the space
        // between them is kept between them, the trailing space stays.
        let chars: Vec<char> = "echo با به ".chars().collect();
        let cells = display(&chars).unwrap();
        let logical: Vec<usize> = cells.iter().map(|&(i, _)| i).collect();
        assert_eq!(logical, [0, 1, 2, 3, 4, 9, 8, 7, 6, 5, 10]);
    }

    #[test]
    fn hebrew_is_reversed_without_shaping() {
        assert_eq!(shown("שלום"), "םולש");
    }

    fn order(text: &str) -> Vec<usize> {
        let chars: Vec<char> = text.chars().collect();
        display(&chars).unwrap().iter().map(|&(i, _)| i).collect()
    }

    #[test]
    fn numbers_inside_a_stretch_read_left_to_right() {
        // The stretch is reversed as a whole, "12" stays "12".
        assert_eq!(order("ب12ب"), [3, 1, 2, 0]);
        // Hebrew with spaces: the words swap, the number keeps its order.
        assert_eq!(order("שם 123 זה"), [8, 7, 6, 3, 4, 5, 2, 1, 0]);
        // Arabic-Indic digits too.
        assert_eq!(order("ب ١٢"), [2, 3, 1, 0]);
    }

    #[test]
    fn separators_join_numbers_and_terminators_follow_them() {
        // "1,5" is one number after an Arabic letter (W2, W4).
        assert_eq!(order("ب 1,5"), [2, 3, 4, 1, 0]);
        // In Hebrew "50%" stays together (W5); "1-2" too (W4).
        assert_eq!(order("ש 50%"), [2, 3, 4, 1, 0]);
        assert_eq!(order("ש 1-2"), [2, 3, 4, 1, 0]);
    }

    #[test]
    fn numbers_between_rtl_and_latin_text() {
        // A number after Arabic belongs to the Arabic side; the Latin word
        // after it stays where it is.
        assert_eq!(order("ب 5 abc"), [2, 1, 0, 3, 4, 5, 6]);
        // A number in Latin text before Arabic stays left to right.
        assert_eq!(order("x 5 ب"), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn persian_letters_join() {
        // پ alone is isolated; پر: peh initial, reh final.
        assert_eq!(shown("پ"), "\u{FB56}");
        assert_eq!(shown("پر"), ['\u{FEAE}', '\u{FB58}'].iter().collect::<String>());
    }
}
