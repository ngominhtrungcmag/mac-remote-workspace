//! Streaming boundary for unsupported OSC control strings. The pinned VTE
//! parser's std feature accumulates OSC payload in an unbounded Vec *before*
//! invoking callbacks. We have no OSC actions, so discard these strings before
//! vt100 sees them, including across arbitrary PTY read boundaries.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Filter {
    #[default]
    Normal,
    Escape,
    Osc,
}

impl Filter {
    pub(super) fn process<CB: vt100::Callbacks>(
        &mut self,
        parser: &mut vt100::Parser<CB>,
        mut bytes: &[u8],
    ) {
        while !bytes.is_empty() {
            match self {
                Self::Normal => match bytes.iter().position(|byte| *byte == 0x1b) {
                    Some(index) => {
                        parser.process(&bytes[..=index]);
                        bytes = &bytes[index + 1..];
                        *self = Self::Escape;
                    }
                    None => {
                        parser.process(bytes);
                        return;
                    }
                },
                Self::Escape => {
                    let byte = bytes[0];
                    bytes = &bytes[1..];
                    if byte == b']' {
                        // VTE is in Escape, not OSC yet. CAN cancels that
                        // escape without a visible character or callback side effect.
                        parser.process(b"\x18");
                        *self = Self::Osc;
                    } else {
                        parser.process(&[byte]);
                        // Match VTE Escape state: C0 controls, repeated ESC,
                        // DEL and high bytes do not exit the state; a final,
                        // intermediate, CAN or SUB does. Missing this would
                        // permit ESC <ignored-control> ] to reach OSC storage.
                        if matches!(byte, 0x18 | 0x1a | 0x20..=0x7e) {
                            *self = Self::Normal;
                        }
                    }
                }
                Self::Osc => match bytes
                    .iter()
                    .position(|byte| matches!(byte, 0x07 | 0x18 | 0x1a | 0x1b))
                {
                    Some(index) => {
                        let terminator = bytes[index];
                        bytes = &bytes[index + 1..];
                        if terminator == 0x1b {
                            // ESC ends OSC and starts a possibly unrelated
                            // escape (including ESC \\ ST or a new OSC).
                            parser.process(b"\x1b");
                            *self = Self::Escape;
                        } else {
                            *self = Self::Normal;
                        }
                    }
                    None => return, // no payload retained
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discards_large_unterminated_osc_with_constant_boundary_state() {
        assert!(std::mem::size_of::<Filter>() <= 8);
        let mut filter = Filter::default();
        let mut parser = vt100::Parser::new(4, 40, 0);
        // Ignored bytes inside ESC must not bypass stripping.
        for byte in b"a\x1b\x00\x7f\xff]52;c;" {
            filter.process(&mut parser, &[*byte]);
        }
        // 16 MiB of hostile payload in fixed chunks; no growing parser OSC
        // buffer, and nothing from the unsupported payload appears on screen.
        let chunk = [b'x'; 4096];
        for _ in 0..4096 {
            filter.process(&mut parser, &chunk);
        }
        assert_eq!(filter, Filter::Osc);
        assert_eq!(parser.screen().contents(), "a");
        filter.process(&mut parser, b"\x1b");
        filter.process(&mut parser, b"\\b");
        assert_eq!(filter, Filter::Normal);
        assert_eq!(parser.screen().contents(), "ab");
    }

    #[test]
    fn adjacent_text_csi_utf8_cancellation_and_nested_osc_are_preserved() {
        for terminator in [b"\x07".as_slice(), b"\x18", b"\x1a", b"\x1b\\"] {
            let mut filter = Filter::default();
            let mut parser = vt100::Parser::new(4, 40, 0);
            let mut bytes = "Việt 界e\u{301}\x1b]8;;file:///synthetic"
                .as_bytes()
                .to_vec();
            bytes.extend_from_slice(terminator);
            bytes.extend_from_slice(b"\x1b[31mX\x1b[0m\x1b]0;old\x1b]2;another\x07Y");
            // Every byte boundary, including UTF-8 continuation bytes.
            for byte in bytes {
                filter.process(&mut parser, &[byte]);
            }
            assert_eq!(parser.screen().contents(), "Việt 界e\u{301}XY");
            assert_eq!(
                parser.screen().cell(0, 8).unwrap().fgcolor(),
                vt100::Color::Idx(1)
            );
        }
    }
}
