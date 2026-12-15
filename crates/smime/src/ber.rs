//! BER to DER for CMS. Thunderbird (NSS) and Outlook stream their CMS objects as BER, with
//! indefinite lengths and octet strings cut into chunks; the `der` crate reads DER only.

use crate::{Error, Result};

const OCTET_STRING: u8 = 0x04;
const OID: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
const CONSTRUCTED: u8 = 0x20;
/// `[0] IMPLICIT` of a primitive, and of a constructed value.
const CONTEXT_0: u8 = 0x80;
const CONTEXT_0_CONSTRUCTED: u8 = 0xa0;
/// Deeper nesting than any CMS object has, so hostile input can't exhaust the stack.
const MAX_DEPTH: usize = 64;

struct Tlv<'a> {
    tag: &'a [u8],
    content: Content<'a>,
}

enum Content<'a> {
    Primitive(Vec<&'a [u8]>),
    Constructed(Vec<Tlv<'a>>),
}

/// `ber` with definite lengths and whole octet strings, which DER needs; DER comes back as it was.
pub(crate) fn to_der(ber: &[u8]) -> Result<Vec<u8>> {
    let mut rest = ber;
    let tlv = read(&mut rest, 0)?;
    let mut der = Vec::with_capacity(ber.len());
    write(&tlv, &mut der);
    Ok(der)
}

fn malformed() -> Error {
    Error::Malformed("broken BER".into())
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (taken, rest) = input.split_at_checked(n).ok_or_else(malformed)?;
    *input = rest;
    Ok(taken)
}

fn read<'a>(input: &mut &'a [u8], depth: usize) -> Result<Tlv<'a>> {
    if depth > MAX_DEPTH {
        return Err(malformed());
    }
    let whole = *input;
    let first = *take(input, 1)?.first().ok_or_else(malformed)?;
    if first & 0x1f == 0x1f {
        while take(input, 1)?.first().ok_or_else(malformed)? & 0x80 != 0 {}
    }
    let tag = &whole[..whole.len() - input.len()];
    let length = *take(input, 1)?.first().ok_or_else(malformed)?;
    let length = match length {
        0x80 => None,
        short if short < 0x80 => Some(usize::from(short)),
        long => {
            let bytes = take(input, usize::from(long & 0x7f))?;
            let value = bytes.iter().try_fold(0usize, |value, byte| {
                value.checked_mul(256)?.checked_add(usize::from(*byte))
            });
            Some(value.ok_or_else(malformed)?)
        }
    };
    if first & CONSTRUCTED == 0 {
        let content = take(input, length.ok_or_else(malformed)?)?;
        return Ok(Tlv {
            tag,
            content: Content::Primitive(vec![content]),
        });
    }
    let mut children = Vec::new();
    match length {
        Some(length) => {
            let mut inner = take(input, length)?;
            while !inner.is_empty() {
                children.push(read(&mut inner, depth + 1)?);
            }
        }
        None => {
            while !input.starts_with(&[0, 0]) {
                children.push(read(input, depth + 1)?);
            }
            take(input, 2)?;
        }
    }
    if first == OCTET_STRING | CONSTRUCTED {
        return Ok(Tlv {
            tag: &[OCTET_STRING],
            content: Content::Primitive(chunks(children).ok_or_else(malformed)?),
        });
    }
    if first == SEQUENCE {
        implicit_octet_string(&mut children);
    }
    Ok(Tlv {
        tag,
        content: Content::Constructed(children),
    })
}

/// The pieces of octet strings `children`, or `None` if one isn't an octet string.
fn chunks(children: Vec<Tlv<'_>>) -> Option<Vec<&[u8]>> {
    let mut pieces = Vec::new();
    for child in children {
        match child.content {
            Content::Primitive(content) if child.tag == [OCTET_STRING] => pieces.extend(content),
            _ => return None,
        }
    }
    Some(pieces)
}

/// An `EncryptedContentInfo` (RFC 5652 §6.1), a type, an algorithm and then the
/// `[0] IMPLICIT OCTET STRING` of the content, which BER may send cut into chunks.
fn implicit_octet_string(children: &mut [Tlv<'_>]) {
    let [kind, algorithm, content, ..] = children else {
        return;
    };
    let encrypted_content =
        kind.tag == [OID] && algorithm.tag == [SEQUENCE] && content.tag == [CONTEXT_0_CONSTRUCTED];
    if !encrypted_content {
        return;
    }
    let Content::Constructed(pieces) =
        std::mem::replace(&mut content.content, Content::Constructed(Vec::new()))
    else {
        return;
    };
    let restored = match chunks(pieces) {
        Some(pieces) => Tlv {
            tag: &[CONTEXT_0],
            content: Content::Primitive(pieces),
        },
        None => return,
    };
    *content = restored;
}

fn content_length(tlv: &Tlv<'_>) -> usize {
    match &tlv.content {
        Content::Primitive(pieces) => pieces.iter().map(|piece| piece.len()).sum(),
        Content::Constructed(children) => children.iter().map(encoded_length).sum(),
    }
}

fn encoded_length(tlv: &Tlv<'_>) -> usize {
    let length = content_length(tlv);
    tlv.tag.len() + length_octets(length).len() + length
}

fn length_octets(length: usize) -> Vec<u8> {
    match u8::try_from(length) {
        Ok(short) if short < 0x80 => vec![short],
        _ => {
            let bytes = length.to_be_bytes();
            let significant = &bytes[bytes.iter().take_while(|byte| **byte == 0).count()..];
            let count = u8::try_from(significant.len()).unwrap_or(u8::MAX);
            [&[0x80 | count], significant].concat()
        }
    }
}

fn write(tlv: &Tlv<'_>, out: &mut Vec<u8>) {
    out.extend_from_slice(tlv.tag);
    out.extend(length_octets(content_length(tlv)));
    match &tlv.content {
        Content::Primitive(pieces) => pieces.iter().for_each(|piece| out.extend_from_slice(piece)),
        Content::Constructed(children) => children.iter().for_each(|child| write(child, out)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `der` as BER the way NSS streams it: every constructed value of indefinite length, and
    /// octet strings, explicit or implicit, cut into chunks of 3 bytes.
    fn streamed(der: &[u8]) -> Vec<u8> {
        let mut rest = der;
        let tlv = read(&mut rest, 0).unwrap();
        let mut out = Vec::new();
        stream(&tlv, &mut out);
        out
    }

    fn stream(tlv: &Tlv<'_>, out: &mut Vec<u8>) {
        match &tlv.content {
            Content::Primitive(pieces) if tlv.tag == [OCTET_STRING] || tlv.tag == [CONTEXT_0] => {
                out.extend_from_slice(&[tlv.tag[0] | CONSTRUCTED, 0x80]);
                for chunk in pieces.concat().chunks(3) {
                    out.push(OCTET_STRING);
                    out.extend(length_octets(chunk.len()));
                    out.extend_from_slice(chunk);
                }
                out.extend_from_slice(&[0, 0]);
            }
            Content::Primitive(_) => write(tlv, out),
            Content::Constructed(children) => {
                out.extend_from_slice(tlv.tag);
                out.push(0x80);
                children.iter().for_each(|child| stream(child, out));
                out.extend_from_slice(&[0, 0]);
            }
        }
    }

    #[test]
    fn indefinite_lengths_and_chunked_strings_become_der() {
        let der = [
            0x30, 0x0b, 0x06, 0x01, 0x2a, 0x30, 0x00, 0x80, 0x04, 0x01, 0x02, 0x03, 0x04,
        ];
        assert_eq!(to_der(&streamed(&der)).unwrap(), der);
    }

    #[test]
    fn streamed_cms_objects_read_back_as_the_der_they_were() {
        let ann = crate::testing::Ca::new("Test CA").issue("ann@example.org");
        let signed = crate::protect::sign(b"hello", &ann, true).unwrap();
        let enveloped = crate::protect::envelope(b"hello", &[ann.certificate()]).unwrap();
        assert_eq!(
            (
                to_der(&streamed(&signed)).unwrap(),
                to_der(&streamed(&enveloped)).unwrap()
            ),
            (signed, enveloped)
        );
    }

    #[test]
    fn a_long_length_is_written_in_the_fewest_octets() {
        let mut ber = vec![0x04, 0x84, 0x00, 0x00, 0x01, 0x00];
        ber.extend([7; 256]);
        let mut der = vec![0x04, 0x82, 0x01, 0x00];
        der.extend([7; 256]);
        assert_eq!(to_der(&ber).unwrap(), der);
    }

    #[test]
    fn nesting_deeper_than_cms_is_refused() {
        let ber: Vec<u8> = std::iter::repeat_n([0x30, 0x80], 100).flatten().collect();
        assert!(to_der(&ber).is_err());
    }

    #[test]
    fn truncated_input_is_refused() {
        assert!(to_der(&[0x30, 0x05, 0x02, 0x01]).is_err());
    }
}
