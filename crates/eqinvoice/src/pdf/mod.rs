mod asn1;
mod changes;
mod cms;
mod fields;
mod keys;
mod page;
mod place;
mod revision;
mod stamp;
mod timestamp;
mod verify;

pub use crate::certificate::{Identification, IdentificationKind, Signer};
pub use place::{Placement, SignatureRequest};
pub use stamp::{StampWords, stamp_languages, stamp_words};
pub use timestamp::TimestampAuthority;
pub use verify::{Authority, Integrity, LaterChange, PdfSignature, Timestamped, verify};

use jiff::ZonedDateTime;
use lopdf::{Document, Object, dictionary, text_string};
use serde::{Deserialize, Serialize};

use crate::credential::{Credential, Identity};
use crate::errors::{Error, Result, unsignable};
use keys::Hash;
use page::Page;
use place::Place;
use revision::{Gap, Opened, Update, open, reserved};
use stamp::{Room, Said, Stamp};

const MARK: &[u8] = b"\n%EQinvoice preview ";
const SHOWN_INSTANT: &str = "%F %T %:z";
const PDF_INSTANT: &str = "D:%Y%m%d%H%M%S";
const PRINTED: i64 = 4;
const PRINTED_AND_LOCKED: i64 = 132;
/// The room of a signature besides its certificates, and of a timestamp with its own.
const SIGNATURE_ROOM: usize = 2048;
const TIMESTAMP_ROOM: usize = 16 * 1024;

/// How a document will look once signed, to be approved: a PDF nobody has signed yet.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfPreview {
    pub document: Vec<u8>,
    pub signer: Signer,
    pub placement: Option<Placement>,
    pub pages: u64,
    pub field: String,
    pub open_fields: Vec<String>,
    pub signatures: u64,
}

/// What a preview was made of, kept inside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Mark {
    version: String,
    length: usize,
    certificate: String,
    at: ZonedDateTime,
    request: SignatureRequest,
}

fn fingerprint(identity: &Identity) -> String {
    Hash::Sha256.of(&[&identity.certificate]).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn signer(identity: &Identity) -> Result<Signer> {
    Signer::read(&identity.certificate)
        .ok_or_else(|| unsignable("the signature's certificate does not read"))
}

/// Everything a signature or its preview puts on a document.
struct Drawn {
    opened_fields: Vec<String>,
    signatures: u64,
    pages: u64,
    place: Place,
    stamp: Option<Stamp>,
}

fn drawn(
    opened: &Opened,
    request: &SignatureRequest,
    signer: &Signer,
    at: &ZonedDateTime,
    preview: bool,
) -> Result<Drawn> {
    let words = request.stamp_words()?;
    let at = at.strftime(SHOWN_INSTANT).to_string();
    let said = Said {
        words: &words,
        name: &signer.name,
        issuer: &signer.issuer,
        at: &at,
        reason: request.reason.as_deref(),
        location: request.location.as_deref(),
    };
    let draw = |room: Room| Stamp::new(&said, room, request.font.as_deref(), preview);
    let (place, stamp) = Place::of(opened, request, &draw)?;
    Ok(Drawn {
        opened_fields: opened.open_fields(),
        signatures: opened.fields.signed().count() as u64,
        pages: opened.document.get_pages().len() as u64,
        place,
        stamp,
    })
}

/// The stamp's form added to the update, for the page to place it.
fn appearance(update: &mut Update, stamp: &Stamp, page: &Page) -> Result<Object> {
    let (objects, form) = stamp.form(page.upright(), update.last_number())?;
    update.take(objects);
    Ok(dictionary! { "N" => form }.into())
}

fn reals(rectangle: [f64; 4]) -> Object {
    let rounded = |corner: f64| Object::Real((corner * 1000.0).round() / 1000.0);
    rectangle.map(rounded).to_vec().into()
}

fn previewed(
    original: &[u8],
    mark: &Mark,
    signer: &Signer,
    password: Option<&str>,
) -> Result<PdfPreview> {
    let request = &mark.request;
    let opened = Opened::read(original, password, request.field.as_deref())?;
    if find_mark(original).is_some() {
        return Err(unsignable(
            "the PDF is itself a preview: approve it, or start from the original",
        ));
    }
    let drawn = drawn(&opened, request, signer, &mark.at, true)?;
    let mark = serde_json::to_vec(mark).map_err(|broken| unsignable(broken.to_string()))?;
    let bytes = [original, MARK, &mark, b"\n"].concat();
    let mut update = Update::after(bytes, opened.document)?;
    update.catalog()?;
    if let (Some(stamp), Some(area)) = (&drawn.stamp, &drawn.place.area) {
        let page = &drawn.place.page;
        let appearance = appearance(&mut update, stamp, page)?;
        let annotation = update.add(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Stamp",
            "Rect" => reals(page.rectangle(area)),
            "F" => PRINTED,
            "P" => page.id,
            "AP" => appearance,
        });
        update.annotate(page.id, annotation)?;
    }
    Ok(PdfPreview {
        document: update.written(&mark)?,
        signer: signer.clone(),
        placement: drawn.place.shown(),
        pages: drawn.pages,
        field: drawn.place.name,
        open_fields: drawn.opened_fields,
        signatures: drawn.signatures,
    })
}

/// How a PDF will look once signed, and where the stamp goes; it signs nothing.
pub fn preview(
    document: &[u8],
    request: &SignatureRequest,
    credential: &Credential,
    at: &ZonedDateTime,
    password: Option<&str>,
) -> Result<PdfPreview> {
    let identity = credential.for_documents(at.timestamp())?;
    let mark = Mark {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        length: document.len(),
        certificate: fingerprint(identity),
        at: at.clone(),
        request: request.clone(),
    };
    previewed(document, &mark, &signer(identity)?, password)
}

fn find_mark(bytes: &[u8]) -> Option<(usize, Mark)> {
    let start = bytes.windows(MARK.len()).rposition(|held| held == MARK)?;
    let written = bytes[start + MARK.len()..].split(|byte| *byte == b'\n').next()?;
    let mark: Mark = serde_json::from_slice(written).ok()?;
    (mark.length == start).then_some((start, mark))
}

/// Whether a PDF is a preview of one to sign.
pub fn is_preview(document: &[u8]) -> bool {
    find_mark(document).is_some()
}

/// Whether two encrypted files, whose bytes are never twice the same, hold the same objects.
fn same_once_opened(one: &[u8], other: &[u8], password: Option<&str>) -> Result<bool> {
    let (one, other) = (open(one, password)?, open(other, password)?);
    let kept = |document: &Document| document.trailer.get(b"Root").ok().cloned();
    Ok(one.was_encrypted()
        && other.xref_recovery.is_none()
        && kept(&one) == kept(&other)
        && one.objects == other.objects)
}

/// The original of a preview signed as the preview shows, once it proves to be that preview.
pub fn sign_preview(
    preview: &[u8],
    credential: &Credential,
    at: &ZonedDateTime,
    password: Option<&str>,
    timestamps: Option<&TimestampAuthority>,
) -> Result<Vec<u8>> {
    let (length, mark) = find_mark(preview).ok_or_else(|| {
        unsignable("the PDF is not a preview: make one, and sign it once approved")
    })?;
    let identity = credential.for_documents(at.timestamp())?;
    if mark.certificate != fingerprint(identity) {
        return Err(unsignable("the preview is of another signature: make it again with this one"));
    }
    if mark.version != env!("CARGO_PKG_VERSION") {
        return Err(unsignable("the preview is of another version of EQinvoice: make it again"));
    }
    let original = &preview[..length];
    let made = previewed(original, &mark, &signer(identity)?, password)?.document;
    if made != preview && !same_once_opened(&made, preview, password)? {
        return Err(unsignable("the preview was changed after it was made: make it again"));
    }
    signed(original, &mark.request, identity, at, password, timestamps)
}

/// A PDF signed with a PAdES signature, its own bytes and earlier signatures untouched.
pub fn sign(
    document: &[u8],
    request: &SignatureRequest,
    credential: &Credential,
    at: &ZonedDateTime,
    password: Option<&str>,
    timestamps: Option<&TimestampAuthority>,
) -> Result<Vec<u8>> {
    let identity = credential.for_documents(at.timestamp())?;
    signed(document, request, identity, at, password, timestamps)
}

fn signed(
    original: &[u8],
    request: &SignatureRequest,
    identity: &Identity,
    at: &ZonedDateTime,
    password: Option<&str>,
    timestamps: Option<&TimestampAuthority>,
) -> Result<Vec<u8>> {
    let signer = signer(identity)?;
    let opened = Opened::read(original, password, request.field.as_deref())?;
    let drawn = drawn(&opened, request, &signer, at, false)?;
    let place = &drawn.place;
    let certificates = [&identity.certificate].into_iter().chain(&identity.issuers);
    let room = SIGNATURE_ROOM
        + certificates.map(Vec::len).sum::<usize>()
        + timestamps.map_or(0, |_| TIMESTAMP_ROOM);
    let offset = at.strftime("%:z").to_string().replace(':', "'");
    let when = format!("{}{offset}'", at.strftime(PDF_INSTANT));
    let mut value = reserved(room);
    value.set("M", Object::string_literal(when.clone()));
    value.set("Name", text_string(&signer.name));
    for (key, said) in [("Reason", &request.reason), ("Location", &request.location)] {
        if let Some(said) = said.as_deref().filter(|said| !said.trim().is_empty()) {
            value.set(key, text_string(said));
        }
    }
    let mut update = Update::after(original.to_vec(), opened.document)?;
    let value = update.add(value);
    let appearance = match &drawn.stamp {
        Some(stamp) => Some(appearance(&mut update, stamp, &place.page)?),
        None => None,
    };
    match place.field {
        Some((field, widget)) => {
            update.edited(field)?.set("V", value);
            let widget = update.edited(widget)?;
            let flags = widget.get(b"F").and_then(Object::as_i64).unwrap_or_default();
            widget.set("F", flags | PRINTED_AND_LOCKED);
            if let Some(appearance) = appearance {
                widget.set("AP", appearance);
            }
            update.enroll(None)?;
        }
        None => {
            let rectangle = place.area.map_or([0.0; 4], |area| place.page.rectangle(&area));
            let mut field = dictionary! {
                "Type" => "Annot",
                "Subtype" => "Widget",
                "FT" => "Sig",
                "T" => text_string(&place.name),
                "TU" => text_string(&format!("{} {}", request.stamp_words()?.signed_by, signer.name)),
                "V" => value,
                "F" => PRINTED_AND_LOCKED,
                "Rect" => reals(rectangle),
                "P" => place.page.id,
            };
            if let Some(appearance) = appearance {
                field.set("AP", appearance);
            }
            let field = update.add(field);
            update.annotate(place.page.id, field)?;
            update.enroll(Some(field))?;
        }
    }
    update.drop_usage_rights()?;
    let mut file = update.written(when.as_bytes())?;
    let gap = Gap::open(&mut file, original.len(), room)?;
    let digest = identity.scheme().hash().of(&gap.covered(&file));
    let signature = cms::detached(identity, &digest, |signature| {
        timestamps.map(|authority| authority.stamp(signature)).transpose()
    })?;
    gap.fill(&mut file, &signature)?;
    checked(original, &file, &place.name, password)?;
    Ok(file)
}

/// The signed file, handed over only if its signature holds and no earlier one was touched.
fn checked(original: &[u8], file: &[u8], name: &str, password: Option<&str>) -> Result<()> {
    let failed =
        |reason: &str| Error::PdfRefused(format!("the signed PDF did not check: {reason}"));
    let now = verify(file, password, &[])?;
    let own =
        now.iter().find(|held| held.field == name).ok_or_else(|| failed("it is not there"))?;
    if own.integrity != Integrity::Intact || !own.covers_document {
        return Err(failed(own.detail.as_deref().unwrap_or("it does not cover the document")));
    }
    for earlier in verify(original, password, &[])? {
        let kept = now.iter().find(|held| held.field == earlier.field).is_some_and(|kept| {
            let expected = |change: &LaterChange| {
                *change == LaterChange::Signatures || earlier.later_changes.contains(change)
            };
            kept.integrity == earlier.integrity && kept.later_changes.iter().all(expected)
        });
        if !kept {
            return Err(failed("an earlier signature would be voided"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
