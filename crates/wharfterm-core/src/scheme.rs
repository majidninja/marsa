//! Terminal colour schemes of the user's, imported from other terminals and
//! kept in the profile file as `[[appearance.scheme]]`:
//!
//! ```toml
//! [appearance]
//! custom_colors = "Night Owl"   # use this scheme instead of `colors`
//!
//! [[appearance.scheme]]
//! name = "Night Owl"
//! foreground = "#d6deeb"
//! background = "#011627"
//! ansi = ["#011627", "#ef5350", ...]   # 16: black ... white, then the bright ones
//! ```

use serde::{Deserialize, Serialize};

use crate::highlight::Color;

/// A scheme: text and background colours and the 16 ANSI colours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserScheme {
    pub name: String,
    pub foreground: Color,
    pub background: Color,
    pub ansi: [Color; 16],
}

/// A scheme named `name` from an iTerm2 `.itermcolors` file (an XML
/// property list of colour dictionaries with float components 0 to 1).
pub fn from_itermcolors(name: &str, text: &str) -> Result<UserScheme, String> {
    let color = |key: &str| {
        itermcolor(text, key).ok_or_else(|| format!("Not an iTerm2 colour file: no \"{key}\""))
    };
    let mut ansi = [Color([0; 3]); 16];
    for (index, slot) in ansi.iter_mut().enumerate() {
        *slot = color(&format!("Ansi {index} Color"))?;
    }
    Ok(UserScheme {
        name: name.trim().to_owned(),
        foreground: color("Foreground Color")?,
        background: color("Background Color")?,
        ansi,
    })
}

/// The schemes in a file the user chose to import: Windows Terminal JSON
/// when it starts with `{` or `[`, else an iTerm2 `.itermcolors` file named
/// `name`.
pub fn from_file(name: &str, text: &str) -> Result<Vec<UserScheme>, String> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    // settings.json may open with a comment.
    if without_comments(text).trim_start().starts_with(['{', '[']) {
        from_windows_terminal(text)
    } else {
        from_itermcolors(name, text).map(|scheme| vec![scheme])
    }
}

/// The Windows Terminal JSON names of the 16 ANSI colours, in order.
const WT_ANSI: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "purple",
    "cyan",
    "white",
    "brightBlack",
    "brightRed",
    "brightGreen",
    "brightYellow",
    "brightBlue",
    "brightPurple",
    "brightCyan",
    "brightWhite",
];

/// Windows Terminal schemes: one scheme object, a list of them, or a whole
/// `settings.json` (comments allowed) with a `schemes` list.
pub fn from_windows_terminal(text: &str) -> Result<Vec<UserScheme>, String> {
    let value: serde_json::Value = serde_json::from_str(&without_comments(text))
        .map_err(|error| format!("Not a Windows Terminal JSON file: {error}"))?;
    let list = match &value {
        serde_json::Value::Array(list) => list.as_slice(),
        serde_json::Value::Object(map) => match map.get("schemes") {
            Some(serde_json::Value::Array(list)) => list.as_slice(),
            _ => std::slice::from_ref(&value),
        },
        _ => return Err("Not a Windows Terminal scheme: neither an object nor a list".into()),
    };
    let schemes = list.iter().map(wt_scheme).collect::<Result<Vec<_>, _>>()?;
    if schemes.is_empty() {
        return Err("No colour schemes in this file".into());
    }
    Ok(schemes)
}

/// One Windows Terminal scheme object.
fn wt_scheme(value: &serde_json::Value) -> Result<UserScheme, String> {
    let name = value.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
    let label = if name.is_empty() { "scheme" } else { name };
    let color = |key: &str| -> Result<Color, String> {
        let text = value
            .get(key)
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("Windows Terminal scheme \"{label}\": no \"{key}\""))?;
        wt_color(text).ok_or_else(|| format!("\"{label}\": \"{key}\" is not a colour: {text}"))
    };
    let mut ansi = [Color([0; 3]); 16];
    for (slot, key) in ansi.iter_mut().zip(WT_ANSI) {
        *slot = color(key)?;
    }
    Ok(UserScheme {
        name: name.to_owned(),
        foreground: color("foreground")?,
        background: color("background")?,
        ansi,
    })
}

/// `#rrggbb` or `#rgb`.
fn wt_color(text: &str) -> Option<Color> {
    let text = text.trim();
    match text.len() {
        4 => {
            let short: Vec<char> = text.strip_prefix('#')?.chars().collect();
            let long: String = short.iter().flat_map(|&c| [c, c]).collect();
            format!("#{long}").parse().ok()
        }
        _ => text.parse().ok(),
    }
}

/// `text` with `//` and `/* */` comments outside strings blanked out, as
/// Windows Terminal allows them in `settings.json`.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

/// The colour dictionary that follows `<key>key</key>` in `text`.
fn itermcolor(text: &str, key: &str) -> Option<Color> {
    let tag = format!("<key>{key}</key>");
    let after = &text[text.find(&tag)? + tag.len()..];
    let open = after.trim_start().strip_prefix("<dict>")?;
    let dict = &open[..open.find("</dict>")?];
    let channel = |name: &str| component(dict, name);
    Some(Color([channel("Red")?, channel("Green")?, channel("Blue")?]))
}

/// `<key>{name} Component</key><real>0.5</real>` in `dict`, as 0 to 255.
fn component(dict: &str, name: &str) -> Option<u8> {
    let tag = format!("<key>{name} Component</key>");
    let after = dict[dict.find(&tag)? + tag.len()..].trim_start();
    let (open, close) = match after {
        _ if after.starts_with("<real>") => ("<real>", "</real>"),
        _ if after.starts_with("<integer>") => ("<integer>", "</integer>"),
        _ => return None,
    };
    let value = &after[open.len()..after.find(close)?];
    let value: f64 = value.trim().parse().ok()?;
    Some((value.clamp(0.0, 1.0) * 255.0).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A colour dictionary as iTerm2 writes it.
    fn entry(key: &str, [r, g, b]: [f64; 3]) -> String {
        format!(
            "\t<key>{key}</key>\n\t<dict>\n\t\t<key>Alpha Component</key>\n\t\t<real>1</real>\n\
             \t\t<key>Blue Component</key>\n\t\t<real>{b}</real>\n\
             \t\t<key>Color Space</key>\n\t\t<string>sRGB</string>\n\
             \t\t<key>Green Component</key>\n\t\t<real>{g}</real>\n\
             \t\t<key>Red Component</key>\n\t\t<real>{r}</real>\n\t</dict>\n"
        )
    }

    fn sample(skip: Option<&str>) -> String {
        let mut keys: Vec<(String, [f64; 3])> =
            (0..16).map(|n| (format!("Ansi {n} Color"), [f64::from(n) / 15.0, 0.0, 1.0])).collect();
        keys.push(("Background Color".into(), [0.0, 0.0862745, 0.152941]));
        keys.push(("Foreground Color".into(), [0.839216, 0.870588, 0.921569]));
        keys.push(("Cursor Color".into(), [1.0, 1.0, 1.0]));
        let body: String = keys
            .iter()
            .filter(|(key, _)| Some(key.as_str()) != skip)
            .map(|(key, rgb)| entry(key, *rgb))
            .collect();
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\
             {body}</dict>\n</plist>\n"
        )
    }

    #[test]
    fn reads_an_iterm2_colour_file() {
        let scheme = from_itermcolors(" Night Owl ", &sample(None)).expect("parse");
        assert_eq!(scheme.name, "Night Owl");
        assert_eq!(scheme.background, Color([0x00, 0x16, 0x27]));
        assert_eq!(scheme.foreground, Color([0xd6, 0xde, 0xeb]));
        assert_eq!(scheme.ansi[0], Color([0, 0, 255]));
        assert_eq!(scheme.ansi[15], Color([255, 0, 255]));
        assert_eq!(scheme.ansi[3], Color([51, 0, 255]));
    }

    #[test]
    fn a_missing_colour_is_named() {
        let error = from_itermcolors("x", &sample(Some("Ansi 7 Color"))).unwrap_err();
        assert!(error.contains("Ansi 7 Color"), "{error}");
        assert!(from_itermcolors("x", "{\"name\": \"json\"}").is_err());
        // Integers (0 or 1) are components too.
        let text = sample(None).replace("<real>1</real>", "<integer>1</integer>");
        assert_eq!(from_itermcolors("x", &text).unwrap().ansi[15], Color([255, 0, 255]));
    }

    /// A Windows Terminal scheme object named `name`.
    fn wt(name: &str) -> String {
        let ansi: Vec<String> = WT_ANSI
            .iter()
            .enumerate()
            .map(|(n, key)| format!("\"{key}\": \"#0000{:02X}\"", n * 16))
            .collect();
        format!(
            "{{\"name\": \"{name}\", \"foreground\": \"#CCCCCC\", \"background\": \"#0C0C0C\", \
             \"cursorColor\": \"#FFFFFF\", {}}}",
            ansi.join(", ")
        )
    }

    #[test]
    fn reads_windows_terminal_schemes() {
        let one = from_file("ignored", &wt("Campbell")).expect("one");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].name, "Campbell");
        assert_eq!(one[0].foreground, Color([0xcc; 3]));
        assert_eq!(one[0].background, Color([0x0c; 3]));
        assert_eq!(one[0].ansi[5], Color([0, 0, 0x50]));
        assert_eq!(one[0].ansi[15], Color([0, 0, 0xf0]));

        let list = format!("\u{feff} [{}, {}]", wt("A"), wt("B"));
        let names: Vec<String> =
            from_file("x", &list).unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["A", "B"]);

        // A settings.json, with comments (one holding a quote and `//` in a string).
        let settings = format!(
            "// Windows Terminal settings\n{{\n  \"profiles\": {{ \"url\": \"https://x/\" }},\n\
             /* \"schemes\": [] */\n  \"schemes\": [ {} ]\n}}\n",
            wt("One Half Dark")
        );
        assert_eq!(from_file("x", &settings).unwrap()[0].name, "One Half Dark");

        // Short colours.
        let short = wt("S").replace("\"#CCCCCC\"", "\"#abc\"");
        assert_eq!(from_file("x", &short).unwrap()[0].foreground, Color([0xaa, 0xbb, 0xcc]));
    }

    #[test]
    fn windows_terminal_errors_are_named() {
        let error =
            from_file("x", &wt("Odd").replace("\"brightPurple\"", "\"magenta\"")).unwrap_err();
        assert!(error.contains("brightPurple") && error.contains("Odd"), "{error}");
        assert!(from_file("x", "{\"schemes\": []}").unwrap_err().contains("No colour schemes"));
        assert!(from_file("x", "[1, 2").is_err());
        let bad = wt("B").replace("#CCCCCC", "white");
        assert!(from_file("x", &bad).unwrap_err().contains("not a colour"));
        // iTerm2 files still go through the same entry point.
        assert_eq!(from_file("Owl", &sample(None)).unwrap()[0].name, "Owl");
    }

    #[test]
    fn schemes_are_kept_as_hex_colours() {
        let scheme = from_itermcolors("Owl", &sample(None)).expect("parse");
        let text = toml::to_string(&scheme).expect("write");
        assert!(text.contains("background = \"#001627\""), "{text}");
        assert_eq!(toml::from_str::<UserScheme>(&text).expect("read"), scheme);
    }
}
