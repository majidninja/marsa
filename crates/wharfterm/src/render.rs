//! What to draw for a terminal screen, independent of the GUI toolkit: runs
//! of cells that share a style, with colors resolved to RGB, and the cursor.

use wharfterm_core::appearance::{Appearance, Colors};
use wharfterm_core::colorize::{self, Kind, Scheme};
use wharfterm_core::highlight::{self, Highlight};
use wharfterm_core::scheme::UserScheme;
use wharfterm_term::{Color, Terminal};

use crate::marking;

pub type Rgb = [u8; 3];

// The 16 ANSI colours of the built-in schemes, as their authors publish
// them for terminals (black, red, green, yellow, blue, magenta, cyan, white,
// then the bright ones).

/// Solarized: base02, red, green, yellow, blue, magenta, cyan, base2,
/// base03, orange, base01, base00, base0, violet, base1, base3.
const SOLARIZED: [u32; 16] = [
    0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x002b36,
    0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
];
const DRACULA: [u32; 16] = [
    0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2, 0x6272a4,
    0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
];
const GRUVBOX: [u32; 16] = [
    0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374,
    0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
];
const NORD: [u32; 16] = [
    0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0, 0x4c566a,
    0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
];
const ONE_DARK: [u32; 16] = [
    0x1e2127, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf, 0x5c6370,
    0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
];
const TANGO: [u32; 16] = [
    0x2e3436, 0xcc0000, 0x4e9a06, 0xc4a000, 0x3465a4, 0x75507b, 0x06989a, 0xd3d7cf, 0x555753,
    0xef2929, 0x8ae234, 0xfce94f, 0x729fcf, 0xad7fa8, 0x34e2e2, 0xeeeeec,
];

/// Default colors and the 16 ANSI colors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub foreground: Rgb,
    pub background: Rgb,
    pub ansi: [Rgb; 16],
}

impl Default for Theme {
    /// The xterm colors on a dark background.
    fn default() -> Self {
        Theme {
            foreground: [229, 229, 229],
            background: [0, 0, 0],
            ansi: [
                [0, 0, 0],
                [205, 0, 0],
                [0, 205, 0],
                [205, 205, 0],
                [0, 0, 238],
                [205, 0, 205],
                [0, 205, 205],
                [229, 229, 229],
                [127, 127, 127],
                [255, 0, 0],
                [0, 255, 0],
                [255, 255, 0],
                [92, 92, 255],
                [255, 0, 255],
                [0, 255, 255],
                [255, 255, 255],
            ],
        }
    }
}

impl Theme {
    /// Dark text on a white background; the ANSI colors darkened where the
    /// xterm ones (yellow, cyan, white) would be hard to read on it.
    pub fn light() -> Self {
        Theme {
            foreground: [32, 32, 32],
            background: [255, 255, 255],
            ansi: [
                [0, 0, 0],
                [194, 24, 7],
                [0, 135, 0],
                [150, 110, 0],
                [0, 60, 200],
                [160, 0, 160],
                [0, 125, 140],
                [190, 190, 190],
                [100, 100, 100],
                [225, 50, 30],
                [20, 165, 20],
                [175, 135, 0],
                [40, 100, 235],
                [190, 30, 190],
                [0, 155, 170],
                [140, 140, 140],
            ],
        }
    }

    /// Wharfterm's dark colours: a deep blue-grey background and softer,
    /// brighter ANSI colours than xterm's.
    pub fn wharfterm_dark() -> Self {
        Theme {
            foreground: [214, 218, 226],
            background: [22, 24, 30],
            ansi: [
                [44, 48, 58],
                [236, 104, 112],
                [136, 204, 120],
                [230, 194, 120],
                [100, 172, 240],
                [196, 128, 226],
                [84, 194, 196],
                [200, 205, 214],
                [96, 104, 120],
                [255, 128, 134],
                [164, 228, 140],
                [255, 216, 140],
                [134, 196, 255],
                [222, 156, 244],
                [112, 220, 222],
                [242, 244, 248],
            ],
        }
    }

    /// Wharfterm's light colours: the readable light ANSI colours on an
    /// off-white background.
    pub fn wharfterm_light() -> Self {
        Theme { foreground: [36, 40, 48], background: [250, 251, 252], ..Theme::light() }
    }

    /// The colours of a scheme on a dark or a light background (`dark`: the
    /// window's theme; schemes made for one background keep theirs).
    pub fn pick(colors: Colors, dark: bool) -> Self {
        match (colors, dark) {
            (Colors::Wharfterm, true) => Theme::wharfterm_dark(),
            (Colors::Wharfterm, false) => Theme::wharfterm_light(),
            (Colors::Xterm, true) => Theme::default(),
            (Colors::Xterm, false) => Theme::light(),
            (Colors::SolarizedDark, _) => Theme::hex(SOLARIZED[12], SOLARIZED[8], SOLARIZED),
            (Colors::SolarizedLight, _) => Theme::hex(SOLARIZED[11], SOLARIZED[15], SOLARIZED),
            (Colors::Dracula, _) => Theme::hex(0xf8f8f2, 0x282a36, DRACULA),
            (Colors::Gruvbox, _) => Theme::hex(0xebdbb2, 0x282828, GRUVBOX),
            (Colors::Nord, _) => Theme::hex(0xd8dee9, 0x2e3440, NORD),
            (Colors::OneDark, _) => Theme::hex(0xabb2bf, 0x282c34, ONE_DARK),
            (Colors::Tango, true) => Theme::hex(0xd3d7cf, 0x2e3436, TANGO),
            (Colors::Tango, false) => Theme::hex(0x2e3436, 0xeeeeec, TANGO),
        }
    }

    /// The terminal colours `appearance` asks for: the user scheme it names,
    /// else its built-in scheme.
    pub fn of(appearance: &Appearance, dark: bool) -> Self {
        match appearance.custom_scheme() {
            Some(scheme) => Theme::user(scheme),
            None => Theme::pick(appearance.colors, dark),
        }
    }

    /// The colours of one of the user's schemes.
    pub fn user(scheme: &UserScheme) -> Self {
        Theme {
            foreground: scheme.foreground.0,
            background: scheme.background.0,
            ansi: scheme.ansi.map(|color| color.0),
        }
    }

    /// A theme from `0xrrggbb` values.
    fn hex(foreground: u32, background: u32, ansi: [u32; 16]) -> Self {
        let rgb = |v: u32| [(v >> 16) as u8, (v >> 8) as u8, v as u8];
        Theme { foreground: rgb(foreground), background: rgb(background), ansi: ansi.map(rgb) }
    }

    /// RGB of a palette color: 16 theme colors, a 6x6x6 cube, 24 grays.
    pub fn indexed(&self, index: u8) -> Rgb {
        match index {
            0..=15 => self.ansi[usize::from(index)],
            16..=231 => {
                let i = index - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                [level(i / 36), level(i / 6 % 6), level(i % 6)]
            }
            _ => {
                let gray = 8 + (index - 232) * 10;
                [gray, gray, gray]
            }
        }
    }

    fn resolve(&self, color: Color, default: Rgb) -> Rgb {
        match color {
            Color::Default => default,
            Color::Indexed(index) => self.indexed(index),
            Color::Rgb(r, g, b) => [r, g, b],
        }
    }
}

/// WCAG contrast ratio of two colors.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let luminance = |c: Rgb| {
        let channel = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(c[0]) + 0.7152 * channel(c[1]) + 0.0722 * channel(c[2])
    };
    let (x, y) = (luminance(a) + 0.05, luminance(b) + 0.05);
    x.max(y) / x.min(y)
}

/// How a run of cells looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Selected: drawn on the band of [`crate::marking`].
    pub marked: bool,
}

/// Neighbouring cells of one row with the same style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// First column of the run.
    pub col: u16,
    /// How many columns it covers (a wide character counts two).
    pub width: u16,
    pub text: String,
    pub style: Style,
}

/// The runs of row `row` of the view. A wide character is a run of its own,
/// so that text after it starts at its own column whatever the font does.
#[cfg(test)]
pub fn row_runs(screen: &Terminal, row: u16, theme: &Theme) -> Vec<Run> {
    row_runs_lit(screen, row, theme, &[], None)
}

/// The colour of a kind of plain text (see [`colorize`]): the one chosen in
/// `scheme`, or one of the theme's bright colours, which suit a dark and a
/// light background alike.
pub fn kind_color(theme: &Theme, kind: Kind, scheme: &Scheme) -> Rgb {
    if let Some(color) = scheme.colors.get(&kind) {
        return color.0;
    }
    let index = match kind {
        Kind::Number => 13,
        Kind::Quoted => 11,
        Kind::Good => 10,
        Kind::Bad => 9,
        Kind::Warn => 3,
        Kind::Keyword => 12,
        Kind::Path => 14,
        Kind::Address => 6,
        Kind::Time => 4,
        Kind::Mode => 5,
        Kind::Punct => 3,
        Kind::Id => 5,
        Kind::Key => 12,
    };
    theme.ansi[index]
}

/// Like [`row_runs`], with the texts of `rules` that have a colour shown on that background
/// (found within the row; text wrapped onto the next row is not joined up).
///
/// With a `colorize` scheme, text the program left in the default colours is
/// shown in the colour of its kind ([`colorize::spans_with`]: numbers, paths,
/// errors...), also in full-screen programs (less, vi).
pub fn row_runs_lit(
    screen: &Terminal,
    row: u16,
    theme: &Theme,
    rules: &[Highlight],
    colorize: Option<&Scheme>,
) -> Vec<Run> {
    let (cols, _) = screen.size();
    let mut runs: Vec<Run> = Vec::new();
    let mut joinable = false;
    let selected = screen.selection();
    let lit = rules.iter().any(|rule| rule.color.is_some());
    let line: String = match lit || colorize.is_some() {
        true => {
            let cells = (0..cols).map_while(|col| screen.cell(col, row));
            cells.filter(|cell| !cell.spacer).map(|cell| cell.ch).collect()
        }
        false => String::new(),
    };
    let spans = match lit {
        true => highlight::spans(&line, rules),
        false => Vec::new(),
    };
    let kinds = match colorize {
        Some(scheme) => colorize::spans_with(&line, scheme),
        None => Vec::new(),
    };
    // Which character of the row (spacers left out) the next cell is.
    let mut index = 0;
    // The row's cells with their styles, in the order the program wrote them.
    let mut cells: Vec<(u16, char, bool, Style)> = Vec::with_capacity(usize::from(cols));
    for col in 0..cols {
        let Some(cell) = screen.cell(col, row) else { break };
        if cell.spacer {
            continue;
        }
        let lit = spans.iter().find(|span| (span.start..span.end).contains(&index));
        // Plain text (default colours, not bold or inverse) gets its kind's colour.
        let plain = cell.fg == Color::Default && cell.bg == Color::Default && !cell.inverse;
        let kind = kinds.iter().find(|span| plain && (span.start..span.end).contains(&index));
        index += 1;
        let mut fg = match (kind, colorize) {
            (Some(span), Some(scheme)) => kind_color(theme, span.kind, scheme),
            _ => theme.resolve(cell.fg, theme.foreground),
        };
        // Bold text in one of the first 8 colors is shown in the bright one.
        if let (true, Color::Indexed(index @ 0..=7)) = (cell.bold, cell.fg) {
            fg = theme.indexed(index + 8);
        }
        let mut bg = match lit {
            Some(span) => span.color.0,
            None => theme.resolve(cell.bg, theme.background),
        };
        if cell.inverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        // Selected cells have the band behind them, not their background.
        let marked = selected.is_some_and(|s| s.contains(col, row));
        if marked {
            (fg, bg) = (marking::ink(theme, fg, bg), theme.background);
        }
        let (bold, italic, underline) = (cell.bold, cell.italic, cell.underline);
        let style = Style { fg, bg, bold, italic, underline, marked };
        cells.push((col, cell.ch, cell.wide, style));
    }
    // Arabic and Hebrew: joined letter shapes, shown right to left. Only
    // one-cell characters move, so each slot keeps its column and width.
    let chars: Vec<char> = cells.iter().map(|&(_, ch, _, _)| ch).collect();
    if let Some(shown) = crate::rtl::display(&chars) {
        let logical = cells.clone();
        for (slot, (from, ch)) in cells.iter_mut().zip(shown) {
            let (_, _, wide, style) = logical[from];
            if !wide && !slot.2 {
                (slot.1, slot.3) = (ch, style);
            }
        }
    }
    for (col, ch, wide, style) in cells {
        let width = if wide { 2 } else { 1 };
        match runs.last_mut() {
            Some(run) if joinable && !wide && run.style == style => {
                run.text.push(ch);
                run.width += 1;
            }
            _ => runs.push(Run { col, width, text: ch.to_string(), style }),
        }
        joinable = !wide;
    }
    runs
}

/// Where to draw the cursor in the view, if it is to be drawn: hidden by the
/// program, or scrolled out of the view, it is not.
pub fn cursor_cell(screen: &Terminal) -> Option<(u16, u16)> {
    let cursor = screen.cursor();
    let row = usize::from(cursor.row) + screen.display_offset();
    let (_, rows) = screen.size();
    if !cursor.visible || row >= usize::from(rows) {
        return None;
    }
    Some((visual_col(screen, cursor.col, row as u16), row as u16))
}

/// The column where logical column `col` of view row `row` is drawn: moved
/// inside right-to-left text as [`row_runs`] moves the characters. On the
/// blanks after a right-to-left word (typing at a prompt) the cursor goes
/// just left of the last letter, where the next one will appear.
fn visual_col(screen: &Terminal, col: u16, row: u16) -> u16 {
    let (cols, _) = screen.size();
    let cells: Vec<(u16, char, bool)> = (0..cols)
        .filter_map(|c| {
            screen.cell(c, row).filter(|cell| !cell.spacer).map(|cell| (c, cell.ch, cell.wide))
        })
        .collect();
    let chars: Vec<char> = cells.iter().map(|&(_, ch, _)| ch).collect();
    let Some(shown) = crate::rtl::display(&chars) else { return col };
    let Some(index) = cells.iter().position(|&(c, _, _)| c == col) else { return col };
    // Only one-cell characters move (see `row_runs_lit`).
    let place = |i: usize| {
        let k = shown.iter().position(|&(from, _)| from == i)?;
        (!cells[k].2 && !cells[i].2).then_some(cells[k].0)
    };
    let at_end = chars[index..].iter().all(|&c| c == ' ');
    let after_rtl = at_end && index > 0 && crate::rtl::is_rtl(chars[index - 1]);
    match after_rtl.then(|| place(index - 1)).flatten() {
        Some(last) => last.saturating_sub(1),
        None => place(index).unwrap_or(col),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wharfterm_term::SelectionKind;

    fn screen(bytes: &[u8]) -> Terminal {
        let mut screen = Terminal::new(10, 3, 100);
        screen.feed(bytes);
        screen
    }

    #[test]
    fn palette() {
        let theme = Theme::default();
        assert_eq!(theme.indexed(1), [205, 0, 0]);
        assert_eq!(theme.indexed(16), [0, 0, 0]);
        assert_eq!(theme.indexed(196), [255, 0, 0]);
        assert_eq!(theme.indexed(231), [255, 255, 255]);
        assert_eq!(theme.indexed(232), [8, 8, 8]);
        assert_eq!(theme.indexed(255), [238, 238, 238]);
    }

    #[test]
    fn light_colors_stay_readable_on_their_background() {
        assert_eq!(Theme::pick(Colors::Xterm, false), Theme::light());
        assert_eq!(Theme::pick(Colors::Xterm, true), Theme::default());
        let schemes = [
            Theme::pick(Colors::Xterm, false),
            Theme::pick(Colors::Wharfterm, false),
            Theme::pick(Colors::Wharfterm, true),
        ];
        for theme in schemes {
            assert!(contrast(theme.foreground, theme.background) >= 7.0);
            for index in (1..=6).chain(9..=14) {
                let ratio = contrast(theme.ansi[index], theme.background);
                assert!(ratio >= 3.0, "color {index}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn built_in_schemes_have_their_published_colours() {
        let solarized = Theme::pick(Colors::SolarizedDark, false);
        assert_eq!((solarized.foreground, solarized.background), ([131, 148, 150], [0, 43, 54]));
        assert_eq!(solarized.ansi[9], [203, 75, 22], "orange");
        let light = Theme::pick(Colors::SolarizedLight, true);
        assert_eq!((light.background, light.ansi), ([253, 246, 227], solarized.ansi));
        assert_eq!(Theme::pick(Colors::Dracula, true).background, [40, 42, 54]);
        assert_eq!(Theme::pick(Colors::Nord, true).ansi[14], [143, 188, 187]);
        // Tango follows the window; the others keep their background.
        assert_ne!(Theme::pick(Colors::Tango, true), Theme::pick(Colors::Tango, false));
        assert_eq!(Theme::pick(Colors::Gruvbox, true), Theme::pick(Colors::Gruvbox, false));
        let mut seen = Vec::new();
        for colors in Colors::ALL {
            for dark in [true, false] {
                let theme = Theme::pick(colors, dark);
                let ratio = contrast(theme.foreground, theme.background);
                assert!(ratio >= 4.0, "{colors:?} text: {ratio:.2}");
                seen.push(theme);
            }
        }
        seen.dedup();
        assert_eq!(seen.len(), 2 * 3 + 6, "Wharfterm, xterm and Tango have two each");
    }

    #[test]
    fn a_chosen_user_scheme_wins_over_the_built_in_one() {
        use wharfterm_core::highlight::Color;
        let mut ansi = [Color([0, 0, 0]); 16];
        ansi[1] = Color([200, 10, 10]);
        let owl = UserScheme {
            name: "Owl".into(),
            foreground: Color([214, 222, 235]),
            background: Color([1, 22, 39]),
            ansi,
        };
        let mut set = Appearance { schemes: vec![owl], ..Appearance::default() };
        assert_eq!(Theme::of(&set, true), Theme::wharfterm_dark(), "not chosen");
        set.custom_colors = Some("Owl".into());
        let theme = Theme::of(&set, false);
        assert_eq!((theme.background, theme.ansi[1]), ([1, 22, 39], [200, 10, 10]));
    }

    #[test]
    fn plain_output_is_coloured_by_kind_and_program_colours_are_kept() {
        let theme = Theme::wharfterm_dark();
        let fg_of = |runs: &[Run], text: &str| {
            runs.iter().find(|run| run.text.trim() == text).map(|run| run.style.fg)
        };
        let mut wide = Terminal::new(40, 3, 100);
        wide.feed(b"42 failed ok /tmp \x1b[31m7\x1b[0m");
        let runs = row_runs_lit(&wide, 0, &theme, &[], Some(&Scheme::default()));
        assert_eq!(fg_of(&runs, "42"), Some(theme.ansi[13]), "{runs:?}");
        assert_eq!(fg_of(&runs, "failed"), Some(theme.ansi[9]));
        assert_eq!(fg_of(&runs, "ok"), Some(theme.ansi[10]));
        assert_eq!(fg_of(&runs, "/tmp"), Some(theme.ansi[14]));
        // The program's own red stays its red, not a number's colour.
        assert_eq!(fg_of(&runs, "7"), Some(theme.ansi[1]));
        // Off: all plain.
        let off = row_runs_lit(&wide, 0, &theme, &[], None);
        assert_eq!(fg_of(&off, "42 failed ok /tmp"), Some(theme.foreground));
        // An HTTP status by its meaning, not as a number.
        let mut http = Terminal::new(60, 3, 100);
        http.feed(b"HTTP/1.1 502 Bad Gateway");
        let runs = row_runs_lit(&http, 0, &theme, &[], Some(&Scheme::default()));
        assert_eq!(fg_of(&runs, "502"), Some(theme.ansi[9]), "{runs:?}");
        // A colour chosen for a kind; the others keep the theme's.
        let colors = [(Kind::Number, "#123456".parse().unwrap())].into();
        let scheme = Scheme { colors, ..Scheme::default() };
        let mine = row_runs_lit(&wide, 0, &theme, &[], Some(&scheme));
        assert_eq!(fg_of(&mine, "42"), Some([0x12, 0x34, 0x56]));
        assert_eq!(fg_of(&mine, "ok"), Some(theme.ansi[10]));
        // Full-screen programs (less, vi) too; what they colour is theirs.
        wide.feed(b"\x1b[?1049h\x1b[H42 \x1b[7mfailed\x1b[0m");
        let full = row_runs_lit(&wide, 0, &theme, &[], Some(&Scheme::default()));
        assert_eq!(fg_of(&full, "42"), Some(theme.ansi[13]));
        assert_eq!(fg_of(&full, "failed"), Some(theme.background));
    }

    #[test]
    fn runs_split_where_the_style_changes() {
        let theme = Theme::default();
        let runs = row_runs(&screen(b"ab\x1b[31;1mcd\x1b[0;7me"), 0, &theme);
        let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["ab", "cd", "e", "     "]);
        assert_eq!((runs[1].col, runs[1].width), (2, 2));
        // Bold red is shown bright red.
        assert_eq!(runs[1].style.fg, [255, 0, 0]);
        assert!(runs[1].style.bold);
        // Inverse swaps the default colors.
        assert_eq!(runs[2].style.fg, theme.background);
        assert_eq!(runs[2].style.bg, theme.foreground);
        assert_eq!(runs[0].style.fg, theme.foreground);
    }

    #[test]
    fn true_color_italic_and_underline() {
        let runs = row_runs(&screen(b"\x1b[38;2;1;2;3;48;5;21;3;4mx"), 0, &Theme::default());
        let style = runs[0].style;
        assert_eq!((style.fg, style.bg), ([1, 2, 3], [0, 0, 255]));
        assert!(style.italic && style.underline && !style.bold);
    }

    #[test]
    fn a_wide_character_is_its_own_run_of_two_columns() {
        let runs = row_runs(&screen("a\u{4e2d}b".as_bytes()), 0, &Theme::default());
        let cols: Vec<(u16, u16, &str)> =
            runs.iter().map(|r| (r.col, r.width, r.text.as_str())).collect();
        assert_eq!(cols[..2], [(0, 1, "a"), (1, 2, "\u{4e2d}")]);
        // The blanks after "b" share its style.
        assert_eq!(cols[2], (3, 7, "b      "));
    }

    #[test]
    fn highlighted_text_gets_its_background_after_a_wide_character() {
        let theme = Theme::default();
        let color = Some("#204080".parse().unwrap());
        let rules = [Highlight { text: "Err".into(), ignore_case: true, color, notify: false }];
        // "中" takes two columns but is one character of the line.
        let runs = row_runs_lit(&screen("\u{4e2d}ERR!".as_bytes()), 0, &theme, &rules, None);
        let texts: Vec<(u16, &str, Rgb)> =
            runs.iter().map(|r| (r.col, r.text.as_str(), r.style.bg)).collect();
        assert_eq!(texts[1], (2, "ERR", [0x20, 0x40, 0x80]));
        assert_eq!(texts[2], (5, "!    ", theme.background));
        assert_eq!(texts[0].2, theme.background);
        let unlit = row_runs_lit(&screen(b"ERR"), 0, &theme, &[], None);
        assert_eq!(unlit, row_runs(&screen(b"ERR"), 0, &theme));
    }

    #[test]
    fn selected_cells_are_marked_and_keep_their_colour() {
        let theme = Theme::default();
        let mut screen = screen(b"ab\x1b[7mcd");
        screen.start_selection(SelectionKind::Simple, 1, 0, false);
        screen.extend_selection(2, 0, true);
        let runs = row_runs(&screen, 0, &theme);
        let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        // An inverse cell's dark text could not be read on the band: it is
        // shown as its neighbour.
        assert_eq!(texts[..2], ["a", "bc"]);
        assert!(texts[2].starts_with('d'));
        let marked: Vec<bool> = runs.iter().map(|r| r.style.marked).collect();
        assert_eq!(marked[..3], [false, true, false]);
        assert_eq!((runs[0].style.fg, runs[0].style.bg), (theme.foreground, theme.background));
        assert_eq!((runs[1].style.fg, runs[1].style.bg), (theme.foreground, theme.background));
    }

    #[test]
    fn lam_alef_ligature_keeps_both_cells_selectable() {
        let theme = Theme::default();
        // "لا" then "x": the ligature in the lam's cell (shown right), the
        // alef's cell blank (shown left); selecting only the alef marks
        // the blank cell.
        let mut screen = screen("لاx".as_bytes());
        screen.start_selection(SelectionKind::Simple, 1, 0, false);
        screen.extend_selection(1, 0, true);
        let runs = row_runs(&screen, 0, &theme);
        assert_eq!(runs[0].text, " ");
        assert_eq!(runs[0].col, 0);
        assert!(runs[0].style.marked && !runs[1].style.marked);
        assert!(runs[1].text.starts_with("\u{FEFB}x"));
    }

    #[test]
    fn cursor_follows_right_to_left_text() {
        // "ab بت": the two letters are shown swapped (ت at 3, ب at 4).
        let mut screen = screen("ab بت".as_bytes());
        // Typing at the end: the cursor sits just left of the last letter.
        assert_eq!(cursor_cell(&screen), Some((2, 0)));
        // On ب (logical column 3), drawn where ب is shown.
        screen.feed(b"\x1b[4G");
        assert_eq!(cursor_cell(&screen), Some((4, 0)));
        // On the Latin text, unchanged.
        screen.feed(b"\x1b[1G");
        assert_eq!(cursor_cell(&screen), Some((0, 0)));
    }

    #[test]
    fn cursor_is_hidden_when_asked_or_scrolled_away() {
        let mut screen = screen(b"ab");
        assert_eq!(cursor_cell(&screen), Some((2, 0)));
        screen.feed(b"\r\n\r\n\r\n\r\n");
        assert_eq!(cursor_cell(&screen), Some((0, 2)));
        screen.scroll(1);
        assert_eq!(cursor_cell(&screen), None);
        screen.scroll_to_bottom();
        screen.feed(b"\x1b[?25l");
        assert_eq!(cursor_cell(&screen), None);
    }
}
