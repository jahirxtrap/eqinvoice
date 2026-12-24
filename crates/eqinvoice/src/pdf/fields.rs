use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string};

const SIGNATURE: &[u8] = b"Sig";
const MOST_NAME_BYTES: usize = 4096;

/// A field of a form where a signature goes, signed or not.
#[derive(Clone, Debug)]
pub struct SignatureField {
    pub id: ObjectId,
    pub name: String,
    pub widgets: Vec<ObjectId>,
    pub signature: Option<Dictionary>,
}

/// Every field of a document's form: the names taken and the signature fields in their order.
#[derive(Debug, Default)]
pub struct Fields {
    pub names: HashSet<String>,
    pub signatures: Vec<SignatureField>,
}

pub fn dictionary<'a>(
    document: &'a Document,
    holder: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Dictionary> {
    holder.get_deref(key, document).and_then(Object::as_dict).ok()
}

pub fn form(document: &Document) -> Option<&Dictionary> {
    dictionary(document, document.catalog().ok()?, b"AcroForm")
}

/// The numbers of the objects an array lists, whether it stands on its own or not.
pub fn listed(document: &Document, holder: &Dictionary, key: &[u8]) -> Vec<ObjectId> {
    let held = holder.get_deref(key, document).and_then(Object::as_array);
    held.map_or_else(
        |_| Vec::new(),
        |held| held.iter().filter_map(|item| item.as_reference().ok()).collect(),
    )
}

pub fn text(document: &Document, holder: &Dictionary, key: &[u8]) -> Option<String> {
    let held = decode_text_string(holder.get_deref(key, document).ok()?).ok()?;
    (!held.is_empty()).then_some(held)
}

struct Node {
    id: ObjectId,
    prefix: String,
    kind: Vec<u8>,
    signature: Option<Dictionary>,
}

impl Fields {
    pub fn read(document: &Document) -> Self {
        let mut fields = Self::default();
        let Some(form) = form(document) else { return fields };
        let mut seen = HashSet::new();
        let top = |id| Node { id, prefix: String::new(), kind: Vec::new(), signature: None };
        let mut left: Vec<Node> = listed(document, form, b"Fields").into_iter().map(top).collect();
        left.reverse();
        while let Some(node) = left.pop() {
            let Ok(held) = document.get_dictionary(node.id) else { continue };
            if !seen.insert(node.id) {
                continue;
            }
            let name = match (text(document, held, b"T"), node.prefix.is_empty()) {
                (Some(own), true) => own,
                (Some(own), false) => format!("{}.{own}", node.prefix),
                (None, _) => node.prefix,
            };
            if name.len() > MOST_NAME_BYTES {
                continue;
            }
            fields.names.insert(name.clone());
            let kind = held.get_deref(b"FT", document).and_then(Object::as_name);
            let kind = kind.map_or(node.kind, <[u8]>::to_vec);
            let signature = dictionary(document, held, b"V").cloned().or(node.signature);
            let (inner, widgets): (Vec<_>, Vec<_>) =
                listed(document, held, b"Kids").into_iter().partition(|kid| {
                    document.get_dictionary(*kid).is_ok_and(|kid| kid.has(b"T") || kid.has(b"Kids"))
                });
            let shown =
                |kid: &ObjectId| document.get_dictionary(*kid).is_ok_and(is_shown_as_widget);
            let widgets: Vec<_> = widgets.into_iter().filter(shown).collect();
            if inner.is_empty() && kind == SIGNATURE {
                fields.signatures.push(SignatureField {
                    id: node.id,
                    name: name.clone(),
                    widgets: if widgets.is_empty() { vec![node.id] } else { widgets },
                    signature: signature.clone(),
                });
            }
            left.extend(inner.into_iter().rev().map(|id| Node {
                id,
                prefix: name.clone(),
                kind: kind.clone(),
                signature: signature.clone(),
            }));
        }
        fields
    }

    pub fn signed(&self) -> impl Iterator<Item = &SignatureField> {
        self.signatures.iter().filter(|field| field.signature.is_some())
    }

    /// The first name of its kind no field has.
    pub fn free_name(&self) -> String {
        (1..)
            .map(|number| format!("Signature{number}"))
            .find(|name| !self.names.contains(name))
            .unwrap_or_default()
    }
}

/// The numbers of the objects a field is made of: itself, its widgets and those above it.
pub fn made_of(document: &Document, field: &SignatureField) -> HashSet<ObjectId> {
    let mut found = HashSet::new();
    let mut next = Some(field.id);
    while let Some(id) = next.filter(|id| found.insert(*id)) {
        let held = document.get_dictionary(id).and_then(|held| held.get(b"Parent"));
        next = held.and_then(Object::as_reference).ok();
    }
    found.extend(field.widgets.iter().filter(|widget| {
        document.get_dictionary(**widget).is_ok_and(|held| {
            let above = held.get(b"Parent").and_then(Object::as_reference);
            is_shown_as_widget(held) && above.is_ok_and(|above| above == field.id)
        })
    }));
    found
}

pub fn is_shown_as_widget(held: &Dictionary) -> bool {
    held.get(b"Subtype").and_then(Object::as_name).is_ok_and(|subtype| subtype == b"Widget")
}

/// The page each annotation is on.
pub fn annotated(document: &Document) -> HashMap<ObjectId, (u32, ObjectId)> {
    let mut found = HashMap::new();
    for (number, page) in document.get_pages() {
        let Ok(held) = document.get_dictionary(page) else { continue };
        for annotation in listed(document, held, b"Annots") {
            found.entry(annotation).or_insert((number, page));
        }
    }
    found
}
