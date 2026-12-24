use std::borrow::Cow;
use std::collections::HashSet;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::Offset;
use lopdf::{Dictionary, Document, Object, ObjectId};
use x509_parser::extensions::ParsedExtension;
use x509_parser::pem::Pem;
use x509_parser::prelude::{FromDer, X509Certificate};
use x509_parser::time::ASN1Time;

use super::asn1::Element;
use super::changes::since;
use super::cms::{Fault, Signed, broken, unknown};
use super::fields::{Fields, SignatureField, made_of, text};
use super::keys::{Algorithm, Check, Hash, WEAK};
use super::revision::open;
use super::timestamp::{Token, read_token};
use crate::certificate::Signer;
use crate::codes::codes;
use crate::errors::{Result, unsignable};
#[cfg(feature = "schema")]
use crate::shapes::Instant;

const DETACHED: [&[u8]; 2] = [b"ETSI.CAdES.detached", b"adbe.pkcs7.detached"];
const DIGESTED: &[u8] = b"adbe.pkcs7.sha1";
const TIMESTAMPED: &[u8] = b"ETSI.RFC3161";
const MOST_AUTHORITIES: usize = 64;
const MOST_SIGNATURES: usize = 100;
const PDF_DATE_DIGITS: usize = 14;

codes! {
    /// Whether what a signature covers is what its signer signed.
    Integrity {
        Intact = "intact",
        Altered = "altered",
        Unsupported = "unsupported",
    }
}

codes! {
    /// What is known of who vouches for a certificate.
    Authority {
        Trusted = "trusted",
        Unknown = "unknown",
        SelfSigned = "self_signed",
    }
}

codes! {
    /// What a document had added or changed after a signature.
    LaterChange {
        Signatures = "signatures",
        FormFields = "form_fields",
        Annotations = "annotations",
        Tags = "tags",
        Content = "content",
    }
}

/// When an authority of timestamps says a signature already existed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Timestamped {
    #[cfg_attr(feature = "schema", schemars(with = "Instant"))]
    pub at: Timestamp,
    pub signer: Signer,
    pub authority: Authority,
}

/// One signature of a PDF: whose it is, when, and whether the document is still what they signed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PdfSignature {
    pub field: String,
    pub integrity: Integrity,
    /// Why it is not intact, or what weakens it.
    pub detail: Option<String>,
    pub signer: Option<Signer>,
    pub authority: Authority,
    /// Whether its certificate was in force when a trusted timestamp proves, or else is today.
    pub in_force: bool,
    /// When its signer's own clock says it was signed.
    #[cfg_attr(feature = "schema", schemars(with = "Option<Instant>"))]
    pub signed_at: Option<Timestamp>,
    pub timestamp: Option<Timestamped>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub algorithm: Option<String>,
    /// Whether nothing was added to the file after it.
    pub covers_document: bool,
    /// What shows differently since; empty for additions that show nothing.
    pub later_changes: Vec<LaterChange>,
}

type Judged<T> = std::result::Result<T, Fault>;

/// The certificates a caller's files hold, in PEM or in DER.
fn authorities(files: &[Vec<u8>]) -> Result<Vec<Vec<u8>>> {
    let mut held = Vec::new();
    for file in files {
        let pems: Vec<_> = Pem::iter_from_buffer(file)
            .filter_map(|pem| pem.ok().filter(|pem| pem.label == "CERTIFICATE"))
            .map(|pem| pem.contents)
            .collect();
        let found = if pems.is_empty() { vec![file.clone()] } else { pems };
        for der in found {
            let (rest, _) = X509Certificate::from_der(&der)
                .map_err(|_| unsignable("an authority's file holds no certificate"))?;
            let whole = der.len() - rest.len();
            held.push(der[..whole].to_vec());
        }
    }
    Ok(held)
}

/// Whether one certificate is signed by another that may sign others that day.
fn issued(certificate: &X509Certificate, by: &X509Certificate, below: u32, at: Timestamp) -> bool {
    let may = match by.basic_constraints() {
        Ok(Some(held)) => {
            held.value.ca && held.value.path_len_constraint.is_none_or(|most| below <= most)
        }
        Ok(None) => by.subject().as_raw() == by.issuer().as_raw(),
        Err(_) => false,
    };
    let usage =
        by.key_usage().is_ok_and(|usage| usage.is_none_or(|usage| usage.value.key_cert_sign()));
    let understood = !by.iter_extensions().any(|held| {
        let rule = held.parsed_extension();
        held.critical && (rule.unsupported() || matches!(rule, ParsedExtension::NameConstraints(_)))
    });
    let in_force =
        ASN1Time::from_timestamp(at.as_second()).is_ok_and(|at| by.validity().is_valid_at(at));
    may && usage
        && understood
        && in_force
        && certificate.issuer().as_raw() == by.subject().as_raw()
        && is_signed_by(certificate, by)
}

fn is_signed_by(certificate: &X509Certificate, by: &X509Certificate) -> bool {
    let outer = Element::read(certificate.as_raw()).and_then(|held| held.children());
    let Some([message, algorithm, signature]) = outer.as_deref() else { return false };
    let Some(algorithm) = Algorithm::read(*algorithm) else { return false };
    let Some((_, signature)) = signature.content.split_first() else { return false };
    Check::of(by.public_key(), &algorithm, None).is_some_and(|check| {
        check.hash != Hash::Sha1 && check.passes(by.public_key(), message.raw, signature)
    })
}

/// Who vouches for a certificate, going up from it through those that came along.
fn vouched(certificate: &[u8], along: &[&[u8]], trusted: &[Vec<u8>], at: Timestamp) -> Authority {
    let is_trusted = |der: &[u8]| trusted.iter().any(|held| held == der);
    let parsed = |der| X509Certificate::from_der(der).ok().map(|(_, held)| held);
    let Some(own) = parsed(certificate) else { return Authority::Unknown };
    let mut seen: HashSet<&[u8]> = HashSet::from([certificate]);
    let mut left = vec![(certificate, 0)];
    while let Some((der, below)) = left.pop() {
        if is_trusted(der) {
            return Authority::Trusted;
        }
        let Some(held) = parsed(der) else { continue };
        let known = trusted.iter().map(Vec::as_slice).chain(along.iter().copied());
        for candidate in known.take(trusted.len() + MOST_AUTHORITIES) {
            if !seen.contains(candidate)
                && parsed(candidate).is_some_and(|by| issued(&held, &by, below, at))
            {
                seen.insert(candidate);
                left.push((candidate, below + 1));
            }
        }
    }
    match own.subject().as_raw() == own.issuer().as_raw() && is_signed_by(&own, &own) {
        true => Authority::SelfSigned,
        false => Authority::Unknown,
    }
}

fn hexadecimal(written: &[u8]) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = written
        .iter()
        .filter(|byte| !byte.is_ascii_whitespace())
        .map(|byte| char::from(*byte).to_digit(16).map(|digit| digit as u8))
        .collect();
    let paired = |pair: &[u8]| pair[0] << 4 | pair.get(1).copied().unwrap_or_default();
    Some(digits?.chunks(2).map(paired).collect())
}

/// What a signature covers: everything around it, up to the end of its revision.
struct Covered<'a> {
    parts: [&'a [u8]; 2],
    end: usize,
}

/// The whole of a revision but the signature itself, and nothing less.
fn covered<'a>(bytes: &'a [u8], document: &Document, held: &Dictionary) -> Judged<Covered<'a>> {
    let ranges = held.get_deref(b"ByteRange", document).and_then(Object::as_array);
    let ranges: Vec<usize> = ranges
        .map_err(|_| broken("it does not say what it covers"))?
        .iter()
        .filter_map(|number| usize::try_from(number.as_i64().ok()?).ok())
        .collect();
    let [0, before, after, rest] = ranges[..] else {
        return Err(broken("it does not cover the document from its start"));
    };
    let outside = || broken("what it covers is not in the document: part of it is missing");
    let end = after.checked_add(rest).filter(|end| *end <= bytes.len()).ok_or_else(outside)?;
    let gap = bytes.get(before..after).ok_or_else(outside)?;
    let written = gap.strip_prefix(b"<").and_then(|gap| gap.strip_suffix(b">"));
    let contents = held.get_deref(b"Contents", document).and_then(Object::as_str);
    match (written.and_then(hexadecimal), contents) {
        (Some(written), Ok(contents)) if written == contents => {
            Ok(Covered { parts: [&bytes[..before], &bytes[after..end]], end })
        }
        _ => Err(broken("it leaves out more of the document than the signature itself")),
    }
}

/// A date as PDF writes it: D:YYYYMMDDHHmmSS and its offset.
fn dated(text: &str) -> Option<Timestamp> {
    let text = text.trim().strip_prefix("D:").unwrap_or(text.trim());
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    let rest = &text[digits.len()..];
    if digits.len() < 4 || digits.len() > PDF_DATE_DIGITS {
        return None;
    }
    let part = |at: usize, unsaid: i8| match digits.get(at..at + 2) {
        Some(held) => held.parse().ok(),
        None => Some(unsaid),
    };
    let moment = DateTime::new(
        digits[..4].parse().ok()?,
        part(4, 1)?,
        part(6, 1)?,
        part(8, 0)?,
        part(10, 0)?,
        part(12, 0)?,
        0,
    );
    let sign = match rest.chars().next() {
        Some('+') => 1,
        Some('-') => -1,
        _ => 0,
    };
    let apart: Vec<i32> = rest
        .split(|held: char| !held.is_ascii_digit())
        .filter_map(|held| held.parse().ok())
        .collect();
    let minutes = apart.first().unwrap_or(&0) * 60 + apart.get(1).unwrap_or(&0);
    let offset = Offset::from_seconds(sign * minutes.clamp(0, 24 * 60) * 60).ok()?;
    offset.to_timestamp(moment.ok()?).ok()
}

/// What the bytes of one signature say, before the document's later changes.
struct Reading<'a> {
    algorithm: String,
    certificate: &'a [u8],
    along: Vec<&'a [u8]>,
    signed_at: Option<Timestamp>,
    token: Option<Token<'a>>,
    /// What weakens it, though it holds.
    notes: Vec<String>,
}

const WEAK_DIGEST: &str = "its digest, SHA-1, is no longer safe";

/// Whether a certificate was in force, and why that is not proven or not so.
fn standing(
    signer: &Signer,
    proven: Option<Timestamp>,
    claimed: Option<Timestamp>,
    now: Timestamp,
) -> (bool, Option<&'static str>) {
    let within = |at: Timestamp| (signer.valid_from..=signer.valid_until).contains(&at);
    match (proven, claimed) {
        (Some(at), _) if within(at) => (true, None),
        (Some(_), _) => (false, Some("its certificate was not in force when it was signed")),
        (None, _) if within(now) => (true, None),
        (None, Some(at)) if within(at) => (
            false,
            Some("its certificate has expired, and only its signer's clock says it signed before"),
        ),
        (None, _) => (false, Some("its certificate is not in force")),
    }
}

fn reading<'a>(kind: &[u8], contents: &'a [u8], covered: &[&[u8]]) -> Judged<Reading<'a>> {
    let unreadable = || unknown("the signature does not read");
    if kind == TIMESTAMPED {
        let token = read_token(contents, covered)?;
        return Ok(Reading {
            algorithm: token.algorithm.clone(),
            certificate: token.certificate,
            along: token.certificates.clone(),
            signed_at: Some(token.at),
            notes: token.weak.then(|| WEAK_DIGEST.to_owned()).into_iter().collect(),
            token: Some(token),
        });
    }
    let signed = Signed::read(contents).ok_or_else(unreadable)?;
    let algorithm = if DETACHED.contains(&kind) {
        signed.verify(covered)?
    } else if kind == DIGESTED {
        let digest: Cow<[u8]> = signed.content.clone().ok_or_else(unreadable)?;
        if *digest != Hash::Sha1.of(covered) {
            return Err(broken("the document is not the one that was signed"));
        }
        signed.verify(&[&digest])?
    } else {
        return Err(unknown("it is made in a format this does not check"));
    };
    let weak = kind == DIGESTED || algorithm.contains(WEAK);
    let mut notes: Vec<String> = weak.then(|| WEAK_DIGEST.to_owned()).into_iter().collect();
    let token =
        signed.timestamp().and_then(|token| match read_token(token, &[signed.signature()]) {
            Ok(token) if token.weak => {
                notes.push(format!("its timestamp is not counted: {WEAK_DIGEST}"));
                None
            }
            Ok(token) => Some(token),
            Err(Fault::Broken(reason) | Fault::Unknown(reason)) => {
                notes.push(format!("its timestamp is not counted: {reason}"));
                None
            }
        });
    Ok(Reading {
        algorithm,
        certificate: signed.certificate().ok_or_else(unreadable)?,
        along: signed.certificates.clone(),
        signed_at: signed.signing_time(),
        token,
        notes,
    })
}

struct Judge<'a> {
    bytes: &'a [u8],
    document: &'a Document,
    password: Option<&'a str>,
    trusted: Vec<Vec<u8>>,
}

/// The document as a signer had it, with the signature it holds in the same field.
struct Revision<'a> {
    covered: Covered<'a>,
    then: Cow<'a, Document>,
    signature: Dictionary,
    /// The objects its field was made of.
    taken: HashSet<ObjectId>,
}

/// Where the revision of a signature that holds ends, and the objects its field was made of.
type Held = (usize, HashSet<ObjectId>);

/// When its signer wrote it was signed, why and where.
fn told(document: &Document, held: &Dictionary) -> [Option<String>; 3] {
    [b"M".as_slice(), b"Reason", b"Location"].map(|key| text(document, held, key))
}

impl<'a> Judge<'a> {
    /// The revision a signature covers, which already had it there: one put elsewhere later is not.
    fn revision(&self, field: &SignatureField, held: &Dictionary) -> Judged<Revision<'a>> {
        let covered = covered(self.bytes, self.document, held)?;
        let whole = self.bytes[covered.end..].iter().all(u8::is_ascii_whitespace);
        let then = match whole {
            true => Cow::Borrowed(self.document),
            false => open(&self.bytes[..covered.end], self.password)
                .map(Cow::Owned)
                .map_err(|_| unknown("the revision it covers does not read"))?,
        };
        let same = |own: &Dictionary| {
            [b"ByteRange".as_slice(), b"Contents"].iter().all(|key| {
                let held = held.get_deref(key, self.document).ok();
                held.is_some() && own.get_deref(key, &then).ok() == held
            })
        };
        let own = Fields::read(&then).signatures.into_iter().find(|other| other.id == field.id);
        let own = own.and_then(|own| {
            let signature = own.signature.clone().filter(same)?;
            Some((signature, made_of(&then, &own)))
        });
        let (signature, taken) =
            own.ok_or_else(|| broken("it was not in this field when the document was signed"))?;
        Ok(Revision { covered, then, signature, taken })
    }

    /// What changed since a revision; a file that only reads once repaired is not taken as it says.
    fn later_changes(&self, end: usize, signed: &HashSet<ObjectId>) -> Vec<LaterChange> {
        match open(&self.bytes[..end], self.password) {
            Ok(then) if self.document.xref_recovery == then.xref_recovery => {
                since(&then, self.document, signed)
            }
            _ => vec![LaterChange::Content],
        }
    }

    /// A timestamp and its authority, trusted only with a certificate in force that very moment.
    fn stamped(&self, token: Token) -> Option<Timestamped> {
        let Token { at, certificate, certificates, .. } = token;
        let signer = Signer::read(certificate)?;
        let in_force = (signer.valid_from..=signer.valid_until).contains(&at);
        let authority = match vouched(certificate, &certificates, &self.trusted, at) {
            Authority::Trusted if !in_force => Authority::Unknown,
            authority => authority,
        };
        Some(Timestamped { at, signer, authority })
    }

    /// The signature on its own and, if it holds, where its revision ends and what its field was.
    fn judged(&self, field: &SignatureField, held: &Dictionary) -> (PdfSignature, Option<Held>) {
        let contents = held.get_deref(b"Contents", self.document).and_then(Object::as_str);
        let contents = contents.unwrap_or_default();
        let revision = self.revision(field, held);
        let judged = revision.as_ref().map_err(Clone::clone).and_then(|revision| {
            let Revision { covered, then, signature, taken } = revision;
            let kind = signature.get_deref(b"SubFilter", then).and_then(Object::as_name);
            let read = reading(kind.unwrap_or_default(), contents, &covered.parts)?;
            Ok(((covered.end, taken.clone()), read))
        });
        let [at, reason, location] = match &revision {
            Ok(revision) => told(&revision.then, &revision.signature),
            Err(_) => told(self.document, held),
        };
        let declared = at.as_deref().and_then(dated);
        let mut found = PdfSignature {
            field: field.name.clone(),
            integrity: Integrity::Intact,
            detail: None,
            signer: None,
            authority: Authority::Unknown,
            in_force: false,
            signed_at: declared,
            timestamp: None,
            reason,
            location,
            algorithm: None,
            covers_document: false,
            later_changes: Vec::new(),
        };
        let (kept, read) = match judged {
            Ok(judged) => judged,
            Err(fault) => {
                (found.integrity, found.detail) = match fault {
                    Fault::Broken(reason) => (Integrity::Altered, Some(reason)),
                    Fault::Unknown(reason) => (Integrity::Unsupported, Some(reason)),
                };
                let signed = Signed::read(contents);
                let own = signed.as_ref().and_then(Signed::certificate);
                found.signer = own.and_then(Signer::read);
                return (found, None);
            }
        };
        found.signed_at = read.signed_at.or(declared);
        let sound = read.token.as_ref().is_some_and(|token| !token.weak);
        found.timestamp = read.token.and_then(|token| self.stamped(token));
        let proves = |stamp: &&Timestamped| sound && stamp.authority == Authority::Trusted;
        let proven = found.timestamp.as_ref().filter(proves).map(|stamp| stamp.at);
        let now = Timestamp::now();
        found.algorithm = Some(read.algorithm);
        found.signer = Signer::read(read.certificate);
        found.authority =
            vouched(read.certificate, &read.along, &self.trusted, proven.unwrap_or(now));
        let mut notes = read.notes;
        if let Some(signer) = &found.signer {
            let (in_force, why) = standing(signer, proven, found.signed_at, now);
            found.in_force = in_force;
            notes.extend(why.map(str::to_owned));
        }
        found.detail = (!notes.is_empty()).then(|| notes.join("; "));
        found.covers_document = revision.is_ok_and(|held| matches!(held.then, Cow::Borrowed(_)));
        (found, Some(kept))
    }
}

/// Every signature of a PDF, in the order its form lists them, judged without asking anyone.
pub fn verify(
    document: &[u8],
    password: Option<&str>,
    trusted: &[Vec<u8>],
) -> Result<Vec<PdfSignature>> {
    let trusted = authorities(trusted)?;
    let held = open(document, password)?;
    let fields = Fields::read(&held);
    if fields.signed().count() > MOST_SIGNATURES {
        return Err(unsignable(format!("the PDF has more than {MOST_SIGNATURES} signatures")));
    }
    let judge = Judge { bytes: document, document: &held, password, trusted };
    let judged = |field: &SignatureField| Some(judge.judged(field, field.signature.as_ref()?));
    let mut found: Vec<_> = fields.signed().filter_map(judged).collect();
    let holding = found.iter().filter_map(|(_, held)| held.as_ref());
    let signed: HashSet<_> = holding.flat_map(|(_, taken)| taken).copied().collect();
    for (signature, held) in &mut found {
        if let Some((end, _)) = held.as_ref().filter(|_| !signature.covers_document) {
            signature.later_changes = judge.later_changes(*end, &signed);
        }
    }
    Ok(found.into_iter().map(|(signature, _)| signature).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_certificate_is_in_force_by_what_is_proven_and_not_by_what_its_signer_says() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        let signer = Signer {
            name: "Ana".into(),
            identifications: Vec::new(),
            subject_serial: None,
            organization: None,
            issuer: "Example CA".into(),
            serial: "1".into(),
            valid_from: at("2024-01-01T00:00:00Z"),
            valid_until: at("2026-01-01T00:00:00Z"),
        };
        let (during, after) = (at("2025-06-01T00:00:00Z"), at("2027-06-01T00:00:00Z"));
        let judged = |proven, claimed, now| standing(&signer, proven, claimed, now);
        assert_eq!(judged(None, Some(during), during), (true, None));
        assert_eq!(judged(Some(during), Some(after), after), (true, None));
        for (proven, claimed, why) in [
            (None, Some(during), "only its signer's clock"),
            (None, Some(after), "not in force"),
            (None, None, "not in force"),
            (Some(after), Some(during), "not in force when it was signed"),
        ] {
            let (in_force, said) = judged(proven, claimed, after);
            assert!(!in_force && said.unwrap().contains(why));
        }
    }

    #[test]
    fn a_pdf_date_reads_with_its_offset_or_in_utc() {
        for (text, instant) in [
            ("D:20261223194510-05'00'", "2026-12-24T00:45:10Z"),
            ("D:20261223194510-05'00", "2026-12-24T00:45:10Z"),
            ("D:20261223194510+05'30'", "2026-12-23T14:15:10Z"),
            ("D:20261223194510Z", "2026-12-23T19:45:10Z"),
            ("D:20261223", "2026-12-23T00:00:00Z"),
            ("2026", "2026-01-01T00:00:00Z"),
        ] {
            assert_eq!(dated(text), instant.parse().ok(), "{text}");
        }
        for text in ["", "D:", "D:20", "D:20261323", "D:2026122319451099", "ayer", "D:ñ"] {
            assert_eq!(dated(text), None, "{text}");
        }
    }
}
