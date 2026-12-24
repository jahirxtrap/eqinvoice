use std::borrow::Cow;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::Offset;

pub const INTEGER: u8 = 0x02;
pub const OCTET_STRING: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const GENERALIZED_TIME: u8 = 0x18;
pub const UTC_TIME: u8 = 0x17;
pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;
const BOOLEAN: u8 = 0x01;
const CONSTRUCTED: u8 = 0x20;
const LONG_FORM: u8 = 0x80;
const HIGH_TAG: u8 = 0x1F;
const END_OF_CONTENTS: [u8; 2] = [0, 0];
const MOST_DEPTH: usize = 32;
const GENERALIZED_DIGITS: usize = 14;
const UTC_DIGITS: usize = 12;
const UTC_PIVOT: i64 = 50;

/// The tag of a context-specific element that holds others.
pub const fn context(number: u8) -> u8 {
    0xA0 | number
}

/// The tag of a context-specific element that holds a value.
pub const fn implicit(number: u8) -> u8 {
    0x80 | number
}

/// An element of ASN.1, in DER or in BER.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Element<'a> {
    pub tag: u8,
    pub raw: &'a [u8],
    pub content: &'a [u8],
}

fn read_at(input: &[u8], depth: usize) -> Option<(Element<'_>, &[u8])> {
    let (&tag, after_tag) = input.split_first()?;
    let (&length, body) = after_tag.split_first()?;
    if depth > MOST_DEPTH || tag & HIGH_TAG == HIGH_TAG {
        return None;
    }
    if length == LONG_FORM {
        if tag & CONSTRUCTED == 0 {
            return None;
        }
        let mut rest = body;
        while !rest.starts_with(&END_OF_CONTENTS) {
            rest = read_at(rest, depth + 1)?.1;
        }
        let content = &body[..body.len() - rest.len()];
        let rest = &rest[END_OF_CONTENTS.len()..];
        return Some((Element { tag, raw: &input[..input.len() - rest.len()], content }, rest));
    }
    let (length, body) = if length < LONG_FORM {
        (usize::from(length), body)
    } else {
        let (digits, body) = body.split_at_checked(usize::from(length & !LONG_FORM))?;
        let shifted = |total: usize, digit: &u8| {
            total.checked_mul(256).and_then(|total| total.checked_add(usize::from(*digit)))
        };
        (digits.iter().try_fold(0, shifted)?, body)
    };
    let (content, rest) = body.split_at_checked(length)?;
    Some((Element { tag, raw: &input[..input.len() - rest.len()], content }, rest))
}

impl<'a> Element<'a> {
    /// The first element of the bytes, whatever follows it.
    pub fn read(input: &'a [u8]) -> Option<Self> {
        read_at(input, 0).map(|(element, _)| element)
    }

    pub fn tagged(self, tag: u8) -> Option<Self> {
        (self.tag == tag).then_some(self)
    }

    /// The elements one holds, in order; None if any is broken.
    pub fn children(&self) -> Option<Vec<Self>> {
        let mut rest = self.content;
        let mut held = Vec::new();
        while !rest.is_empty() {
            let (child, after) = read_at(rest, 1)?;
            held.push(child);
            rest = after;
        }
        Some(held)
    }

    /// The bytes of an OCTET STRING, whole or in pieces.
    pub fn octets(&self) -> Option<Cow<'a, [u8]>> {
        if self.tag & CONSTRUCTED == 0 {
            return Some(Cow::Borrowed(self.content));
        }
        let mut joined = Vec::new();
        for piece in self.children()? {
            joined.extend_from_slice(piece.tagged(OCTET_STRING)?.content);
        }
        Some(Cow::Owned(joined))
    }

    pub fn is_oid(&self, oid: &[u8]) -> bool {
        self.tag == OID && self.content == oid
    }

    /// An instant written as a GeneralizedTime or a UTCTime, always in UTC.
    pub fn instant(&self) -> Option<Timestamp> {
        let text = str::from_utf8(self.content).ok()?.strip_suffix('Z')?;
        let whole = text.split_once('.').map_or(text, |(whole, _)| whole);
        let digits = match self.tag {
            GENERALIZED_TIME => GENERALIZED_DIGITS,
            UTC_TIME => UTC_DIGITS,
            _ => return None,
        };
        if whole.len() != digits || !whole.bytes().all(|digit| digit.is_ascii_digit()) {
            return None;
        }
        let (year, rest) = whole.split_at(digits - 10);
        let year: i64 = year.parse().ok()?;
        let year = match self.tag {
            UTC_TIME if year < UTC_PIVOT => year + 2000,
            UTC_TIME => year + 1900,
            _ => year,
        };
        let at = |from: usize| rest[from..from + 2].parse::<i8>().ok();
        let moment =
            DateTime::new(i16::try_from(year).ok()?, at(0)?, at(2)?, at(4)?, at(6)?, at(8)?, 0);
        Offset::UTC.to_timestamp(moment.ok()?).ok()
    }
}

/// An element in DER holding the parts one after another.
pub fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let length: usize = parts.iter().map(|part| part.len()).sum();
    let mut written = vec![tag];
    match u8::try_from(length) {
        Ok(short) if short < LONG_FORM => written.push(short),
        _ => {
            let digits = length.to_be_bytes();
            let digits = &digits[digits.iter().take_while(|digit| **digit == 0).count()..];
            written.push(LONG_FORM | digits.len() as u8);
            written.extend_from_slice(digits);
        }
    }
    written.extend(parts.iter().flat_map(|part| part.iter()));
    written
}

pub fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    der(SEQUENCE, parts)
}

/// A SET OF, whose elements DER puts in the order of their bytes.
pub fn set_of(tag: u8, mut parts: Vec<Vec<u8>>) -> Vec<u8> {
    parts.sort();
    der(tag, &parts.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

pub fn oid(oid: &[u8]) -> Vec<u8> {
    der(OID, &[oid])
}

/// A number not below zero, from its bytes.
pub fn integer(digits: &[u8]) -> Vec<u8> {
    let zeros = digits.iter().take_while(|digit| **digit == 0).count();
    let digits = &digits[zeros..];
    match digits.first() {
        Some(first) if *first < LONG_FORM => der(INTEGER, &[digits]),
        _ => der(INTEGER, &[&[0], digits]),
    }
}

pub fn yes() -> Vec<u8> {
    der(BOOLEAN, &[&[0xFF]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        for length in [0, 1, 127, 128, 255, 256, 70_000] {
            let content = vec![7; length];
            let written = der(OCTET_STRING, &[&content]);
            let read = Element::read(&written).unwrap();
            assert_eq!((read.tag, read.content, read.raw), (OCTET_STRING, &*content, &*written));
        }
        assert_eq!(integer(&[0, 0, 5]), [INTEGER, 1, 5]);
        assert_eq!(integer(&[0x80]), [INTEGER, 2, 0, 0x80]);
        assert_eq!(integer(&[]), [INTEGER, 1, 0]);
    }

    #[test]
    fn an_element_of_no_stated_length_ends_where_it_says() {
        let pieces = [0x24, 0x80, 4, 1, 0xAA, 4, 2, 0xBB, 0xCC, 0, 0, 9, 9];
        let read = Element::read(&pieces).unwrap();
        assert_eq!(read.raw.len(), pieces.len() - 2);
        assert_eq!(&*read.octets().unwrap(), [0xAA, 0xBB, 0xCC]);
    }

    #[test]
    fn broken_bytes_read_as_nothing() {
        let endless = [0x30, 0x80].repeat(100_000);
        let broken: [&[u8]; 7] = [
            &[],
            &[0x30],
            &[0x30, 5, 1],
            &[0x04, 0x80, 0, 0],
            &[0x30, 0x89, 255, 255, 255, 255, 255, 255, 255, 255, 255],
            &[0x1F, 0x81, 1, 0],
            &endless,
        ];
        for bytes in broken {
            assert_eq!(Element::read(bytes), None);
        }
    }

    #[test]
    fn an_instant_reads_in_utc() {
        let read = |tag, text: &[u8]| Element::read(&der(tag, &[text])).unwrap().instant();
        let expected = "2026-12-23T19:45:10Z".parse().ok();
        assert_eq!(read(GENERALIZED_TIME, b"20261223194510Z"), expected);
        assert_eq!(read(GENERALIZED_TIME, b"20261223194510.123Z"), expected);
        assert_eq!(read(UTC_TIME, b"261223194510Z"), expected);
        for broken in ["20261323194510Z", "20261223194510", "2026122319451ñZ", "Z"] {
            assert_eq!(read(GENERALIZED_TIME, broken.as_bytes()), None);
        }
    }
}
