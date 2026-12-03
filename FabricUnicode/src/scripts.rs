//! Each character's script and Arabic joining type (with the `scripts` feature).

use crate::{find, tables};

/// A script, as ISO 15924 names it (Latn, Arab, Hani, ...).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Script(u8);

impl Script {
    /// Unassigned characters.
    pub const UNKNOWN: Script = Script(0);
    /// Shared by many scripts: digits, punctuation, spaces, symbols.
    pub const COMMON: Script = Script(1);
    /// Marks that take the script of the character they're on.
    pub const INHERITED: Script = Script(2);

    /// Its ISO 15924 code, such as "Latn".
    pub fn code(self) -> &'static str {
        tables::SCRIPT_CODES[self.0 as usize]
    }

    pub fn from_code(code: &str) -> Option<Script> {
        tables::SCRIPT_CODES.iter().position(|c| *c == code).map(|i| Script(i as u8))
    }

    /// Common, inherited or unknown: it takes the script of the text around it.
    pub fn is_shared(self) -> bool {
        self.0 <= 2
    }
}

pub fn script(c: char) -> Script {
    Script(find(tables::SCRIPTS, c).unwrap_or(0))
}

/// How a character joins its neighbours in Arabic and similar scripts.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum JoiningType {
    /// Doesn't join.
    NonJoining,
    /// Ignored for joining (marks).
    Transparent,
    /// Joins only on its right.
    Right,
    /// Joins only on its left.
    Left,
    /// Joins on both sides.
    Dual,
    /// Joins on both sides and makes its neighbours join (tatweel, ZWJ); shaped as a dual-joining letter.
    Causing,
}

pub fn joining_type(c: char) -> JoiningType {
    match find(tables::JOINING, c) {
        Some(1) => JoiningType::Transparent,
        Some(2) => JoiningType::Right,
        Some(3) => JoiningType::Left,
        Some(4) => JoiningType::Dual,
        Some(5) => JoiningType::Causing,
        _ => JoiningType::NonJoining,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_and_joining() {
        assert_eq!((script('a').code(), script('س').code(), script('漢').code(), script('か').code()), ("Latn", "Arab", "Hani", "Hira"));
        assert_eq!((script(' '), script('\u{0301}')), (Script::COMMON, Script::INHERITED));
        assert_eq!(Script::from_code("Hebr"), Some(script('א')));
        assert_eq!((joining_type('س'), joining_type('ا'), joining_type('\u{064E}'), joining_type('a'), joining_type('\u{0640}')), (JoiningType::Dual, JoiningType::Right, JoiningType::Transparent, JoiningType::NonJoining, JoiningType::Causing));
    }
}
