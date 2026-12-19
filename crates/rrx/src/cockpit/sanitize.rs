//! Terminal output permitted to reach the browser.
use std::iter::Peekable;

pub(super) fn screen(bytes: &[u8]) -> String {
    clean(bytes, true)
}

pub(super) fn plain(bytes: &[u8]) -> String {
    clean(bytes, false)
}

fn clean(bytes: &[u8], allow_sgr: bool) -> String {
    let mut text = String::with_capacity(bytes.len());
    let mut chars = bytes
        .utf8_chunks()
        .flat_map(|chunk| {
            chunk
                .valid()
                .chars()
                .chain(chunk.invalid().iter().map(|&byte| {
                    if (0x80..=0x9f).contains(&byte) {
                        char::from(byte)
                    } else {
                        '\u{fffd}'
                    }
                }))
        })
        .peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    csi(&mut chars, allow_sgr, &mut text);
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    let osc = chars.next() == Some(']');
                    control_string(&mut chars, osc);
                }
                _ => {
                    // An ESC sequence has optional intermediates and one final.
                    while chars.next_if(|ch| (' '..='/').contains(ch)).is_some() {}
                    chars.next_if(|ch| ('0'..='~').contains(ch));
                }
            },
            '\u{009b}' => csi(&mut chars, false, &mut text),
            '\u{009d}' => control_string(&mut chars, true),
            '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}' => control_string(&mut chars, false),
            '\n' => text.push(ch),
            ch if !ch.is_control() => text.push(ch),
            _ => {}
        }
    }
    text
}

fn csi(chars: &mut impl Iterator<Item = char>, mut sgr: bool, text: &mut String) {
    let start = text.len();
    if sgr {
        text.push_str("\x1b[");
    }
    for ch in chars {
        match ch {
            'm' if sgr => {
                text.push(ch);
                return;
            }
            '@'..='~' => break,
            '0'..='9' | ';' if sgr => text.push(ch),
            _ => sgr = false,
        }
    }
    text.truncate(start);
}

fn control_string(chars: &mut Peekable<impl Iterator<Item = char>>, osc: bool) {
    while let Some(ch) = chars.next() {
        if ch == '\u{009c}'
            || (osc && ch == '\x07')
            || (ch == '\x1b' && chars.next_if_eq(&'\\').is_some())
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // T-SANITIZE mutation: pass any CSI final or keep OSC/control-string bodies.
    #[test]
    fn t_sanitize_terminal_output() {
        let raw = concat!(
            "abc\x1b]8;;https://example.invalid\x1b\\link\x1b]8;;\x1b\\",
            "\x1b]52;c;secret\x07\x1b]0;title\x07\x1b]2;other\x1b\\",
            "\x1bPdata\x1b\\\x1b[>c\x1b[5n\x1b[12;34R\x1b[?1000h\x1b[?2004l",
            "\x00\x07\t\r\x7f\u{0085}\n\x1b[38;5;12mblue\x1b[m https://example.invalid",
        );
        assert_eq!(
            screen(raw.as_bytes()),
            "abclink\n\x1b[38;5;12mblue\x1b[m https://example.invalid"
        );
        assert_eq!(
            plain(raw.as_bytes()),
            "abclink\nblue https://example.invalid"
        );
        assert_eq!(screen(b"x\x9d52;hidden\x9cy\x9b31mz"), "xyz");
        assert_eq!(screen(b"before\x1b]unfinished"), "before");
    }
}
