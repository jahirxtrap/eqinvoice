use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::errors::{Result, unsignable};

pub const POINTS_PER_MM: f64 = 72.0 / 25.4;
const QUARTER: i64 = 90;

/// A box of a page as it is seen, in points from its top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    pub fn meets(&self, other: &Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    pub fn is_within(&self, width: f64, height: f64) -> bool {
        const SLACK: f64 = 0.01;
        self.x >= -SLACK
            && self.y >= -SLACK
            && self.x + self.width <= width + SLACK
            && self.y + self.height <= height + SLACK
    }
}

/// A page's visible box in its own units, and how it is turned to be seen.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub id: ObjectId,
    left: f64,
    bottom: f64,
    right: f64,
    top: f64,
    quarters: i64,
    unit: f64,
}

/// What a page says under a key, or the nodes above it when it says nothing.
fn inherited<'a>(document: &'a Document, page: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let mut node = page;
    let mut seen = HashSet::new();
    loop {
        if let Ok(found) = node.get_deref(key, document) {
            return Some(found);
        }
        let parent = node.get(b"Parent").and_then(Object::as_reference).ok()?;
        if !seen.insert(parent) {
            return None;
        }
        node = document.get_dictionary(parent).ok()?;
    }
}

/// A rectangle's corners, the lower left one first.
pub fn rectangle(document: &Document, held: &Object) -> Option<[f64; 4]> {
    let corners: Vec<f64> = held
        .as_array()
        .ok()?
        .iter()
        .filter_map(|corner| document.dereference(corner).ok()?.1.as_float_f64().ok())
        .filter(|corner| corner.is_finite())
        .collect();
    let [x1, y1, x2, y2] = corners.as_slice() else { return None };
    Some([x1.min(*x2), y1.min(*y2), x1.max(*x2), y1.max(*y2)])
}

impl Page {
    pub fn read(document: &Document, id: ObjectId) -> Result<Self> {
        let broken = || unsignable("the page does not say its size");
        let page = document.get_dictionary(id).map_err(|_| broken())?;
        let named = |key: &[u8]| rectangle(document, inherited(document, page, key)?);
        let whole = named(b"MediaBox").ok_or_else(broken)?;
        let seen = named(b"CropBox").unwrap_or(whole);
        let [left, bottom, right, top] = [
            whole[0].max(seen[0]),
            whole[1].max(seen[1]),
            whole[2].min(seen[2]),
            whole[3].min(seen[3]),
        ];
        if left >= right || bottom >= top {
            return Err(broken());
        }
        let turned = inherited(document, page, b"Rotate").and_then(|held| held.as_i64().ok());
        let unit = page.get_deref(b"UserUnit", document).and_then(Object::as_float_f64);
        Ok(Self {
            id,
            left,
            bottom,
            right,
            top,
            quarters: turned.unwrap_or(0).div_euclid(QUARTER).rem_euclid(4),
            unit: unit.ok().filter(|unit| unit.is_normal() && *unit > 0.0).unwrap_or(1.0),
        })
    }

    /// Its width and height as it is seen, in points.
    pub fn size(&self) -> (f64, f64) {
        let (width, height) = (self.right - self.left, self.top - self.bottom);
        match self.quarters {
            1 | 3 => (height * self.unit, width * self.unit),
            _ => (width * self.unit, height * self.unit),
        }
    }

    fn corner(&self, x: f64, y: f64) -> (f64, f64) {
        let (x, y) = (x / self.unit, y / self.unit);
        match self.quarters {
            0 => (self.left + x, self.top - y),
            1 => (self.left + y, self.bottom + x),
            2 => (self.right - x, self.bottom + y),
            _ => (self.right - y, self.top - x),
        }
    }

    /// The rectangle an area is, in the page's own units.
    pub fn rectangle(&self, area: &Area) -> [f64; 4] {
        let (x1, y1) = self.corner(area.x, area.y);
        let (x2, y2) = self.corner(area.x + area.width, area.y + area.height);
        [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)]
    }

    /// The area where a rectangle in the page's own units is seen.
    pub fn area(&self, [x1, y1, x2, y2]: [f64; 4]) -> Area {
        let (x, y, width, height) = match self.quarters {
            0 => (x1 - self.left, self.top - y2, x2 - x1, y2 - y1),
            1 => (y1 - self.bottom, x1 - self.left, y2 - y1, x2 - x1),
            2 => (self.right - x2, y1 - self.bottom, x2 - x1, y2 - y1),
            _ => (self.top - y2, self.right - x2, y2 - y1, x2 - x1),
        };
        let unit = self.unit;
        Area { x: x * unit, y: y * unit, width: width * unit, height: height * unit }
    }

    /// What turns a drawing so it is read upright on the page.
    pub fn upright(&self) -> [f32; 6] {
        match self.quarters {
            0 => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            1 => [0.0, 1.0, -1.0, 0.0, 0.0, 0.0],
            2 => [-1.0, 0.0, 0.0, -1.0, 0.0, 0.0],
            _ => [0.0, -1.0, 1.0, 0.0, 0.0, 0.0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(quarters: i64) -> Page {
        Page { id: (1, 0), left: 10.0, bottom: 20.0, right: 210.0, top: 320.0, quarters, unit: 2.0 }
    }

    #[test]
    fn an_area_is_the_same_once_it_is_a_rectangle_of_any_page() {
        let area = Area { x: 30.0, y: 40.0, width: 100.0, height: 50.0 };
        for quarters in 0..4 {
            let page = page(quarters);
            assert_eq!(page.area(page.rectangle(&area)), area);
            let (width, height) = page.size();
            assert_eq!(
                (width, height),
                if quarters % 2 == 0 { (400.0, 600.0) } else { (600.0, 400.0) }
            );
        }
    }

    #[test]
    fn the_seen_corner_is_the_pages_own_after_its_turn() {
        let corner = Area { x: 0.0, y: 0.0, width: 2.0, height: 2.0 };
        let expected = [
            [10.0, 319.0, 11.0, 320.0],
            [10.0, 20.0, 11.0, 21.0],
            [209.0, 20.0, 210.0, 21.0],
            [209.0, 319.0, 210.0, 320.0],
        ];
        for (quarters, rectangle) in (0..4).zip(expected) {
            assert_eq!(page(quarters).rectangle(&corner), rectangle);
        }
    }
}
