//! What the Enter key sends. Terminals send CR; some serial devices and raw
//! TCP services want LF or CR LF instead (`line_ending` in a profile).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    /// Carriage return, as every terminal sends.
    #[default]
    Cr,
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn is_cr(&self) -> bool {
        *self == LineEnding::Cr
    }

    pub fn bytes(self) -> &'static [u8] {
        match self {
            LineEnding::Cr => b"\r",
            LineEnding::Lf => b"\n",
            LineEnding::Crlf => b"\r\n",
        }
    }

    /// Typed or pasted input with every CR (Enter) sent as this line ending.
    pub fn apply(self, input: Vec<u8>) -> Vec<u8> {
        if self.is_cr() || !input.contains(&b'\r') {
            return input;
        }
        let mut out = Vec::with_capacity(input.len() + 1);
        for byte in input {
            match byte {
                b'\r' => out.extend_from_slice(self.bytes()),
                other => out.push(other),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_becomes_the_chosen_ending() {
        let typed = || b"ls\r\x1b[A\r".to_vec();
        assert_eq!(LineEnding::Cr.apply(typed()), typed());
        assert_eq!(LineEnding::Lf.apply(typed()), b"ls\n\x1b[A\n");
        assert_eq!(LineEnding::Crlf.apply(typed()), b"ls\r\n\x1b[A\r\n");
        assert_eq!(LineEnding::Crlf.apply(b"no enter".to_vec()), b"no enter");
        assert!(LineEnding::default().is_cr());
    }
}
