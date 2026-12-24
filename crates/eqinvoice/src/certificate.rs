use jiff::Timestamp;
use x509_parser::asn1_rs::{Any, Oid, ToDer};
use x509_parser::prelude::{FromDer, X509Certificate, X509Name};

#[cfg(feature = "schema")]
use crate::shapes::Instant;

const RFC2253_KEYWORDS: &[(&str, &str)] = &[
    ("2.5.4.3", "CN"),
    ("2.5.4.6", "C"),
    ("2.5.4.7", "L"),
    ("2.5.4.8", "ST"),
    ("2.5.4.9", "STREET"),
    ("2.5.4.10", "O"),
    ("2.5.4.11", "OU"),
    ("0.9.2342.19200300.100.1.1", "UID"),
    ("0.9.2342.19200300.100.1.25", "DC"),
];
const RFC2253_ESCAPED: &str = ",=+<>#;\"\\";
const RFC2253_EDGES: [char; 2] = [' ', '\r'];
const RFC2253_NUL: &str = "\\00";
const UTF8_STRING: u8 = 0x0C;
const BMP_STRING: u8 = 0x1E;
const LATIN_STRINGS: [u8; 4] = [0x13, 0x14, 0x16, 0x1B];
const COMMON_NAME: &str = "2.5.4.3";
const SURNAME: &str = "2.5.4.4";
const SERIAL_NUMBER: &str = "2.5.4.5";
const ORGANIZATION: &str = "2.5.4.10";
const GIVEN_NAME: &str = "2.5.4.42";
const ORGANIZATION_IDENTIFIER: &str = "2.5.4.97";
const TAXPAYER_PREFIX: &str = "TINEC-";
const COMPANY_PREFIX: &str = "VATEC-";
const RUC_DIGITS: usize = 13;
const RUC_FIELDS: &[&str] = &[
    "1.3.6.1.4.1.37746.3.11",
    "1.3.6.1.4.1.37947.3.11",
    "1.3.6.1.4.1.18332.3.11",
    "1.3.6.1.4.1.37442.3.11",
    "1.3.6.1.4.1.43745.1.3.11",
    "1.3.6.1.4.1.55519.1.1.1.5.2.4",
    "1.3.6.1.4.1.47286.102.3.11",
    "1.3.6.1.4.1.52643.3.11",
    "1.3.6.1.4.1.57153.102.3.11",
    "1.3.6.1.4.1.59198.3.11",
    "1.3.6.1.4.1.59382.3.11",
    "1.3.6.1.4.1.34380.3.11",
    "1.3.6.1.4.1.61305.3.11",
    "1.3.6.1.4.1.56105.3.11",
];

/// A signature's certificate as a person reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureDetails {
    pub subject: String,
    pub issuer: String,
    pub serial: String,
    pub valid_from: Timestamp,
    pub valid_until: Timestamp,
    pub rucs: Vec<String>,
}

/// Whose a certificate is, from any authority of any country.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Signer {
    pub name: String,
    pub identification: Option<String>,
    pub organization: Option<String>,
    pub issuer: String,
    pub serial: String,
    #[cfg_attr(feature = "schema", schemars(with = "Instant"))]
    pub valid_from: Timestamp,
    #[cfg_attr(feature = "schema", schemars(with = "Instant"))]
    pub valid_until: Timestamp,
}

impl Signer {
    pub(crate) fn read(der: &[u8]) -> Option<Self> {
        let (_, certificate) = X509Certificate::from_der(der).ok()?;
        let first = |oid| texts(certificate.subject(), oid).into_iter().next();
        let person = || {
            let parts: Vec<_> = [GIVEN_NAME, SURNAME].into_iter().filter_map(first).collect();
            (!parts.is_empty()).then(|| parts.join(" "))
        };
        let organization = first(ORGANIZATION);
        let name = first(COMMON_NAME).or_else(person).or_else(|| organization.clone());
        Some(Self {
            name: name.unwrap_or_else(|| rfc2253(certificate.subject())),
            identification: first(SERIAL_NUMBER),
            organization,
            issuer: shown(certificate.issuer()),
            serial: certificate.tbs_certificate.serial.to_string(),
            valid_from: instant(certificate.validity().not_before.timestamp()),
            valid_until: instant(certificate.validity().not_after.timestamp()),
        })
    }
}

/// What signing needs to know of a certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Facts {
    pub details: SignatureDetails,
    pub issuer_name: String,
    pub signs: bool,
    pub commits: bool,
}

struct Attribute {
    oid: String,
    tag: u8,
    der: Vec<u8>,
    content: Vec<u8>,
}

/// A directory string's text, decoded as Java does; None for any other value.
fn text(tag: u8, content: &[u8]) -> Option<String> {
    match tag {
        UTF8_STRING => Some(String::from_utf8_lossy(content).into_owned()),
        BMP_STRING => {
            let units = content.chunks(2).map(|pair| match pair {
                [high, low] => u16::from_be_bytes([*high, *low]),
                _ => u16::MAX,
            });
            let decoded = char::decode_utf16(units);
            let shown = |held| match held {
                Ok('\u{FFFF}') | Err(_) => char::REPLACEMENT_CHARACTER,
                Ok(held) => held,
            };
            Some(decoded.map(shown).collect())
        }
        tag if LATIN_STRINGS.contains(&tag) => {
            Some(content.iter().map(|byte| char::from(*byte)).collect())
        }
        _ => None,
    }
}

fn attributes(name: &X509Name) -> Vec<Vec<Attribute>> {
    let read = |oid: &Oid, value: &Any| {
        let der = value.to_der_vec().unwrap_or_default();
        let tag = der.first().copied().unwrap_or_default();
        Attribute { oid: oid.to_id_string(), tag, der, content: value.data.to_vec() }
    };
    name.iter_rdn()
        .map(|relative| {
            relative.iter().map(|held| read(held.attr_type(), held.attr_value())).collect()
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn escaped(value: &str) -> String {
    let mut inner = String::new();
    for held in value.chars() {
        match held {
            '\0' => inner.push_str(RFC2253_NUL),
            held if RFC2253_ESCAPED.contains(held) => inner.extend(['\\', held]),
            held => inner.push(held),
        }
    }
    let lead = inner.len() - inner.trim_start_matches(RFC2253_EDGES).len();
    let trail = inner.trim_end_matches(RFC2253_EDGES).len();
    let mut out = String::new();
    for (at, held) in inner.char_indices() {
        if at < lead || at >= trail {
            out.push('\\');
        }
        out.push(held);
    }
    out
}

/// A name as Java writes it in RFC 2253, as the SRI reads it: keywords, else #DER in hex.
fn rfc2253(name: &X509Name) -> String {
    let written = |held: &Attribute| {
        let keyword = RFC2253_KEYWORDS.iter().find(|(oid, _)| *oid == held.oid);
        let plain = keyword.and_then(|_| text(held.tag, &held.content));
        let value = plain.map_or_else(|| format!("#{}", hex(&held.der)), |text| escaped(&text));
        format!("{}={value}", keyword.map_or(held.oid.as_str(), |(_, keyword)| keyword))
    };
    let relatives: Vec<_> = attributes(name)
        .iter()
        .rev()
        .map(|relative| relative.iter().map(written).collect::<Vec<_>>().join("+"))
        .collect();
    relatives.join(",")
}

fn texts(name: &X509Name, oid: &str) -> Vec<String> {
    attributes(name)
        .iter()
        .flatten()
        .filter(|held| held.oid == oid)
        .filter_map(|held| text(held.tag, &held.content))
        .collect()
}

fn shown(name: &X509Name) -> String {
    texts(name, COMMON_NAME).into_iter().next().unwrap_or_else(|| rfc2253(name))
}

/// The RUCs a certificate names: in its organizationIdentifier or its entity's own field.
fn rucs(certificate: &X509Certificate) -> Vec<String> {
    let identifiers = texts(certificate.subject(), ORGANIZATION_IDENTIFIER);
    let unprefixed = identifiers.iter().map(|held| {
        let held = held.strip_prefix(TAXPAYER_PREFIX).unwrap_or(held);
        held.strip_prefix(COMPANY_PREFIX).unwrap_or(held).to_owned()
    });
    let fields = certificate
        .extensions()
        .iter()
        .filter(|extension| RUC_FIELDS.contains(&extension.oid.to_id_string().as_str()))
        .filter_map(|extension| {
            let (_, value) = Any::from_der(extension.value).ok()?;
            text(*extension.value.first()?, value.data)
        });
    let mut found: Vec<String> = Vec::new();
    for ruc in unprefixed.chain(fields) {
        let ruc_like = ruc.len() == RUC_DIGITS && ruc.bytes().all(|digit| digit.is_ascii_digit());
        if ruc_like && !found.contains(&ruc) {
            found.push(ruc);
        }
    }
    found
}

fn instant(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).unwrap_or(Timestamp::MAX)
}

impl Facts {
    pub fn read(der: &[u8]) -> Option<Self> {
        let (_, certificate) = X509Certificate::from_der(der).ok()?;
        let validity = certificate.validity();
        let usage = certificate.key_usage().ok()?;
        Some(Self {
            details: SignatureDetails {
                subject: shown(certificate.subject()),
                issuer: shown(certificate.issuer()),
                serial: certificate.tbs_certificate.serial.to_string(),
                valid_from: instant(validity.not_before.timestamp()),
                valid_until: instant(validity.not_after.timestamp()),
                rucs: rucs(&certificate),
            },
            issuer_name: rfc2253(certificate.issuer()),
            signs: usage.as_ref().is_none_or(|usage| usage.value.digital_signature()),
            commits: usage.as_ref().is_none_or(|usage| usage.value.non_repudiation()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
        let size = u8::try_from(content.len()).unwrap();
        assert!(size < 0x80);
        [&[tag, size], content].concat()
    }

    fn attribute(oid: &[u8], tag: u8, content: &[u8]) -> Vec<u8> {
        tlv(0x30, &[tlv(0x06, oid), tlv(tag, content)].concat())
    }

    fn name(relatives: &[&[Vec<u8>]]) -> Vec<u8> {
        let written: Vec<_> = relatives.iter().map(|held| tlv(0x31, &held.concat())).collect();
        tlv(0x30, &written.concat())
    }

    const CN: &[u8] = &[0x55, 4, 3];
    const C: &[u8] = &[0x55, 4, 6];
    const L: &[u8] = &[0x55, 4, 7];
    const O: &[u8] = &[0x55, 4, 10];
    const OU: &[u8] = &[0x55, 4, 11];
    const ORG_ID: &[u8] = &[0x55, 4, 97];
    const UTF8: u8 = UTF8_STRING;
    const PRINTABLE: u8 = 0x13;

    /// What Java 17's X500Principal.getName() writes for each name.
    fn java_names() -> Vec<(Vec<u8>, &'static str)> {
        let common = |tag, content: &[u8]| name(&[&[attribute(CN, tag, content)]]);
        vec![
            (
                name(&[&[attribute(
                    O,
                    UTF8,
                    "ACME, S.A. + \"Hijos\" <x>; a=b #1 \\ fin".as_bytes(),
                )]]),
                r#"O=ACME\, S.A. \+ \"Hijos\" \<x\>\; a\=b \#1 \\ fin"#,
            ),
            (
                name(&[
                    &[attribute(CN, UTF8, b"  dos  ")],
                    &[attribute(OU, UTF8, b"   ")],
                    &[attribute(L, UTF8, b"a b")],
                ]),
                r"L=a b,OU=\ \ \ ,CN=\ \ dos\ \ ",
            ),
            (common(UTF8, b"#uno"), r"CN=\#uno"),
            (common(UTF8, b"a\0b"), r"CN=a\00b"),
            (common(UTF8, "CERTIFICACIÓN ÑANDÚ".as_bytes()), "CN=CERTIFICACIÓN ÑANDÚ"),
            (common(BMP_STRING, &[0, 0xC1, 0, 0x42]), "CN=ÁB"),
            (common(BMP_STRING, &[0, 0x61, 0]), "CN=a\u{FFFD}"),
            (common(PRINTABLE, b"a\xE9"), "CN=aé"),
            (common(0x1C, &[0, 0, 0, 0x41]), "CN=#1c0400000041"),
            (common(0x02, &[5]), "CN=#020105"),
            (
                name(&[
                    &[attribute(C, PRINTABLE, b"EC")],
                    &[attribute(ORG_ID, UTF8, b"VATEC-1790012345001")],
                    &[attribute(CN, UTF8, b"EMPRESA")],
                ]),
                "CN=EMPRESA,2.5.4.97=#0c1356415445432d31373930303132333435303031,C=EC",
            ),
            (
                name(&[
                    &[attribute(CN, UTF8, b"b"), attribute(OU, UTF8, b"a")],
                    &[attribute(C, PRINTABLE, b"EC")],
                ]),
                "C=EC,CN=b+OU=a",
            ),
        ]
    }

    #[test]
    fn a_name_is_written_as_java_writes_it() {
        for (der, written) in java_names() {
            let (_, name) = X509Name::from_der(&der).unwrap();
            assert_eq!(rfc2253(&name), written);
        }
    }
}
