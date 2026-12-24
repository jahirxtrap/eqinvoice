use std::fs;
use std::path::Path;

use lopdf::{Dictionary, ObjectId, Stream};

use super::fields::Fields;
use super::*;
use crate::credential::{read_credential, simulated_credential};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const AT: &str = "2026-12-24T10:20:30-05:00[-05:00]";

fn fixture(name: &str) -> Vec<u8> {
    fs::read(Path::new(FIXTURES).join("pdf").join(name)).unwrap()
}

fn agreement() -> Vec<u8> {
    fixture("agreement.pdf")
}

fn credential(name: &str) -> Credential {
    read_credential(&Path::new(FIXTURES).join(name), "fixture-password").unwrap()
}

fn maria() -> Credential {
    credential("pdf/p256.p12")
}

fn now() -> ZonedDateTime {
    AT.parse().unwrap()
}

fn asked() -> SignatureRequest {
    SignatureRequest { language: "es".into(), ..SignatureRequest::default() }
}

fn in_field(name: &str) -> SignatureRequest {
    SignatureRequest { field: Some(name.into()), ..asked() }
}

fn signed_by(document: &[u8], request: &SignatureRequest, credential: &Credential) -> Vec<u8> {
    sign(document, request, credential, &now(), None, None).unwrap()
}

fn judged(document: &[u8]) -> Vec<PdfSignature> {
    verify(document, None, &[fixture("root.pem")]).unwrap()
}

fn why<T: std::fmt::Debug>(refused: Result<T>) -> String {
    match refused.unwrap_err() {
        Error::PdfRefused(reason) => reason,
        other => panic!("{other:?}"),
    }
}

/// A document with one more revision, as whoever edits it would leave it.
fn edited(document: &[u8], change: impl FnOnce(&mut Update)) -> Vec<u8> {
    let mut update = Update::after(document.to_vec(), open(document, None).unwrap()).unwrap();
    change(&mut update);
    update.written(b"edited").unwrap()
}

fn page(document: &[u8], number: u32) -> ObjectId {
    open(document, None).unwrap().get_pages()[&number]
}

fn changes(document: &[u8]) -> Vec<LaterChange> {
    let found = judged(document).into_iter().find(|held| !held.covers_document).unwrap();
    assert_eq!(found.integrity, Integrity::Intact);
    found.later_changes
}

#[test]
fn an_approved_preview_is_signed_over_the_untouched_original() {
    let original = agreement();
    let request = SignatureRequest {
        reason: Some("Conforme".into()),
        location: Some("Quito".into()),
        ..asked()
    };
    let shown = preview(&original, &request, &maria(), &now(), None).unwrap();
    assert!(is_preview(&shown.document) && !is_preview(&original));
    assert_eq!(judged(&shown.document), []);
    assert_eq!((shown.signer.name.as_str(), shown.pages), ("Мария Иванова", 2));
    let [passport] = &shown.signer.identifications[..] else { panic!("{:?}", shown.signer) };
    assert_eq!((passport.kind, &*passport.number), (IdentificationKind::Passport, "00000001"));
    assert_eq!((passport.country.as_deref(), &shown.signer.subject_serial), (Some("ZZ"), &None));
    let placement = shown.placement.unwrap();
    assert!(placement.page == 2 && placement.width_mm < 55.0);

    let later = now().checked_add(jiff::Span::new().hours(1)).unwrap();
    let file = sign_preview(&shown.document, &maria(), &later, None, None).unwrap();
    assert!(file.starts_with(&original) && !is_preview(&file));
    let [own] = judged(&file).try_into().unwrap();
    assert_eq!((own.integrity, own.authority), (Integrity::Intact, Authority::Trusted));
    assert_eq!((own.field.as_str(), own.detail), ("Signature1", None));
    assert_eq!(own.signed_at, Some(later.timestamp()));
    assert_eq!((own.reason.as_deref(), own.location.as_deref()), (Some("Conforme"), Some("Quito")));
    assert!(own.in_force && own.covers_document && own.later_changes.is_empty());
    assert_eq!(own.signer, Some(shown.signer));
}

#[test]
fn a_preview_that_is_not_the_one_made_signs_nothing() {
    let shown = preview(&agreement(), &asked(), &maria(), &now(), None).unwrap().document;
    let refused = |document: &[u8], credential: &Credential| {
        why(sign_preview(document, credential, &now(), None, None))
    };
    let clause = shown.windows(4).position(|held| held == b"/Fla").unwrap();
    for at in [clause, shown.len() - 40] {
        let mut touched = shown.clone();
        touched[at] ^= 1;
        refused(&touched, &maria());
    }
    assert!(refused(&shown, &credential("two-keys.p12")).contains("another signature"));
    assert!(refused(&agreement(), &maria()).contains("not a preview"));
    let again = preview(&shown, &asked(), &maria(), &now(), None);
    assert!(why(again).contains("itself a preview"));
}

#[test]
fn every_kind_of_key_signs_with_its_own_algorithm() {
    for (name, algorithm, authority) in [
        ("two-keys.p12", "RSA, SHA-256", Authority::SelfSigned),
        ("pdf/p256.p12", "ECDSA P-256, SHA-256", Authority::Trusted),
        ("pdf/p384.p12", "ECDSA P-384, SHA-384", Authority::Trusted),
        ("pdf/p521.p12", "ECDSA P-521, SHA-512", Authority::Trusted),
    ] {
        let [own] =
            judged(&signed_by(&agreement(), &asked(), &credential(name))).try_into().unwrap();
        assert_eq!(own.integrity, Integrity::Intact);
        assert_eq!((own.algorithm.as_deref(), own.authority), (Some(algorithm), authority));
    }
}

#[test]
fn an_authority_is_known_only_if_the_caller_names_it() {
    let file = signed_by(&agreement(), &asked(), &maria());
    let alone = &verify(&file, None, &[]).unwrap()[0];
    assert_eq!((alone.integrity, alone.authority), (Integrity::Intact, Authority::Unknown));
    let other = simulated_credential("Otra autoridad").unwrap().certificate().to_vec();
    assert_eq!(verify(&file, None, &[other]).unwrap()[0].authority, Authority::Unknown);
    let own = maria().certificate().to_vec();
    assert_eq!(verify(&file, None, &[own]).unwrap()[0].authority, Authority::Trusted);
    assert!(why(verify(&file, None, &[b"nada".to_vec()])).contains("no certificate"));
}

#[test]
fn a_second_signature_keeps_the_first_and_stands_beside_it() {
    let first = signed_by(&agreement(), &asked(), &maria());
    let shown = preview(&first, &asked(), &credential("two-keys.p12"), &now(), None).unwrap();
    assert_eq!((shown.signatures, shown.field.as_str()), (1, "Signature2"));
    let both = signed_by(&first, &asked(), &credential("two-keys.p12"));
    let found = judged(&both);
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|held| held.integrity == Integrity::Intact));
    assert_eq!(found[0].later_changes, [LaterChange::Signatures]);
    assert!(found[1].covers_document);

    let own = shown.placement.unwrap();
    let onto = SignatureRequest { x_mm: Some(own.x_mm), y_mm: Some(own.y_mm + 5.0), ..asked() };
    let covering = preview(&first, &onto, &maria(), &now(), None);
    assert!(why(covering).contains("cover another signature"));
}

#[test]
fn what_is_changed_inside_what_was_signed_is_told() {
    let file = signed_by(&agreement(), &asked(), &maria());
    let mut touched = file.clone();
    touched[300] ^= 1;
    for broken in [touched, file[..file.len() - 50].to_vec()] {
        let [own] = judged(&broken).try_into().unwrap();
        assert_eq!(own.integrity, Integrity::Altered);
        assert!(own.detail.is_some() && own.authority == Authority::Unknown);
    }
}

#[test]
fn what_is_added_after_a_signature_is_told_by_what_it_is() {
    let form = fixture("form.pdf");
    let file = signed_by(&form, &in_field("Client"), &maria());
    let first = page(&file, 1);
    let text = open(&file, None).unwrap().catalog().and_then(|catalog| {
        let held = open(&file, None).unwrap();
        let form = held.dereference(catalog.get(b"AcroForm")?)?.1.as_dict()?.clone();
        held.dereference(form.get(b"Fields")?)?.1.as_array()?[0].as_reference()
    });
    let content = edited(&file, |update| {
        update.edited(first).unwrap().set("Rotate", 90);
    });
    let note = edited(&file, |update| {
        let note = update.add(dictionary! { "Type" => "Annot", "Subtype" => "FreeText" });
        update.annotate(first, note).unwrap();
    });
    let filled = edited(&file, |update| {
        update.edited(text.unwrap()).unwrap().set("V", text_string("Eva"));
    });
    let script = edited(&file, |update| {
        update.catalog().unwrap().set("OpenAction", dictionary! { "S" => "JavaScript" });
    });
    let nothing = edited(&file, |update| {
        update.add(dictionary! { "Unused" => true });
    });
    let unsigned = |value: Option<&'static str>| {
        edited(&file, |update| {
            let mut field =
                dictionary! { "Subtype" => "Widget", "FT" => "Sig", "T" => text_string("New") };
            if let Some(kind) = value {
                field.set("V", dictionary! { "Type" => kind });
            }
            let field = update.add(field);
            update.annotate(first, field).unwrap();
        })
    };
    assert_eq!(changes(&unsigned(None)), [LaterChange::FormFields]);
    assert_eq!(changes(&unsigned(Some("Sig"))), [LaterChange::FormFields]);
    assert_eq!(changes(&content), [LaterChange::Content]);
    assert_eq!(changes(&note), [LaterChange::Annotations]);
    assert_eq!(changes(&filled), [LaterChange::FormFields]);
    assert_eq!(changes(&script), [LaterChange::Content]);
    assert_eq!(changes(&nothing), []);
}

fn a_drawing(text: &str) -> Object {
    let form = dictionary! { "Type" => "XObject", "Subtype" => "Form" };
    Stream::new(form, text.as_bytes().to_vec()).into()
}

/// The first page draws a stream it names with a key, among the resources given.
fn drawing(
    update: &mut Update,
    key: &str,
    mut drawings: Dictionary,
    mut resources: Dictionary,
) -> [ObjectId; 2] {
    let drawing = update.add(a_drawing("PAY 1"));
    drawings.set(key, drawing);
    let drawings = update.add(drawings);
    resources.set("XObject", drawings);
    let resources = update.add(resources);
    update.edited(page(&agreement(), 1)).unwrap().set("Resources", resources);
    [drawing, resources]
}

#[test]
fn content_prepared_to_pass_for_something_else_is_still_told_as_content() {
    let field = || dictionary! { "FT" => "Sig", "Subtype" => "Widget", "Type" => "Annot" };
    let page = || dictionary! { "Type" => "Page" };
    for (key, drawings, resources) in [
        ("X", Dictionary::new(), field()),
        ("AP", field(), Dictionary::new()),
        ("LastModified", page(), Dictionary::new()),
        ("Annots", page(), Dictionary::new()),
        ("StructParents", page(), Dictionary::new()),
        ("SigFlags", Dictionary::new(), page()),
    ] {
        let mut held = [(0, 0); 2];
        let prepared = edited(&agreement(), |update| {
            held = drawing(update, key, drawings, resources);
        });
        let file = signed_by(&prepared, &asked(), &maria());
        let swapped = edited(&file, |update| {
            update.take([(held[0], a_drawing("PAY 1000000"))]);
            update.edited(held[1]).unwrap().set("V", dictionary! { "Type" => "Sig" });
        });
        assert!(changes(&swapped).contains(&LaterChange::Content), "{key}");
        let replaced = edited(&file, |update| {
            let other = update.add(a_drawing("PAY 1000000"));
            let drawings = update.edited(held[1]).unwrap().get(b"XObject").unwrap();
            let drawings = drawings.as_reference().unwrap();
            update.edited(drawings).unwrap().set(key, other);
        });
        assert!(changes(&replaced).contains(&LaterChange::Content), "{key}");
    }
}

#[test]
fn a_field_that_is_also_content_hides_nothing_when_it_is_signed() {
    let form = fixture("form.pdf");
    let client = Fields::read(&open(&form, None).unwrap()).signatures[0].id;
    let mut drawn = (0, 0);
    let prepared = edited(&form, |update| {
        drawn = update.add(a_drawing("PAY 1"));
        update.edited(client).unwrap().set("XObject", dictionary! { "X" => drawn });
        update.edited(page(&form, 1)).unwrap().set("Resources", client);
    });
    let file = signed_by(&prepared, &asked(), &maria());
    let swapped = edited(&file, |update| update.take([(drawn, a_drawing("PAY 1000000"))]));
    let both = signed_by(&swapped, &in_field("Client"), &credential("two-keys.p12"));
    assert!(changes(&both).contains(&LaterChange::Content));
}

#[test]
fn only_a_signature_that_holds_counts_as_one_more_signature() {
    let form = fixture("form.pdf");
    let file = signed_by(&form, &asked(), &maria());
    let client = Fields::read(&open(&file, None).unwrap()).signatures[0].id;
    let forged = edited(&file, |update| {
        let look = update.add(a_drawing("over the text"));
        let field = update.edited(client).unwrap();
        field.set("V", dictionary! { "Type" => "Sig", "SubFilter" => "ETSI.CAdES.detached" });
        field.set("AP", dictionary! { "N" => look });
    });
    let told = judged(&forged);
    let first = told.iter().find(|held| held.integrity == Integrity::Intact).unwrap();
    assert_eq!(first.later_changes, [LaterChange::FormFields]);
    let truly = judged(&signed_by(&file, &in_field("Client"), &credential("two-keys.p12")));
    let first = truly.iter().find(|held| !held.covers_document).unwrap();
    assert_eq!(first.later_changes, [LaterChange::Signatures]);
}

#[test]
fn a_signature_used_again_in_another_field_is_no_signature_of_it() {
    let form = fixture("form.pdf");
    let request = SignatureRequest { reason: Some("Conforme".into()), ..asked() };
    let file = signed_by(&form, &request, &maria());
    let held = open(&file, None).unwrap();
    let fields = Fields::read(&held).signatures;
    let own = fields.iter().find(|field| field.signature.is_some()).unwrap();
    let value = held.get_dictionary(own.id).unwrap().get(b"V").unwrap().clone();
    let mut copied = own.signature.clone().unwrap();
    copied.set("Reason", text_string("Otro motivo"));
    for value in [value, copied.into()] {
        let into_new = edited(&file, |update| {
            let look = update.add(a_drawing("over the text"));
            let field = update.add(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Widget",
                "FT" => "Sig",
                "T" => text_string("New"),
                "V" => value.clone(),
                "AP" => dictionary! { "N" => look },
            });
            update.annotate(page(&file, 1), field).unwrap();
            update.enroll(Some(field)).unwrap();
        });
        let into_waiting = edited(&file, |update| {
            let look = update.add(a_drawing("over the text"));
            let field = update.edited(fields[0].id).unwrap();
            field.set("V", value.clone());
            field.set("AP", dictionary! { "N" => look });
        });
        for (replayed, name) in [(into_new, "New"), (into_waiting, "Client")] {
            let told = judged(&replayed);
            let of = |name: &str| told.iter().find(|held| held.field == name).unwrap();
            assert_eq!(of(name).integrity, Integrity::Altered);
            assert_eq!(of(&own.name).integrity, Integrity::Intact);
            assert_eq!(of(&own.name).later_changes, [LaterChange::FormFields]);
        }
    }
}

#[test]
fn a_drawing_hung_on_a_signature_that_holds_is_not_part_of_it() {
    let first = signed_by(&agreement(), &asked(), &maria());
    let both = signed_by(&first, &asked(), &credential("two-keys.p12"));
    let own = Fields::read(&open(&both, None).unwrap()).signatures[1].id;
    let hung = edited(&both, |update| {
        let look = update.add(a_drawing("over the text"));
        let widget = update.add(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Widget",
            "Parent" => own,
            "AP" => dictionary! { "N" => look },
        });
        update.edited(own).unwrap().set("Kids", vec![Object::from(widget)]);
        update.annotate(page(&both, 1), widget).unwrap();
    });
    let told = judged(&hung);
    assert_eq!(told[0].later_changes, [LaterChange::Signatures, LaterChange::FormFields]);
    assert!(told[1].later_changes.contains(&LaterChange::Content));
}

#[test]
fn a_note_named_by_a_field_is_still_a_note_once_the_field_is_signed() {
    let file = signed_by(&fixture("form.pdf"), &asked(), &maria());
    let client = Fields::read(&open(&file, None).unwrap()).signatures[0].id;
    let noted = edited(&file, |update| {
        let look = update.add(a_drawing("over the text"));
        let note = update.add(dictionary! {
            "Type" => "Annot",
            "Subtype" => "FreeText",
            "Parent" => client,
            "AP" => dictionary! { "N" => look },
        });
        update.edited(client).unwrap().set("Kids", vec![Object::from(note)]);
        update.annotate(page(&file, 1), note).unwrap();
    });
    let both = signed_by(&noted, &in_field("Client"), &credential("two-keys.p12"));
    let told = judged(&both);
    let first = told.iter().find(|held| !held.covers_document).unwrap();
    assert!(first.later_changes.contains(&LaterChange::Annotations));
}

#[test]
fn a_part_that_does_not_read_here_is_told_since_it_may_elsewhere() {
    let file = signed_by(&agreement(), &asked(), &maria());
    let noted = edited(&file, |update| {
        let note = update.add(dictionary! { "Type" => "Annot", "Subtype" => "FreeText" });
        update.annotate(page(&file, 1), note).unwrap();
    });
    let written = b"/Subtype/FreeText>>";
    let at = noted.windows(written.len()).rposition(|held| held == written).unwrap();
    let mut unread = noted.clone();
    unread[at + 8] = b'(';
    assert_ne!(noted, unread);
    assert_eq!(changes(&unread), [LaterChange::Content]);
}

#[test]
fn a_part_that_never_read_here_is_told_once_something_is_added() {
    let mut start = 0;
    let prepared = edited(&agreement(), |update| {
        let drawing = update.add(a_drawing("PAY 1"));
        let first = page(&agreement(), 1);
        let own = update.edited(first).unwrap().get(b"Contents").unwrap().clone();
        update.edited(first).unwrap().set("Contents", vec![own, drawing.into()]);
        start = drawing.0;
    });
    let entry = format!("{start} 0 obj");
    let at = prepared.windows(entry.len()).rposition(|held| held == entry.as_bytes()).unwrap();
    let listed = format!("{at:010} 00000 n");
    let index = prepared.windows(listed.len()).position(|held| held == listed.as_bytes()).unwrap();
    let mut beyond = prepared.clone();
    beyond[index..index + 10].copy_from_slice(b"0000090000");
    let file = signed_by(&beyond, &asked(), &maria());
    assert!(judged(&file)[0].covers_document);
    let added = edited(&file, |update| {
        update.add(dictionary! { "Unused" => true });
    });
    assert_eq!(changes(&added), [LaterChange::Content]);
}

#[test]
fn an_expired_certificate_stands_only_on_a_sound_timestamp() {
    let judge = |name| {
        let trusted = [fixture("old-root.pem")];
        let [own] = verify(&fixture(name), None, &trusted).unwrap().try_into().unwrap();
        assert_eq!(own.integrity, Integrity::Intact);
        own
    };
    let sound = judge("expired-stamped.pdf");
    assert_eq!((sound.in_force, sound.authority), (true, Authority::Trusted));
    assert_eq!((sound.timestamp.unwrap().authority, sound.detail), (Authority::Trusted, None));
    let weak = judge("expired-weakly-stamped.pdf");
    assert_eq!((weak.in_force, weak.timestamp), (false, None));
    assert!(weak.detail.unwrap().contains("SHA-1"));
    let untrusted = &verify(&fixture("expired-stamped.pdf"), None, &[]).unwrap()[0];
    assert!(!untrusted.in_force && untrusted.timestamp.is_some());
}

#[test]
fn a_file_whose_index_was_broken_later_is_not_taken_as_it_says() {
    let file = signed_by(&agreement(), &asked(), &maria());
    let broken = [&file[..], b"\nstartxref\n999999\n%%EOF\n"].concat();
    assert!(open(&broken, None).unwrap().xref_recovery.is_some());
    assert_eq!(changes(&broken), [LaterChange::Content]);
}

#[test]
fn a_reason_rewritten_later_is_not_the_one_told() {
    let request = SignatureRequest { reason: Some("Conforme".into()), ..asked() };
    let file = signed_by(&agreement(), &request, &maria());
    let held = open(&file, None).unwrap();
    let field = Fields::read(&held).signatures[0].id;
    let value = held.get_dictionary(field).unwrap().get(b"V").unwrap().as_reference().unwrap();
    let rewritten = edited(&file, |update| {
        update.edited(value).unwrap().set("Reason", text_string("Otro motivo"));
    });
    assert_eq!(changes(&rewritten), [LaterChange::Content]);
    assert_eq!(judged(&rewritten)[0].reason.as_deref(), Some("Conforme"));
}

#[test]
fn what_other_software_writes_without_showing_it_is_no_change() {
    let touched = |document: &[u8]| {
        let file = signed_by(document, &asked(), &maria());
        edited(&file, |update| {
            let form = update.catalog().unwrap().get(b"AcroForm").unwrap().as_reference().unwrap();
            let form = update.edited(form).unwrap();
            form.set("DA", text_string("/Helv 0 Tf 0 g"));
            form.set("DR", dictionary! { "Font" => Dictionary::new() });
            form.set("SigFlags", 1);
            let pages = update.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
            update.edited(pages).unwrap().set("ITXT", text_string("5.0.0"));
            let first = update.edited(page(&file, 1)).unwrap();
            let corners = first.get_mut(b"MediaBox").unwrap().as_array_mut().unwrap();
            corners[0] = if corners[0] == Object::Integer(0) { 0.0.into() } else { 0.into() };
            first.set("LastModified", text_string("D:20261224"));
        })
    };
    assert_eq!(changes(&touched(&agreement())), []);
    assert_eq!(changes(&touched(&fixture("form.pdf"))), [LaterChange::FormFields]);
}

#[test]
fn annotations_put_in_another_order_are_told() {
    let mut notes = [(0, 0); 2];
    let noted = edited(&agreement(), |update| {
        for note in &mut notes {
            *note = update.add(dictionary! { "Type" => "Annot", "Subtype" => "FreeText" });
            update.annotate(page(&agreement(), 1), *note).unwrap();
        }
    });
    let file = signed_by(&noted, &asked(), &maria());
    let turned = edited(&file, |update| {
        let turned: Vec<Object> = vec![notes[1].into(), notes[0].into()];
        update.edited(page(&agreement(), 1)).unwrap().set("Annots", turned);
    });
    assert_eq!(changes(&turned), [LaterChange::Annotations]);
}

#[test]
fn a_signature_someone_rewrites_later_is_told_as_content() {
    let file = signed_by(&agreement(), &asked(), &maria());
    let field = Fields::read(&open(&file, None).unwrap()).signatures[0].id;
    let moved = edited(&file, |update| {
        update.edited(field).unwrap().set("Rect", reals([0.0, 0.0, 500.0, 500.0]));
    });
    assert_eq!(changes(&moved), [LaterChange::Content]);
    let gone = edited(&file, |update| {
        update.catalog().unwrap().remove(b"AcroForm");
    });
    assert_eq!(judged(&gone), []);
}

#[test]
fn a_field_the_document_came_with_is_signed_in_its_own_place() {
    let form = fixture("form.pdf");
    let shown = preview(&form, &in_field("Client"), &maria(), &now(), None).unwrap();
    assert_eq!(shown.open_fields, ["Client", "Tiny"]);
    let placement = shown.placement.unwrap();
    assert_eq!((placement.page, placement.x_mm, placement.width_mm), (2, 25.4, 70.6));
    let file = sign_preview(&shown.document, &maria(), &now(), None, None).unwrap();
    assert_eq!(judged(&file)[0].field, "Client");

    let refused = |request| why(preview(&form, &request, &maria(), &now(), None));
    assert!(refused(in_field("Nobody")).contains("Client, Tiny"));
    assert!(refused(in_field("Tiny")).contains("too small"));
    assert!(refused(SignatureRequest { page: Some(1), ..in_field("Client") }).contains("already"));
    let twice = preview(&file, &in_field("Client"), &maria(), &now(), None);
    assert!(why(twice).contains("already signed"));
    let unseen = SignatureRequest { visible: false, ..in_field("Tiny") };
    assert_eq!(judged(&signed_by(&form, &unseen, &maria()))[0].integrity, Integrity::Intact);
}

#[test]
fn a_signature_with_no_stamp_shows_nothing_and_signs_the_same() {
    let request = SignatureRequest { visible: false, ..asked() };
    let shown = preview(&agreement(), &request, &maria(), &now(), None).unwrap();
    assert_eq!(shown.placement, None);
    let file = sign_preview(&shown.document, &maria(), &now(), None, None).unwrap();
    assert!(judged(&file)[0].covers_document);
}

#[test]
fn a_stamp_goes_where_it_is_asked_or_the_reason_is_told() {
    let at =
        |page, x, y| SignatureRequest { page: Some(page), x_mm: Some(x), y_mm: Some(y), ..asked() };
    let shown = preview(&agreement(), &at(1, 20.0, 200.0), &maria(), &now(), None).unwrap();
    let placement = shown.placement.unwrap();
    assert_eq!((placement.page, placement.x_mm, placement.y_mm), (1, 20.0, 200.0));
    for (request, reason) in [
        (at(3, 20.0, 20.0), "pages 1 to 2"),
        (at(0, 20.0, 20.0), "pages 1 to 2"),
        (at(1, 190.0, 20.0), "does not fit"),
        (at(1, f64::NAN, 20.0), "numbers of millimetres"),
        (SignatureRequest { y_mm: None, ..at(1, 20.0, 20.0) }, "both x_mm and y_mm"),
        (SignatureRequest { width_mm: Some(5.0), ..asked() }, "at least"),
    ] {
        let said = why(preview(&agreement(), &request, &maria(), &now(), None));
        assert!(said.contains(reason), "{said}");
    }
}

#[test]
fn a_locked_document_is_signed_only_by_who_may() {
    let locked = fixture("locked.pdf");
    let try_with = |password| preview(&locked, &asked(), &maria(), &now(), password);
    assert!(why(try_with(None)).contains("password"));
    assert!(why(try_with(Some("wrong"))).contains("password"));
    assert!(why(try_with(Some("user"))).contains("owner's password"));
    let shown = try_with(Some("owner")).unwrap();
    let file = sign_preview(&shown.document, &maria(), &now(), Some("owner"), None).unwrap();
    let [own] = verify(&file, Some("user"), &[]).unwrap().try_into().unwrap();
    assert_eq!((own.integrity, own.signer), (Integrity::Intact, Some(shown.signer)));
    assert!(why(verify(&file, None, &[])).contains("password"));
}

#[test]
fn a_document_a_signature_would_void_or_that_is_no_sound_pdf_is_refused() {
    let certified = |level: i64| {
        edited(&agreement(), |update| {
            let rules = dictionary! { "P" => level };
            let reference: Object = dictionary! { "TransformParams" => rules }.into();
            let author =
                update.add(dictionary! { "Type" => "Sig", "Reference" => vec![reference] });
            update.catalog().unwrap().set("Perms", dictionary! { "DocMDP" => author });
        })
    };
    let dynamic = edited(&agreement(), |update| {
        update.catalog().unwrap().set("AcroForm", dictionary! { "XFA" => text_string("x") });
    });
    let mut unindexed = agreement();
    let index = unindexed.windows(9).rposition(|held| held == b"startxref").unwrap();
    unindexed[index + 10] = b'9';
    let shifted = [b"junk\n".to_vec(), agreement()].concat();
    for (document, reason) in [
        (certified(1), "never change"),
        (certified(2), "only lets its own signature fields"),
        (dynamic, "XFA"),
        (unindexed, "damaged"),
        (shifted, "damaged"),
        (b"%PDF-1.7".to_vec(), "no PDF"),
        (Vec::new(), "no PDF"),
    ] {
        let said = why(preview(&document, &asked(), &maria(), &now(), None));
        assert!(said.contains(reason), "{said}");
    }
}

#[test]
fn a_signature_out_of_date_signs_no_document() {
    let late = now().checked_add(jiff::Span::new().years(200)).unwrap();
    let refused = preview(&agreement(), &asked(), &maria(), &late, None);
    assert!(matches!(refused, Err(Error::CredentialRefused { .. })));
}

#[test]
fn a_signature_other_software_made_reads_with_its_timestamp() {
    let file = fixture("signed-elsewhere.pdf");
    let [own] = judged(&file).try_into().unwrap();
    assert_eq!((own.integrity, own.authority), (Integrity::Intact, Authority::Trusted));
    assert_eq!(own.algorithm.as_deref(), Some("RSA-PSS, SHA-256"));
    let stamped = own.timestamp.unwrap();
    assert_eq!(stamped.authority, Authority::Trusted);
    assert_eq!(stamped.signer.organization.as_deref(), Some("Example Trust"));
    let both = judged(&signed_by(&file, &asked(), &maria()));
    assert_eq!(both[0].later_changes, [LaterChange::Signatures]);
    assert!(both[1].covers_document);
}

#[test]
fn a_timestamping_authority_that_does_not_answer_leaves_the_document_unsigned() {
    for address in ["tsa.example", "ftp://tsa.example", ""] {
        let refused = TimestampAuthority::new(address);
        assert!(matches!(refused, Err(Error::TimestampUnavailable(_))));
    }
    let secret = TimestampAuthority::new("http://ana:secret@127.0.0.1:9/tsa").unwrap();
    assert!(!format!("{secret:?}").contains("secret"));
    let refused = sign(&agreement(), &asked(), &maria(), &now(), None, Some(&secret));
    let said = refused.unwrap_err();
    assert!(matches!(said, Error::TimestampUnavailable(_)));
    assert!(!said.to_string().contains("secret"));
}

#[test]
fn a_dictionary_of_a_page_is_kept_when_its_annotations_stand_apart() {
    let apart = edited(&agreement(), |update| {
        let list = update.add(Object::Array(Vec::new()));
        let last = page(&agreement(), 2);
        update.edited(last).unwrap().set("Annots", list);
    });
    let file = signed_by(&apart, &asked(), &maria());
    let held = open(&file, None).unwrap();
    let last: &Dictionary = held.get_dictionary(page(&file, 2)).unwrap();
    assert!(last.get(b"Annots").unwrap().as_reference().is_ok());
    assert_eq!(fields::listed(&held, last, b"Annots").len(), 1);
}
