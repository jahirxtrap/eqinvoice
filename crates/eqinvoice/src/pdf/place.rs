use std::path::PathBuf;

use lopdf::ObjectId;
use serde::{Deserialize, Serialize};

use super::fields::{SignatureField, annotated, listed};
use super::page::{Area, POINTS_PER_MM, Page, rectangle};
use super::revision::Opened;
use super::stamp::{Room, Stamp, StampWords, stamp_words};
use crate::errors::{Result, unsignable};

const DEFAULT_LANGUAGE: &str = "en";
const WIDEST_MM: f64 = 55.0;
const LEAST_WIDTH_MM: f64 = 25.0;
const MARGIN: f64 = 15.0 * POINTS_PER_MM;
const GAP: f64 = 2.0 * POINTS_PER_MM;
const SHRINK_STEP: f64 = 1.05;
const MOST_SHRUNK: f64 = 2.5;
const MOST_SHRUNK_BESIDE_QR: f64 = 1.5;

/// How a PDF is to be signed; left as it is, a stamp goes at the end of the last page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignatureRequest {
    pub visible: bool,
    pub page: Option<u64>,
    pub x_mm: Option<f64>,
    pub y_mm: Option<f64>,
    pub width_mm: Option<f64>,
    pub qr: bool,
    pub language: String,
    pub words: Option<StampWords>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub field: Option<String>,
    pub font: Option<PathBuf>,
}

impl Default for SignatureRequest {
    fn default() -> Self {
        Self {
            visible: true,
            page: None,
            x_mm: None,
            y_mm: None,
            width_mm: None,
            qr: true,
            language: DEFAULT_LANGUAGE.to_owned(),
            words: None,
            reason: None,
            location: None,
            field: None,
            font: None,
        }
    }
}

impl SignatureRequest {
    pub(super) fn stamp_words(&self) -> Result<StampWords> {
        match &self.words {
            Some(words) => Ok(words.clone()),
            None => stamp_words(&self.language),
        }
    }
}

/// Where a stamp goes, in millimetres from the top left corner of its page as it is seen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Placement {
    /// Its page, the first being 1.
    pub page: u64,
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
}

/// The page, area and field a signature takes.
pub struct Place {
    pub page: Page,
    pub number: u32,
    pub area: Option<Area>,
    pub name: String,
    /// The field that was waiting for it and its widget, when it has one.
    pub field: Option<(ObjectId, ObjectId)>,
}

type Draw<'a> = &'a dyn Fn(Room) -> Result<Stamp>;

fn exact(millimetres: f64) -> Result<f64> {
    match millimetres.is_finite() {
        true => Ok(millimetres * POINTS_PER_MM),
        false => Err(unsignable("a stamp's place and width are numbers of millimetres")),
    }
}

/// A stamp as wide as its field, its words made smaller until they fit, alone if they must.
fn fitted(area: &Area, qr: bool, draw: Draw) -> Result<Stamp> {
    let tries = [(true, MOST_SHRUNK_BESIDE_QR), (false, MOST_SHRUNK)];
    for (qr, most) in tries.into_iter().filter(|(coded, _)| qr || !coded) {
        let mut scale = 1.0;
        while scale <= most {
            let (width, height) = (area.width * scale, area.height * scale);
            let stamp = draw(Room { width, height: Some(height), scale, qr })?;
            if stamp.height <= height {
                return Ok(stamp.grown(height));
            }
            scale *= SHRINK_STEP;
        }
    }
    Err(unsignable("the field is too small for the stamp: sign it without a visible stamp"))
}

impl Place {
    pub fn of(
        opened: &Opened,
        request: &SignatureRequest,
        draw: Draw,
    ) -> Result<(Self, Option<Stamp>)> {
        match &request.field {
            Some(name) => Self::waiting(opened, request, name, draw),
            None => Self::new(opened, request, draw),
        }
    }

    /// The place a field the document came with keeps for its signature.
    fn waiting(
        opened: &Opened,
        request: &SignatureRequest,
        name: &str,
        draw: Draw,
    ) -> Result<(Self, Option<Stamp>)> {
        let own = [request.x_mm, request.y_mm, request.width_mm];
        if request.page.is_some() || own.iter().any(Option::is_some) {
            return Err(unsignable(
                "a field already has its page, place and width: leave them out",
            ));
        }
        let document = &opened.document;
        let field = opened.fields.signatures.iter().find(|field| field.name == name);
        let field = field.ok_or_else(|| {
            unsignable(format!(
                "the PDF has no signature field named '{name}': {}",
                opened.open_fields_said()
            ))
        })?;
        if field.signature.is_some() {
            return Err(unsignable(format!("the field '{name}' is already signed")));
        }
        let held =
            document.get_dictionary(field.id).map_err(|_| unsignable("the field is lost"))?;
        if held.has(b"Lock") || held.has(b"SV") {
            return Err(unsignable(format!(
                "the field '{name}' sets conditions on its signature, which this does not apply"
            )));
        }
        let pages = annotated(document);
        let widget = field.widgets.iter().find_map(|id| Some((*id, *pages.get(id)?)));
        let (widget, number, page) = match widget {
            Some((widget, (number, page))) => (widget, number, Page::read(document, page)?),
            None => {
                let (number, page) = chosen(opened, Some(1))?;
                (field.id, number, page)
            }
        };
        let area = document
            .get_dictionary(widget)
            .and_then(|widget| widget.get_deref(b"Rect", document))
            .ok()
            .and_then(|held| rectangle(document, held))
            .map(|held| page.area(held))
            .filter(|area| request.visible && area.width > 1.0 && area.height > 1.0);
        let stamp = area.as_ref().map(|area| fitted(area, request.qr, draw)).transpose()?;
        let field = Some((field.id, widget));
        Ok((Self { page, number, area, name: name.to_owned(), field }, stamp))
    }

    /// The place asked for, or the first free one from the page's lower right corner.
    fn new(
        opened: &Opened,
        request: &SignatureRequest,
        draw: Draw,
    ) -> Result<(Self, Option<Stamp>)> {
        let name = opened.fields.free_name();
        if !request.visible {
            let (number, page) = chosen(opened, Some(1))?;
            return Ok((Self { page, number, area: None, name, field: None }, None));
        }
        let (number, page) = chosen(opened, request.page)?;
        let (wide, high) = page.size();
        let least = exact(LEAST_WIDTH_MM)?;
        let width = match request.width_mm {
            Some(width) if width >= LEAST_WIDTH_MM => exact(width)?,
            Some(_) => {
                return Err(unsignable(format!("a stamp is at least {LEAST_WIDTH_MM} mm wide")));
            }
            None => exact(WIDEST_MM)?.min(wide - 2.0 * MARGIN).max(least),
        };
        let stamp = draw(Room { width, height: None, scale: 1.0, qr: request.qr })?;
        let stamp = if request.width_mm.is_none() { stamp.snug() } else { stamp };
        let width = stamp.width;
        let taken = |field: &SignatureField| -> Vec<Area> {
            let seen = |id: &ObjectId| {
                let widget = opened.document.get_dictionary(*id).ok()?;
                let held = widget.get_deref(b"Rect", &opened.document).ok()?;
                Some(page.area(rectangle(&opened.document, held)?))
            };
            field
                .widgets
                .iter()
                .filter(|id| shows(opened, page.id, **id))
                .filter_map(seen)
                .collect()
        };
        let area = match (request.x_mm, request.y_mm) {
            (Some(x), Some(y)) => {
                let area = Area { x: exact(x)?, y: exact(y)?, width, height: stamp.height };
                if opened.fields.signed().flat_map(taken).any(|other| area.meets(&other)) {
                    return Err(unsignable("the stamp would cover another signature's"));
                }
                area
            }
            (None, None) => {
                let held: Vec<_> = opened.fields.signatures.iter().flat_map(taken).collect();
                free(&held, (wide, high), (width, stamp.height)).ok_or_else(|| {
                    unsignable("the page has no room left for a stamp: say another page or place")
                })?
            }
            _ => return Err(unsignable("a place takes both x_mm and y_mm")),
        };
        if !area.is_within(wide, high) {
            let said = |points: f64| (points / POINTS_PER_MM).round();
            return Err(unsignable(format!(
                "the stamp, {} by {} mm, does not fit there: the page is {} by {} mm",
                said(area.width),
                said(area.height),
                said(wide),
                said(high)
            )));
        }
        Ok((Self { page, number, area: Some(area), name, field: None }, Some(stamp)))
    }

    pub fn shown(&self) -> Option<Placement> {
        let rounded = |points: f64| (points / POINTS_PER_MM * 10.0).round() / 10.0;
        self.area.map(|area| Placement {
            page: self.number.into(),
            x_mm: rounded(area.x),
            y_mm: rounded(area.y),
            width_mm: rounded(area.width),
            height_mm: rounded(area.height),
        })
    }
}

fn shows(opened: &Opened, page: ObjectId, annotation: ObjectId) -> bool {
    let held = opened.document.get_dictionary(page);
    held.is_ok_and(|page| listed(&opened.document, page, b"Annots").contains(&annotation))
}

/// The page asked for by its number, or the last one.
fn chosen(opened: &Opened, asked: Option<u64>) -> Result<(u32, Page)> {
    let pages = opened.document.get_pages();
    let last = pages.keys().last().copied().unwrap_or_default();
    let number = match asked {
        Some(number) => u32::try_from(number).unwrap_or_default(),
        None => last,
    };
    let id = pages.get(&number).ok_or_else(|| match last {
        0 => unsignable("the PDF has no pages"),
        1 => unsignable("the PDF has one page"),
        last => unsignable(format!("the PDF has pages 1 to {last}")),
    })?;
    Ok((number, Page::read(&opened.document, *id)?))
}

/// The first area free of the others, going up from the lower right corner and then left.
fn free(taken: &[Area], (wide, high): (f64, f64), (width, height): (f64, f64)) -> Option<Area> {
    let side = MARGIN.min((wide - width) / 2.0);
    let foot = MARGIN.min((high - height) / 2.0);
    let lowest = high - foot - height;
    let mut area = Area { x: wide - side - width, y: lowest, width, height };
    while area.x >= side - 0.01 {
        match taken.iter().find(|other| area.meets(other)) {
            None if area.y >= foot - 0.01 => return Some(area),
            Some(other) if other.y - GAP - height >= foot => area.y = other.y - GAP - height,
            _ => area = Area { x: area.x - width - GAP, y: lowest, ..area },
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_pile_up_and_then_go_left_without_meeting() {
        let (page, stamp) = ((595.0, 842.0), (198.0, 60.0));
        let mut taken: Vec<Area> = Vec::new();
        while let Some(area) = free(&taken, page, stamp) {
            assert!(area.is_within(page.0, page.1));
            assert!(!taken.iter().any(|other| area.meets(other)));
            taken.push(area);
        }
        assert_eq!(taken.len(), 22);
        assert!(taken[1].y < taken[0].y && taken[1].x == taken[0].x);
    }

    #[test]
    fn a_page_smaller_than_the_stamp_has_no_place() {
        let area = free(&[], (100.0, 40.0), (90.0, 60.0));
        assert!(area.is_none_or(|area| !area.is_within(100.0, 40.0)));
    }
}
