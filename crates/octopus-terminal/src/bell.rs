//! Hears when a program asks for the user: the bell, or a notification
//! sequence (`OSC 9 ; text`, `OSC 777 ; notify ; title ; text`, `OSC 99`).
//! Agents in a terminal ring when they wait for an answer.

const MOST: usize = 400;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum At {
    #[default]
    Text,
    Escape,
    /// In an operating system command, which may end with a bell that is
    /// none.
    Osc,
    OscEscape,
    /// In another string (DCS, APC, PM, SOS), which ends with `ESC \`.
    Other,
    OtherEscape,
}

/// Follows the output across reads.
#[derive(Debug, Default)]
pub struct Bell {
    at: At,
    osc: Vec<u8>,
}

impl Bell {
    /// What the program asks for in `bytes`: the last text, empty for a bell
    /// alone; `None` when it asks for nothing.
    pub fn hear(&mut self, bytes: &[u8]) -> Option<String> {
        let mut heard: Option<String> = None;
        for &b in bytes {
            self.at = match (self.at, b) {
                (At::Text, 0x07) => {
                    heard.get_or_insert_default();
                    At::Text
                }
                (At::Text | At::Escape, 0x1b) => At::Escape,
                (At::Escape, b']') => {
                    self.osc.clear();
                    At::Osc
                }
                (At::Escape, b'P' | b'_' | b'^' | b'X') => At::Other,
                (At::Osc, 0x07) | (At::OscEscape, b'\\') => {
                    if let Some(t) = notice(&self.osc) {
                        heard = Some(t);
                    }
                    At::Text
                }
                (At::Osc, 0x1b) => At::OscEscape,
                (At::Osc, _) => {
                    if self.osc.len() < MOST {
                        self.osc.push(b);
                    }
                    At::Osc
                }
                (At::Other, 0x1b) => At::OtherEscape,
                (At::Other, _) => At::Other,
                (At::Text | At::Escape | At::OscEscape | At::OtherEscape, _) => At::Text,
            };
        }
        heard
    }
}

/// The text of a notification sequence.
fn notice(osc: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(osc);
    let (kind, rest) = s.split_once(';')?;
    let text = match kind {
        // `9;4;…` is a progress bar, and other numbers are other things.
        "9" => {
            let first = rest.split(';').next().unwrap_or_default();
            if !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            rest.to_owned()
        }
        "777" => rest.strip_prefix("notify;")?.replacen(';', ": ", 1),
        "99" => rest.split_once(';')?.1.to_owned(),
        _ => return None,
    };
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    Some(clean.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bell_and_a_notice_are_heard_and_a_title_is_not() {
        let hear = |parts: &[&str]| {
            let mut b = Bell::default();
            let mut heard = None;
            for p in parts {
                heard = b.hear(p.as_bytes()).or(heard);
            }
            heard
        };
        assert_eq!(hear(&["done\x07"]).as_deref(), Some(""));
        assert_eq!(hear(&["\x1b]0;my title\x07 text"]), None);
        assert_eq!(hear(&["\x1b]0;my ti", "tle\x07"]), None, "cut in two");
        assert_eq!(
            hear(&["\x1b]9;May I ru", "n it?\x07"]).as_deref(),
            Some("May I run it?")
        );
        assert_eq!(
            hear(&["\x1b]777;notify;Agent;waits\x1b\\"]).as_deref(),
            Some("Agent: waits")
        );
        assert_eq!(hear(&["\x1b]9;4;1;50\x07"]), None, "a progress bar");
        assert_eq!(hear(&["\x1bPq\x07\x1b\\ok"]), None, "in a picture");
        assert_eq!(hear(&["\x1b[31mred\x1b[0m\x07"]).as_deref(), Some(""));
    }
}
