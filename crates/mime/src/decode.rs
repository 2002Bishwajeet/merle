/// How a part's content is encoded for transfer (RFC 2045 §6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TransferEncoding {
    /// `7bit`, `8bit`, `binary`, or none given: the bytes as they are.
    #[default]
    Plain,
    QuotedPrintable,
    Base64,
}

/// Decodes a part's content as it arrives, in chunks cut anywhere. Leniently, as mail-parser
/// does: bytes outside the base64 alphabet are skipped, and a broken quoted-printable escape is
/// kept as it is.
#[derive(Debug, Clone)]
pub struct TransferDecoder {
    encoding: TransferEncoding,
    bits: u32,
    bit_count: u32,
    escape: Escape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Escape {
    None,
    Equals,
    Hex(u8),
    SoftBreak,
}

impl TransferDecoder {
    pub fn new(encoding: TransferEncoding) -> Self {
        Self {
            encoding,
            bits: 0,
            bit_count: 0,
            escape: Escape::None,
        }
    }

    /// Appends what `input` decodes to to `out`.
    pub fn decode(&mut self, input: &[u8], out: &mut Vec<u8>) {
        match self.encoding {
            TransferEncoding::Plain => out.extend_from_slice(input),
            TransferEncoding::Base64 => input.iter().for_each(|&byte| self.base64(byte, out)),
            TransferEncoding::QuotedPrintable => {
                input.iter().for_each(|&byte| self.quoted_printable(byte, out));
            }
        }
    }

    fn base64(&mut self, byte: u8, out: &mut Vec<u8>) {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                self.bit_count = 0;
                return;
            }
            _ => return,
        };
        self.bits = self.bits << 6 | u32::from(value);
        self.bit_count += 6;
        if self.bit_count >= 8 {
            self.bit_count -= 8;
            out.push((self.bits >> self.bit_count) as u8);
        }
    }

    fn quoted_printable(&mut self, byte: u8, out: &mut Vec<u8>) {
        self.escape = match (self.escape, byte) {
            (Escape::None, b'=') => Escape::Equals,
            (Escape::None, _) => {
                out.push(byte);
                Escape::None
            }
            (Escape::Equals, b'\r') => Escape::SoftBreak,
            (Escape::Equals, b'\n') => Escape::None,
            (Escape::Equals, _) if hex(byte).is_some() => Escape::Hex(byte),
            (Escape::Equals, _) => {
                out.push(b'=');
                self.escape = Escape::None;
                return self.quoted_printable(byte, out);
            }
            (Escape::Hex(high), _) => match (hex(high), hex(byte)) {
                (Some(high), Some(low)) => {
                    out.push(high << 4 | low);
                    Escape::None
                }
                _ => {
                    out.extend_from_slice(&[b'=', high]);
                    self.escape = Escape::None;
                    return self.quoted_printable(byte, out);
                }
            },
            (Escape::SoftBreak, b'\n') => Escape::None,
            (Escape::SoftBreak, _) => {
                self.escape = Escape::None;
                return self.quoted_printable(byte, out);
            }
        };
    }
}

fn hex(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `input` decoded in chunks of `size` bytes.
    fn decoded(encoding: TransferEncoding, input: &[u8], size: usize) -> Vec<u8> {
        let mut decoder = TransferDecoder::new(encoding);
        let mut out = Vec::new();
        for chunk in input.chunks(size) {
            decoder.decode(chunk, &mut out);
        }
        out
    }

    #[test]
    fn base64_split_anywhere_decodes_whole() {
        let input = b"SGVsbG8s\r\nIHdvcmxk\r\nIQ==\r\n";
        for size in 1..input.len() {
            assert_eq!(
                decoded(TransferEncoding::Base64, input, size),
                b"Hello, world!",
                "{size}"
            );
        }
    }

    #[test]
    fn base64_skips_bytes_outside_its_alphabet() {
        assert_eq!(decoded(TransferEncoding::Base64, b"SG\tV*sbG8", 64), b"Hello");
    }

    #[test]
    fn quoted_printable_split_anywhere_decodes_whole() {
        let input = b"caf=C3=A9 au l=\r\nait=\nfin\r\n";
        for size in 1..input.len() {
            assert_eq!(
                decoded(TransferEncoding::QuotedPrintable, input, size),
                "café au laitfin\r\n".as_bytes(),
                "{size}"
            );
        }
    }

    #[test]
    fn a_broken_quoted_printable_escape_is_kept() {
        assert_eq!(
            decoded(TransferEncoding::QuotedPrintable, b"a=G1 b=4x =", 64),
            b"a=G1 b=4x "
        );
    }

    #[test]
    fn plain_content_passes_through() {
        assert_eq!(decoded(TransferEncoding::Plain, b"=41\r\n", 2), b"=41\r\n");
    }
}
