use std::path::{Path, PathBuf};

use image::{GrayImage, Luma, Rgb, RgbImage};

use super::*;
use crate::model::{AnyVoucher, VoucherKind};
use crate::record::read;

const INVOICE: &str = include_str!("../../tests/fixtures/documents/invoice-record.xml");
const CREDIT_NOTE: &str = include_str!("../../tests/fixtures/documents/credit_note-record.xml");
const DEBIT_NOTE: &str = include_str!("../../tests/fixtures/documents/debit_note-record.xml");
const SETTLEMENT: &str =
    include_str!("../../tests/fixtures/documents/purchase_settlement-record.xml");
const GUIDE: &str = include_str!("../../tests/fixtures/documents/remission_guide-record.xml");
const WITHHOLDING: &str = include_str!("../../tests/fixtures/documents/withholding-record.xml");
/// The digits of an access key that a line of the strip holds.
const STRIP_DIGITS: usize = 43;
const EVERY: [&str; 6] = [INVOICE, CREDIT_NOTE, DEBIT_NOTE, SETTLEMENT, GUIDE, WITHHOLDING];

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn a_mark() -> Logo {
    Logo::Mark(MarkLogo {
        mark: fixture("mark.svg"),
        name: fixture("name.svg"),
        font: fixture("PlusJakartaSans-ExtraBold.ttf"),
        name_size: NAME_SIZE,
        gap: NAME_GAP,
    })
}

/// The copy with its streams uncompressed, as text to look into.
fn legible(record: &str, layout: Layout, logo: Option<&Logo>, words: &Labels) -> String {
    let issued = read(record).unwrap();
    let sheet = Sheet { issued: &issued, words, logo };
    let written = drawn(&sheet, layout).unwrap().finish(&sheet.title(), false);
    written.iter().map(|byte| char::from(*byte)).collect()
}

fn page(record: &str) -> String {
    legible(record, Layout::Page, None, default_labels())
}

fn printed(record: &str, layout: Layout, logo: &Logo) -> String {
    let written = render(&read(record).unwrap(), layout, Some(logo), None).unwrap();
    written.iter().map(|byte| char::from(*byte)).collect()
}

#[test]
fn every_kind_prints_on_a_page_and_on_a_strip_80_mm_wide() {
    for record in EVERY {
        let issued = read(record).unwrap();
        let kind = issued.voucher.kind();
        let page = legible(record, Layout::Page, None, default_labels());
        let strip = legible(record, Layout::Ticket, None, default_labels());
        assert!(page.starts_with("%PDF") && strip.starts_with("%PDF"), "{kind}");
        assert!(page.contains("/MediaBox [0 0 595.27"), "{kind}");
        assert!(strip.contains("/MediaBox [0 0 226.77"), "{kind}");
        let key = &issued.voucher.numbered().access_key;
        assert!(page.contains(key) && strip.contains(&key[..STRIP_DIGITS]), "{kind}");
    }
}

#[test]
fn the_totals_follow_the_sris_block_with_the_tip_only_on_an_invoice() {
    let invoice = page(INVOICE);
    for label in [
        "SUBTOTAL 15%",
        "SUBTOTAL 0%",
        "SUBTOTAL NO OBJETO DE IVA",
        "SUBTOTAL EXENTO DE IVA",
        "(ICE)",
        "(IRBPNR)",
        "(PROPINA)",
        "13.30",
    ] {
        assert!(invoice.contains(label), "{label}");
    }
    assert!(!page(CREDIT_NOTE).contains("(PROPINA)"));
}

#[test]
fn what_no_page_holds_goes_on_in_the_next() {
    let issued = read(INVOICE).unwrap();
    let pages = |lines: usize| {
        let mut held = issued.clone();
        if let AnyVoucher::Voucher(voucher) = &mut held.voucher {
            voucher.lines = vec![voucher.lines[0].clone(); lines];
        }
        let sheet = Sheet { issued: &held, words: default_labels(), logo: None };
        let written = drawn(&sheet, Layout::Page).unwrap().finish("", false);
        let text: String = written.iter().map(|byte| char::from(*byte)).collect();
        (text.matches("/MediaBox").count(), text.matches("(Cafe molido").count())
    };
    assert_eq!(pages(1), (1, 1));
    let (sheets, lines) = pages(120);
    assert!(sheets > 2, "{sheets}");
    assert_eq!(lines, 120);
}

/// How high each text that starts so is drawn, page by page.
fn heights(copy: &str, start: &str) -> Vec<f64> {
    copy.split("BT\n")
        .filter(|drawn| drawn.contains(&format!("({start}")))
        .map(|drawn| {
            let place = drawn.lines().find(|line| line.ends_with(" Td")).unwrap();
            place.split(' ').nth(1).unwrap().parse().unwrap()
        })
        .collect()
}

#[test]
fn every_extra_field_is_printed_inside_its_page_however_long_they_are() {
    let value = "Banco de Loja cuenta 1234567890 ".repeat(9);
    for record in EVERY {
        let mut held = read(record).unwrap();
        *held.voucher.extra_mut() =
            (0..13).map(|at| (format!("Campo {at}"), value.clone())).collect();
        for layout in Layout::ALL {
            let sheet = Sheet { issued: &held, words: default_labels(), logo: None };
            let written = drawn(&sheet, *layout).unwrap().finish("", false);
            let copy: String = written.iter().map(|byte| char::from(*byte)).collect();
            let printed = heights(&copy, "Campo ");
            let kind = held.voucher.kind();
            assert_eq!(printed.len(), 13, "{kind} {layout}");
            assert!(printed.iter().all(|height| *height > TICKET_MARGIN), "{kind} {layout}");
        }
    }
}

#[test]
fn a_mark_logo_draws_its_name_in_its_own_typeface_on_both() {
    for layout in Layout::ALL {
        assert!(printed(INVOICE, *layout, &a_mark()).contains("PlusJakartaSans-ExtraBold"));
    }
}

#[test]
fn a_picture_logo_is_placed_on_the_page_and_its_one_ink_copy_on_the_strip() {
    let folder = tempfile::tempdir().unwrap();
    let (colour, ink) = (folder.path().join("logo.png"), folder.path().join("logo-ink.png"));
    RgbImage::from_pixel(240, 80, Rgb([15, 118, 110])).save(&colour).unwrap();
    GrayImage::from_pixel(240, 80, Luma([0])).save(&ink).unwrap();
    let logo = Logo::Image(ImageLogo { path: colour, one_ink_path: Some(ink.clone()) });
    for layout in Layout::ALL {
        assert!(printed(INVOICE, *layout, &logo).contains("/Subtype /Image"), "{layout}");
    }
    let missing = folder.path().join("nada.png");
    let lost = Logo::Image(ImageLogo { path: missing.clone(), one_ink_path: Some(ink) });
    let issued = read(INVOICE).unwrap();
    assert!(render(&issued, Layout::Ticket, Some(&lost), None).is_ok());
    let refused = render(&issued, Layout::Page, Some(&lost), None).unwrap_err();
    assert!(refused.to_string().contains(&*missing.to_string_lossy()), "{refused}");
}

#[test]
fn other_labels_replace_the_spanish_ones() {
    let mut labels = default_labels().clone();
    labels.documents.insert(VoucherKind::Invoice.code().to_owned(), "BOLETA".to_owned());
    let copy = legible(INVOICE, Layout::Page, None, &labels);
    assert!(copy.contains("(BOLETA)") && !copy.contains("(FACTURA)"));
}

#[test]
fn a_labels_file_is_read_whole_or_refused() {
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("labels/es.json");
    assert_eq!(&read_labels(&own).unwrap(), default_labels());
    assert!(read_labels(&fixture("mark.svg")).is_err());
    assert!(read_labels(&fixture("nada.json")).is_err());
}
