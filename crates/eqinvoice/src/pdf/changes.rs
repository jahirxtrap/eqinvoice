use std::collections::HashSet;

use lopdf::xref::XrefEntry;
use lopdf::{Dictionary, Document, Object, ObjectId};

use super::fields::{annotated, dictionary, is_shown_as_widget};
use super::verify::LaterChange;

static NOTHING: Object = Object::Null;
const MOST_PARENTS: usize = 32;
/// What a form says of how to draw the fields to fill in.
const DEFAULTS: [&[u8]; 3] = [b"DA", b"DR", b"NeedAppearances"];

/// What a part of a document is by the way that leads to it, which says what a change means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Role {
    Catalog,
    Content,
    Tags,
    /// A plain value that ties a part to its tags.
    TagIndex,
    /// A plain value that shows nothing.
    Note,
    Annotations,
    Annotation,
    Form,
    Fields,
    Field,
    /// A signature field that is still to be signed.
    Waiting,
    /// A signature field that a signature that holds took since.
    Signed,
    /// What signing puts on its own field.
    Stamp,
}

impl Role {
    fn change(self) -> LaterChange {
        match self {
            Self::Catalog | Self::Content | Self::Signed | Self::Note => LaterChange::Content,
            Self::Tags | Self::TagIndex => LaterChange::Tags,
            Self::Annotations | Self::Annotation => LaterChange::Annotations,
            Self::Form | Self::Fields | Self::Field | Self::Waiting => LaterChange::FormFields,
            Self::Stamp => LaterChange::Signatures,
        }
    }
}

struct Pair<'a> {
    role: Role,
    then: &'a Object,
    now: &'a Object,
}

/// A document as it was signed beside itself as it is now.
struct Comparison<'a> {
    then: &'a Document,
    now: &'a Document,
    signed: &'a HashSet<ObjectId>,
    /// The annotations its pages list, compared there and not from the tags that name them.
    placed: HashSet<ObjectId>,
    /// Whether a page has a field to fill in, which a reader may draw with the form's defaults.
    fillable: bool,
    left: Vec<Pair<'a>>,
    seen: HashSet<(Role, ObjectId, ObjectId)>,
    found: HashSet<LaterChange>,
}

fn resolved<'a>(document: &'a Document, object: &'a Object) -> (Option<ObjectId>, &'a Object) {
    document.dereference(object).unwrap_or((None, &NOTHING))
}

/// The object a reference leads to and where it starts, when the file has it and it does not read.
fn unread(document: &Document, object: &Object) -> Option<(ObjectId, Option<u32>)> {
    let mut held = object;
    for _ in 0..MOST_PARENTS {
        let id = held.as_reference().ok()?;
        held = match document.objects.get(&id) {
            Some(next) => next,
            None => {
                return match document.reference_table.get(id.0)? {
                    XrefEntry::Normal { offset, .. } => Some((id, Some(*offset))),
                    XrefEntry::Compressed { .. } => Some((id, None)),
                    XrefEntry::Free | XrefEntry::UnusableFree => None,
                };
            }
        };
    }
    held.as_reference().ok().map(|id| (id, None))
}

fn is_plain(held: &Object) -> bool {
    !matches!(held, Object::Array(_) | Object::Dictionary(_) | Object::Stream(_))
}

fn is_type(held: &Dictionary, names: &[&[u8]]) -> bool {
    held.get(b"Type").and_then(Object::as_name).is_ok_and(|name| names.contains(&name))
}

/// What a field or its widget says under a key, or the field above it.
fn of_field<'a>(document: &'a Document, field: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let mut held = field;
    for _ in 0..MOST_PARENTS {
        if let Ok(found) = held.get_deref(key, document) {
            return Some(found);
        }
        held = dictionary(document, held, b"Parent")?;
    }
    None
}

fn takes_signature(document: &Document, field: &Dictionary) -> bool {
    of_field(document, field, b"FT").and_then(|kind| kind.as_name().ok()) == Some(b"Sig")
}

fn is_signed(document: &Document, field: &Dictionary) -> bool {
    of_field(document, field, b"V").is_some_and(|value| value.as_dict().is_ok())
}

fn is_widget(held: &Dictionary) -> bool {
    is_shown_as_widget(held) || held.has(b"FT")
}

/// Whether a page shows a field that takes anything but a signature.
fn is_fillable(document: &Document) -> bool {
    document.page_iter().any(|page| {
        let annotations = document
            .get_dictionary(page)
            .and_then(|page| page.get_deref(b"Annots", document))
            .and_then(Object::as_array);
        annotations.is_ok_and(|held| {
            held.iter().any(|item| {
                resolved(document, item)
                    .1
                    .as_dict()
                    .is_ok_and(|held| is_widget(held) && !takes_signature(document, held))
            })
        })
    })
}

/// The role of what a dictionary holds under a key, or None for what no reader shows.
fn under(role: Role, held: &Dictionary, key: &[u8]) -> Option<Role> {
    let page = role == Role::Content && is_type(held, &[b"Page"]);
    let inner = match (role, key) {
        (Role::Catalog, b"DSS" | b"Metadata" | b"Extensions" | b"Version" | b"Perms") => {
            return None;
        }
        (Role::Catalog, b"StructTreeRoot" | b"MarkInfo") => Role::Tags,
        (Role::Catalog, b"AcroForm") => Role::Form,
        (Role::Catalog, _) => Role::Content,
        (Role::Content, b"Annots") if page => Role::Annotations,
        (Role::Content, b"LastModified") if page => Role::Note,
        (Role::Content, b"ITXT") if is_type(held, &[b"Pages"]) => Role::Note,
        (Role::Content, b"StructParents" | b"Tabs") if page => Role::TagIndex,
        (Role::Form, b"SigFlags") => Role::Note,
        (Role::Form, b"Fields") => Role::Fields,
        (Role::Field | Role::Waiting | Role::Signed, b"Kids") => Role::Fields,
        (Role::Field | Role::Waiting | Role::Signed, b"Parent") => Role::Field,
        (Role::Field | Role::Waiting | Role::Signed | Role::Annotation, b"StructParent") => {
            Role::TagIndex
        }
        (Role::Field | Role::Waiting, b"Rect") => Role::Content,
        (Role::Field | Role::Waiting | Role::Annotation, b"P") => Role::Content,
        (Role::Signed, b"V" | b"AP" | b"AS" | b"F" | b"M" | b"MK") => Role::Stamp,
        (Role::Signed, _) => Role::Content,
        (role, _) => role,
    };
    Some(inner)
}

impl<'a> Comparison<'a> {
    fn push(&mut self, role: Role, then: &'a Object, now: &'a Object) {
        self.left.push(Pair { role, then, now });
    }

    fn run(mut self) -> HashSet<LaterChange> {
        while let Some(Pair { role, then, now }) = self.left.pop() {
            let (was, is) = (unread(self.then, then), unread(self.now, now));
            if was != is || is.is_some_and(|(_, start)| start.is_none()) {
                self.found.insert(LaterChange::Content);
                continue;
            }
            let ((then_id, then), (now_id, now)) =
                (resolved(self.then, then), resolved(self.now, now));
            if let (Some(then_id), Some(now_id)) = (then_id, now_id) {
                let elsewhere =
                    role == Role::Tags && then_id == now_id && self.placed.contains(&now_id);
                if elsewhere || !self.seen.insert((role, then_id, now_id)) {
                    continue;
                }
            }
            self.compare(role, now_id, then, now);
        }
        self.found
    }

    fn compare(&mut self, role: Role, id: Option<ObjectId>, then: &'a Object, now: &'a Object) {
        let plain = is_plain(then) && is_plain(now);
        let role = match role {
            Role::Annotations | Role::Fields => return self.lists(role, then, now),
            Role::Note if plain => return,
            Role::Note | Role::TagIndex if !plain => Role::Content,
            role => role,
        };
        match (then, now) {
            (Object::Dictionary(then), Object::Dictionary(now)) => {
                self.dictionaries(self.settled(role, id, then, now), then, now, &[]);
            }
            (Object::Stream(then), Object::Stream(now)) => {
                if then.content != now.content {
                    self.found.insert(role.change());
                }
                self.dictionaries(role, &then.dict, &now.dict, &[b"Length"]);
            }
            (Object::Array(then), Object::Array(now)) if then.len() == now.len() => {
                for (then, now) in then.iter().zip(now) {
                    self.push(role, then, now);
                }
            }
            (Object::Null, Object::Dictionary(now)) if role == Role::Form => {
                self.push(Role::Fields, &NOTHING, now.get(b"Fields").unwrap_or(&NOTHING));
                self.push(Role::Form, &NOTHING, now.get(b"XFA").unwrap_or(&NOTHING));
            }
            (Object::String(then, _), Object::String(now, _)) if then == now => {}
            (Object::Integer(whole), Object::Real(real))
            | (Object::Real(real), Object::Integer(whole))
                if *whole as f64 == *real => {}
            (then, now) if then == now => {}
            _ => {
                self.found.insert(role.change());
            }
        }
    }

    /// The role of a dictionary; what it says of itself never lowers what the way to it says.
    fn settled(
        &self,
        role: Role,
        id: Option<ObjectId>,
        then: &Dictionary,
        now: &Dictionary,
    ) -> Role {
        if role == Role::Catalog {
            return role;
        }
        if [then, now].iter().any(|held| is_type(held, &[b"Page", b"Pages"])) {
            return Role::Content;
        }
        let field = match role {
            Role::Field => true,
            Role::Annotation => is_widget(then) || is_widget(now),
            _ => return role,
        };
        let holds = id.is_some_and(|id| self.signed.contains(&id));
        match field {
            true if !takes_signature(self.then, then) => Role::Field,
            true if is_signed(self.then, then) => Role::Content,
            true if holds && is_signed(self.now, now) => Role::Signed,
            true => Role::Waiting,
            false => role,
        }
    }

    fn dictionaries(
        &mut self,
        role: Role,
        then: &'a Dictionary,
        now: &'a Dictionary,
        ignored: &[&[u8]],
    ) {
        let added = now.iter().filter(|(key, _)| !then.has(key));
        for (key, _) in then.iter().chain(added) {
            let unused = role == Role::Form && !self.fillable && DEFAULTS.contains(&key.as_slice());
            if unused || ignored.contains(&key.as_slice()) {
                continue;
            }
            let Some(inner) = under(role, then, key) else { continue };
            let (then, now) = (then.get(key), now.get(key));
            self.push(inner, then.unwrap_or(&NOTHING), now.unwrap_or(&NOTHING));
        }
    }

    /// Two lists of annotations or fields, matched by the objects they name.
    fn lists(&mut self, role: Role, then: &'a Object, now: &'a Object) {
        let items = |held: &'a Object| match held {
            Object::Array(items) => Some(items.as_slice()),
            Object::Null => Some(&[][..]),
            _ => None,
        };
        let (Some(then), Some(now)) = (items(then), items(now)) else {
            self.found.insert(LaterChange::Content);
            return;
        };
        let named = |items: &'a [Object]| -> Vec<ObjectId> {
            items.iter().filter_map(|item| item.as_reference().ok()).collect()
        };
        let direct = |items: &'a [Object]| -> Vec<&'a Object> {
            items.iter().filter(|item| item.as_reference().is_err()).collect()
        };
        let (listed, relisted) = (named(then), named(now));
        let before: HashSet<ObjectId> = listed.iter().copied().collect();
        let after: HashSet<ObjectId> = relisted.iter().copied().collect();
        for item in now {
            if item.as_reference().is_ok_and(|id| before.contains(&id)) {
                let inner = if role == Role::Fields { Role::Field } else { Role::Annotation };
                self.push(inner, item, item);
            }
        }
        for id in after.difference(&before) {
            let change = match self.now.get_object(*id) {
                Ok(Object::Dictionary(held))
                    if self.signed.contains(id)
                        && (role == Role::Fields || is_shown_as_widget(held)) =>
                {
                    LaterChange::Signatures
                }
                Ok(Object::Dictionary(held)) if role == Role::Fields || is_widget(held) => {
                    LaterChange::FormFields
                }
                Ok(Object::Dictionary(_)) => LaterChange::Annotations,
                Ok(_) | Err(_) => LaterChange::Content,
            };
            self.found.insert(change);
        }
        for id in before.difference(&after) {
            let signed = |held| takes_signature(self.then, held) && is_signed(self.then, held);
            let change = match self.then.get_dictionary(*id) {
                Ok(held) if signed(held) => LaterChange::Content,
                _ => role.change(),
            };
            self.found.insert(change);
        }
        let kept = listed.iter().filter(|id| after.contains(id));
        let still = relisted.iter().filter(|id| before.contains(id));
        if direct(then) != direct(now) || !kept.eq(still) {
            self.found.insert(role.change());
        }
    }
}

/// What changed in a document since the revision a signature covers, given its fields now signed.
pub fn since(then: &Document, now: &Document, signed: &HashSet<ObjectId>) -> Vec<LaterChange> {
    let mut comparison = Comparison {
        then,
        now,
        signed,
        placed: annotated(then).into_keys().collect(),
        fillable: is_fillable(then) || is_fillable(now),
        left: Vec::new(),
        seen: HashSet::new(),
        found: HashSet::new(),
    };
    let (Ok(then), Ok(now)) = (then.trailer.get(b"Root"), now.trailer.get(b"Root")) else {
        return vec![LaterChange::Content];
    };
    comparison.push(Role::Catalog, then, now);
    let found = comparison.run();
    LaterChange::ALL.iter().copied().filter(|change| found.contains(change)).collect()
}
