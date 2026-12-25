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

    /// Ends the part: appends a quoted-printable escape that the input cut off (`=` or `=H`) as
    /// it is (RFC 2045 §6.7). Pending base64 bits are under a byte and are dropped.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        match std::mem::replace(&mut self.escape, Escape::None) {
            Escape::Equals => out.push(b'='),
            Escape::Hex(high) => out.extend_from_slice(&[b'=', high]),
            Escape::None | Escape::SoftBreak => {}
        }
        self.bit_count = 0;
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
            (Escape::Equals | Escape::SoftBreak, b'\n') => Escape::None,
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
        decoder.finish(&mut out);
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
    fn broken_quoted_printable_escapes_are_kept_up_to_the_end() {
        assert_eq!(
            decoded(TransferEncoding::QuotedPrintable, b"a=G1 b=4x =", 64),
            b"a=G1 b=4x ="
        );
    }

    #[test]
    fn finish_keeps_trailing_escape() {
        for (input, expected) in [("a=", "a="), ("a=4", "a=4"), ("a==", "a=="), ("a=3D=", "a==")] {
            for size in 1..=input.len() {
                assert_eq!(
                    decoded(TransferEncoding::QuotedPrintable, input.as_bytes(), size),
                    expected.as_bytes(),
                    "{input} {size}"
                );
            }
        }
        assert_eq!(decoded(TransferEncoding::Base64, b"SGVsbG8sA", 64), b"Hello,");

        let mut decoder = TransferDecoder::new(TransferEncoding::QuotedPrintable);
        let mut out = Vec::new();
        decoder.decode(b"=", &mut out);
        decoder.finish(&mut out);
        decoder.finish(&mut out);
        assert_eq!(out, b"=");
    }

    #[test]
    fn finish_after_a_final_soft_break_adds_nothing() {
        for input in ["a=\r\n", "a=\n", "a=\r"] {
            assert_eq!(
                decoded(TransferEncoding::QuotedPrintable, input.as_bytes(), 1),
                b"a",
                "{input:?}"
            );
        }
    }

    #[test]
    fn plain_content_passes_through() {
        assert_eq!(decoded(TransferEncoding::Plain, b"=41\r\n", 2), b"=41\r\n");
    }

    const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    /// The states a decoder can reach. Base64 keeps a whole number of 6-bit groups minus the
    /// bytes already emitted, so 0, 2, 4 or 6 bits; quoted-printable keeps only an escape, and
    /// `Hex` only after a hex digit.
    fn invariant_holds(decoder: &TransferDecoder) -> bool {
        match decoder.encoding {
            TransferEncoding::Plain => decoder.bit_count == 0 && decoder.escape == Escape::None,
            TransferEncoding::Base64 => {
                matches!(decoder.bit_count, 0 | 2 | 4 | 6) && decoder.escape == Escape::None
            }
            TransferEncoding::QuotedPrintable => {
                decoder.bits == 0
                    && decoder.bit_count == 0
                    && match decoder.escape {
                        Escape::Hex(high) => hex(high).is_some(),
                        Escape::None | Escape::Equals | Escape::SoftBreak => true,
                    }
            }
        }
    }

    fn low_bits(bits: u32, count: u32) -> u32 {
        bits & ((1 << count) - 1)
    }

    fn base64_state(bit_count: u32, bits: u32) -> TransferDecoder {
        TransferDecoder {
            bits,
            bit_count,
            ..TransferDecoder::new(TransferEncoding::Base64)
        }
    }

    #[test]
    fn base64_step_from_every_state_keeps_the_invariant_and_ignores_spent_bits() {
        const UPPER: [u32; 4] = [0, u32::MAX, 0xAAAA_AAAA, 0x5555_5555];
        for bit_count in [0, 2, 4, 6] {
            for bits in 0..1 << 12 {
                for byte in 0..=u8::MAX {
                    let mut decoder = base64_state(bit_count, bits);
                    let mut out = Vec::new();
                    decoder.decode(&[byte], &mut out);
                    assert!(invariant_holds(&decoder), "{bit_count} {bits:#x} {byte}");
                    assert!(out.len() <= 1, "{bit_count} {bits:#x} {byte}");

                    for upper in UPPER {
                        let spent = low_bits(bits, bit_count) | upper << bit_count;
                        let mut other = base64_state(bit_count, spent);
                        let mut other_out = Vec::new();
                        other.decode(&[byte], &mut other_out);
                        assert_eq!(other_out, out, "{bit_count} {bits:#x} {upper:#x} {byte}");
                        assert_eq!(other.bit_count, decoder.bit_count);
                        assert_eq!(
                            low_bits(other.bits, other.bit_count),
                            low_bits(decoder.bits, decoder.bit_count)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn quoted_printable_step_from_every_state_keeps_the_invariant() {
        let escapes = [Escape::None, Escape::Equals, Escape::SoftBreak]
            .into_iter()
            .chain((0..=u8::MAX).filter(|&b| hex(b).is_some()).map(Escape::Hex));
        for escape in escapes {
            for byte in 0..=u8::MAX {
                let mut decoder = TransferDecoder {
                    escape,
                    ..TransferDecoder::new(TransferEncoding::QuotedPrintable)
                };
                decoder.decode(&[byte], &mut Vec::new());
                assert!(invariant_holds(&decoder), "{escape:?} {byte}");
            }
        }
    }

    fn base64_encoded(bytes: [u8; 3]) -> [u8; 4] {
        let group = u32::from(bytes[0]) << 16 | u32::from(bytes[1]) << 8 | u32::from(bytes[2]);
        [18, 12, 6, 0].map(|shift| BASE64[usize::try_from(group >> shift & 63).unwrap()])
    }

    /// Decodes `encoded` into the cleared `out`, which must leave the decoder where it started.
    fn base64_round_trip(decoder: &mut TransferDecoder, out: &mut Vec<u8>, encoded: &[u8]) {
        out.clear();
        decoder.decode(encoded, out);
        assert_eq!(decoder.bit_count, 0, "{encoded:?}");
    }

    #[test]
    fn perf_base64_round_trip_every_three_bytes() {
        let mut decoder = TransferDecoder::new(TransferEncoding::Base64);
        let mut out = Vec::with_capacity(3);
        for group in 0..1u32 << 24 {
            let [_, a, b, c] = group.to_be_bytes();
            let bytes = [a, b, c];
            base64_round_trip(&mut decoder, &mut out, &base64_encoded(bytes));
            assert_eq!(out, bytes);
        }
    }

    #[test]
    fn base64_round_trip_padded_tails() {
        let mut decoder = TransferDecoder::new(TransferEncoding::Base64);
        let mut out = Vec::new();
        for first in 0..=u8::MAX {
            let [a, b, ..] = base64_encoded([first, 0, 0]);
            base64_round_trip(&mut decoder, &mut out, &[a, b, b'=', b'=']);
            assert_eq!(out, [first]);
            for second in 0..=u8::MAX {
                let [a, b, c, _] = base64_encoded([first, second, 0]);
                base64_round_trip(&mut decoder, &mut out, &[a, b, c, b'=']);
                assert_eq!(out, [first, second]);
            }
        }
    }

    #[test]
    fn quoted_printable_round_trip_every_escaped_byte() {
        for byte in 0..=u8::MAX {
            for encoded in [format!("={byte:02X}"), format!("={byte:02x}")] {
                let mut decoder = TransferDecoder::new(TransferEncoding::QuotedPrintable);
                let mut out = Vec::new();
                decoder.decode(encoded.as_bytes(), &mut out);
                assert_eq!(out, [byte], "{encoded}");
                assert_eq!(decoder.escape, Escape::None, "{encoded}");
            }
        }
    }
}
