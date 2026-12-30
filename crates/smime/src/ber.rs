//! BER to DER for CMS. Thunderbird (NSS) and Outlook stream their CMS objects as BER, with
//! indefinite lengths and octet strings cut into chunks; the `der` crate reads DER only.

use std::borrow::Cow;

use crate::{Error, Result};

const OCTET_STRING: u8 = 0x04;
const OCTET_STRING_CONSTRUCTED: u8 = OCTET_STRING | CONSTRUCTED;
const OID: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
const CONSTRUCTED: u8 = 0x20;
/// `[0] IMPLICIT` of a primitive, and of a constructed value.
const CONTEXT_0: u8 = 0x80;
const CONTEXT_0_CONSTRUCTED: u8 = 0xa0;
/// What every content type of RFC 5652 and S/MIME starts with.
const PKCS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01];
/// Deeper nesting than any CMS object has, so hostile input can't exhaust the stack.
const MAX_DEPTH: usize = 64;
/// More values than any CMS object has outside the chunks of its octet strings, which are joined
/// as they are read, so hostile input can't make a tree many times the message's size.
const MAX_VALUES: usize = 1 << 16;

struct Tlv<'a> {
    tag: &'a [u8],
    content: Content<'a>,
}

enum Content<'a> {
    /// A primitive's content, or the joined chunks of an octet string.
    Primitive(Cow<'a, [u8]>),
    Constructed(Vec<Tlv<'a>>),
}

/// `ber` with definite lengths and whole octet strings, which DER needs; DER comes back as it was.
pub(crate) fn to_der(ber: &[u8]) -> Result<Vec<u8>> {
    let mut rest = ber;
    let tlv = read(&mut rest, 0, &mut 0)?;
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

fn byte(input: &mut &[u8]) -> Result<u8> {
    let (first, rest) = input.split_first().ok_or_else(malformed)?;
    *input = rest;
    Ok(*first)
}

/// The tag of the next value, and its length: `None` when it is indefinite.
fn header<'a>(input: &mut &'a [u8]) -> Result<(&'a [u8], Option<usize>)> {
    let whole = *input;
    if byte(input)? & 0x1f == 0x1f {
        while byte(input)? & 0x80 != 0 {}
    }
    let tag = &whole[..whole.len() - input.len()];
    let length = match byte(input)? {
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
    Ok((tag, length))
}

/// Calls `each` on every value inside a constructed one of `length`, whose values end with an
/// end-of-contents marker when the length is indefinite.
fn each_value<'a>(
    input: &mut &'a [u8],
    length: Option<usize>,
    mut each: impl FnMut(&mut &'a [u8]) -> Result<()>,
) -> Result<()> {
    match length {
        Some(length) => {
            let mut inner = take(input, length)?;
            while !inner.is_empty() {
                each(&mut inner)?;
            }
        }
        None => {
            while !input.starts_with(&[0, 0]) {
                each(input)?;
            }
            take(input, 2)?;
        }
    }
    Ok(())
}

/// The next value, counting it and the values inside it in `values`.
fn read<'a>(input: &mut &'a [u8], depth: usize, values: &mut usize) -> Result<Tlv<'a>> {
    *values += 1;
    if depth > MAX_DEPTH || *values > MAX_VALUES {
        return Err(malformed());
    }
    let (tag, length) = header(input)?;
    let first = tag.first().copied().unwrap_or_default();
    if first & CONSTRUCTED == 0 {
        let content = take(input, length.ok_or_else(malformed)?)?;
        return Ok(Tlv {
            tag,
            content: Content::Primitive(Cow::Borrowed(content)),
        });
    }
    if first == OCTET_STRING_CONSTRUCTED {
        let mut octets = Vec::new();
        chunks(input, length, depth, &mut octets)?;
        return Ok(Tlv {
            tag: &[OCTET_STRING],
            content: Content::Primitive(Cow::Owned(octets)),
        });
    }
    let mut children = Vec::new();
    each_value(input, length, |inner| {
        let child = if first == SEQUENCE && encrypted_content_next(&children) {
            encrypted_content(inner, depth + 1, values)?
        } else {
            read(inner, depth + 1, values)?
        };
        children.push(child);
        Ok(())
    })?;
    Ok(Tlv {
        tag,
        content: Content::Constructed(children),
    })
}

/// Appends to `octets` the chunks of a constructed octet string of `length`, each an octet
/// string itself.
fn chunks(input: &mut &[u8], length: Option<usize>, depth: usize, octets: &mut Vec<u8>) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(malformed());
    }
    each_value(input, length, |inner| match header(inner)? {
        ([OCTET_STRING], Some(length)) => {
            octets.extend_from_slice(take(inner, length)?);
            Ok(())
        }
        ([OCTET_STRING_CONSTRUCTED], length) => chunks(inner, length, depth + 1, octets),
        _ => Err(malformed()),
    })
}

/// Whether the values read so far are the type and the algorithm of an `EncryptedContentInfo`
/// (RFC 5652 §6.1), which the `[0] IMPLICIT OCTET STRING` of the content follows. After a type
/// that isn't CMS's, a `[0]` may hold octet strings in DER too.
fn encrypted_content_next(children: &[Tlv<'_>]) -> bool {
    matches!(children, [kind, algorithm] if kind.tag == [OID]
        && matches!(&kind.content, Content::Primitive(oid) if oid.starts_with(PKCS))
        && algorithm.tag == [SEQUENCE])
}

/// The content of an `EncryptedContentInfo`, which BER may send cut into chunks, joined; a value
/// that isn't chunks is read as it is.
fn encrypted_content<'a>(input: &mut &'a [u8], depth: usize, values: &mut usize) -> Result<Tlv<'a>> {
    let mut chunked = *input;
    let mut octets = Vec::new();
    if let Ok(([CONTEXT_0_CONSTRUCTED], length)) = header(&mut chunked)
        && chunks(&mut chunked, length, depth, &mut octets).is_ok()
    {
        *input = chunked;
        return Ok(Tlv {
            tag: &[CONTEXT_0],
            content: Content::Primitive(Cow::Owned(octets)),
        });
    }
    read(input, depth, values)
}

fn content_length(tlv: &Tlv<'_>) -> usize {
    match &tlv.content {
        Content::Primitive(content) => content.len(),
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
        Content::Primitive(content) => out.extend_from_slice(content),
        Content::Constructed(children) => children.iter().for_each(|child| write(child, out)),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// `id-data` (RFC 5652 §4), the content type of what S/MIME encrypts.
    const ID_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];

    /// `der` as BER the way NSS streams it: every constructed value of indefinite length, and
    /// octet strings, explicit or the implicit one of an `EncryptedContentInfo`, cut into chunks
    /// of 3 bytes.
    fn streamed(der: &[u8]) -> Vec<u8> {
        let mut rest = der;
        let tlv = read(&mut rest, 0, &mut 0).unwrap();
        let mut out = Vec::new();
        stream(&tlv, false, &mut out);
        out
    }

    fn stream(tlv: &Tlv<'_>, encrypted_content: bool, out: &mut Vec<u8>) {
        match &tlv.content {
            Content::Primitive(content)
                if tlv.tag == [OCTET_STRING] || encrypted_content && tlv.tag == [CONTEXT_0] =>
            {
                out.extend_from_slice(&[tlv.tag[0] | CONSTRUCTED, 0x80]);
                for chunk in content.chunks(3) {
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
                for (at, child) in children.iter().enumerate() {
                    let encrypted_content = tlv.tag == [SEQUENCE] && encrypted_content_next(&children[..at]);
                    stream(child, encrypted_content, out);
                }
                out.extend_from_slice(&[0, 0]);
            }
        }
    }

    fn value(tag: &[u8], content: &[u8]) -> Vec<u8> {
        [tag, &length_octets(content.len()), content].concat()
    }

    /// A DER value with others inside it, among them the content of an `EncryptedContentInfo` and
    /// its lookalike of another type, whose third value is explicitly tagged octet strings.
    fn der_tree() -> impl Strategy<Value = Vec<u8>> {
        const PRIMITIVE: &[&[u8]] = &[
            &[0x02],
            &[OCTET_STRING],
            &[OID],
            &[0x0c],
            &[CONTEXT_0],
            &[0x81],
            &[0x5f, 0x21],
            &[0x9f, 0x81, 0x01],
        ];
        const NESTING: &[&[u8]] = &[
            &[SEQUENCE],
            &[0x31],
            &[CONTEXT_0_CONSTRUCTED],
            &[0xa1],
            &[0x7f, 0x21],
            &[0xbf, 0x81, 0x01],
        ];
        let content = || prop::collection::vec(any::<u8>(), 0..300);
        let leaf =
            (prop::sample::select(PRIMITIVE), content()).prop_map(|(tag, content)| value(tag, &content));
        leaf.prop_recursive(8, 64, 4, move |inner| {
            let inside = || prop::collection::vec(inner.clone(), 0..4).prop_map(|values| values.concat());
            let encrypted = (inside(), content(), inside()).prop_map(|(algorithm, content, after)| {
                let info = [
                    value(&[OID], ID_DATA),
                    value(&[SEQUENCE], &algorithm),
                    value(&[CONTEXT_0], &content),
                ];
                value(&[SEQUENCE], &[info.concat(), after].concat())
            });
            let octets = content().prop_map(|octets| value(&[OCTET_STRING], &octets));
            let lookalike = (inside(), prop::collection::vec(octets, 0..3)).prop_map(|(second, octets)| {
                let third = value(&[CONTEXT_0_CONSTRUCTED], &octets.concat());
                value(
                    &[SEQUENCE],
                    &[value(&[OID], &[0x2a]), value(&[SEQUENCE], &second), third].concat(),
                )
            });
            prop_oneof![
                3 => (prop::sample::select(NESTING), inside()).prop_map(|(tag, inside)| value(tag, &inside)),
                1 => encrypted,
                1 => lookalike,
            ]
        })
    }

    /// Bytes up to 64 KiB, and repeated pieces of BER, which get further than those.
    fn hostile() -> impl Strategy<Value = Vec<u8>> {
        const PIECES: &[&[u8]] = &[
            &[SEQUENCE, 0x80],
            &[SEQUENCE, 0x03],
            &[CONTEXT_0_CONSTRUCTED, 0x80],
            &[OCTET_STRING_CONSTRUCTED, 0x80],
            &[OCTET_STRING_CONSTRUCTED, 0x05],
            &[OCTET_STRING, 0x01, 0x07],
            &[
                OID, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01, SEQUENCE, 0x00,
            ],
            &[0x00, 0x00],
            &[0xbf, 0xff],
            &[OCTET_STRING, 0x88, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            &[SEQUENCE, 0x89, 0x01, 0, 0, 0, 0, 0, 0, 0, 0],
            &[SEQUENCE, 0xff],
        ];
        let piece = prop_oneof![
            4 => prop::sample::select(PIECES).prop_map(<[u8]>::to_vec),
            1 => (prop::sample::select(PIECES), 1..8192usize).prop_map(|(piece, times)| piece.repeat(times)),
            1 => prop::collection::vec(any::<u8>(), 0..16),
        ];
        let pieces = prop::collection::vec(piece, 0..64).prop_map(|pieces| {
            let mut ber = pieces.concat();
            ber.truncate(64 * 1024);
            ber
        });
        prop_oneof![
            8 => pieces,
            1 => prop::collection::vec(any::<u8>(), 0..=64 * 1024),
        ]
    }

    proptest! {
        #[test]
        fn prop_to_der_never_panics(ber in hostile()) {
            to_der(&ber).ok();
        }

        #[test]
        fn prop_der_comes_back_unchanged(der in der_tree()) {
            prop_assert_eq!(to_der(&der).unwrap(), der);
        }

        #[test]
        fn prop_a_streamed_tree_becomes_its_der(der in der_tree()) {
            prop_assert_eq!(to_der(&streamed(&der)).unwrap(), der);
        }
    }

    #[test]
    fn indefinite_lengths_and_chunked_strings_become_der() {
        let info = [
            &value(&[OID], ID_DATA)[..],
            &[0x30, 0x00],
            &[0x80, 0x04, 1, 2, 3, 4],
        ]
        .concat();
        let der = value(&[SEQUENCE], &info);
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
    fn a_hostile_flood_of_values_is_refused_but_a_flood_of_chunks_is_joined() {
        let flood = |tag: u8, value: &[u8]| {
            let values = std::iter::repeat_n(value, 100_000).flatten().copied();
            [vec![tag, 0x80], values.collect(), vec![0, 0]].concat()
        };
        let mut joined = vec![0x04, 0x83, 0x01, 0x86, 0xa0];
        joined.extend([7; 100_000]);
        assert_eq!(
            (
                to_der(&flood(SEQUENCE, &[0x04, 0x00])).is_err(),
                to_der(&flood(OCTET_STRING_CONSTRUCTED, &[0x04, 0x01, 7])).unwrap()
            ),
            (true, joined)
        );
    }

    #[test]
    fn truncated_input_is_refused() {
        assert!(to_der(&[0x30, 0x05, 0x02, 0x01]).is_err());
    }
}
