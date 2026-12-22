mod canvas;
mod codes;
mod flow;
mod font;
mod labels;
mod logo;
mod sheet;

pub use labels::{Labels, default_labels, read_labels};
pub use logo::{ImageLogo, Logo, MarkLogo, NAME_GAP, NAME_SIZE};

use canvas::Canvas;
use flow::paginate;
use sheet::{PAGE_MARGIN, PAGE_SIZE, Sheet, TICKET_MARGIN, TICKET_WIDTH};

use crate::codes::codes as text_codes;
use crate::errors::Result;
use crate::model::Issued;

text_codes! {
    /// The paper a copy is printed on: an A4 page or an 80 mm strip.
    Layout {
        Page = "page",
        Ticket = "ticket",
    }
}

fn drawn(sheet: &Sheet, layout: Layout) -> Result<Canvas> {
    let mut canvas = Canvas::default();
    match layout {
        Layout::Page => paginate(&mut canvas, sheet.page()?, PAGE_SIZE, PAGE_MARGIN),
        Layout::Ticket => {
            let (flow, height) = sheet.ticket()?;
            paginate(&mut canvas, flow, (TICKET_WIDTH, height), TICKET_MARGIN);
        }
    }
    Ok(canvas)
}

/// The printed copy of an authorized voucher (RIDE), as a PDF.
pub fn render(
    issued: &Issued,
    layout: Layout,
    logo: Option<&Logo>,
    labels: Option<&Labels>,
) -> Result<Vec<u8>> {
    let words = match labels {
        Some(given) => given,
        None => default_labels(),
    };
    let sheet = Sheet { issued, words, logo };
    Ok(drawn(&sheet, layout)?.finish(&sheet.title(), true))
}

#[cfg(test)]
mod tests;
