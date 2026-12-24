use std::ops::Range;

use lopdf::{
    Dictionary, Document, EncryptionState, IncrementalDocument, LoadOptions, Object, ObjectId,
    Permissions, StringFormat, dictionary,
};

use super::fields::{Fields, dictionary as held, form};
use super::keys::Hash;
use crate::errors::{Error, Result, unsignable};

const HEADER: &[u8] = b"%PDF-";
const MOST_OBJECTS: u32 = 8_388_607;
const ID_BYTES: usize = 16;
const NO_CHANGES: i64 = 1;
const SIGNATURES_ONLY_APPENDED: i64 = 3;
/// A number as wide as any the signed ranges take, put in place before they are known.
const RANGE: i64 = 9_999_999_999;
const RANGE_DIGITS: usize = 10;

fn unreadable(broken: lopdf::Error) -> Error {
    match broken {
        lopdf::Error::InvalidPassword => {
            unsignable("the PDF opens with a password: none was given, or it is not that one")
        }
        lopdf::Error::UnsupportedSecurityHandler(_) => {
            unsignable("the PDF is encrypted for certain people or by a product, not by a password")
        }
        other => unsignable(format!("the file is no PDF, or it is damaged: {other}")),
    }
}

pub fn open(bytes: &[u8], password: Option<&str>) -> Result<Document> {
    let options = LoadOptions { password: password.map(str::to_owned), ..Default::default() };
    let document = Document::load_mem_with_options(bytes, options).map_err(unreadable)?;
    match document.is_encrypted() {
        true => Err(unreadable(lopdf::Error::InvalidPassword)),
        false => Ok(document),
    }
}

/// Whether the password is the one that lifts every restriction.
fn owns(document: &Document, state: &EncryptionState, password: Option<&str>) -> bool {
    let mut locked = Document::new();
    let Ok(encrypted) = state.encode() else { return false };
    let encrypted = locked.add_object(encrypted);
    locked.trailer.set("Encrypt", encrypted);
    if let Ok(id) = document.trailer.get(b"ID") {
        locked.trailer.set("ID", id.clone());
    }
    locked.authenticate_owner_password(password.unwrap_or_default()).is_ok()
}

/// How far a certification lets a document change, when it has one.
fn certified(document: &Document) -> Option<i64> {
    let permissions = held(document, document.catalog().ok()?, b"Perms")?;
    let signature = held(document, permissions, b"DocMDP")?;
    let references = signature.get_deref(b"Reference", document).ok()?.as_array().ok()?;
    let first = document.dereference(references.first()?).ok()?.1.as_dict().ok()?;
    let level = held(document, first, b"TransformParams")
        .and_then(|parameters| parameters.get_deref(b"P", document).ok()?.as_i64().ok());
    Some(level.unwrap_or(2))
}

/// A document read to be signed, once nothing in it forbids it.
pub struct Opened {
    pub document: Document,
    pub fields: Fields,
}

impl Opened {
    pub fn read(bytes: &[u8], password: Option<&str>, field: Option<&str>) -> Result<Self> {
        let document = open(bytes, password)?;
        let repaired = document.xref_recovery.is_some() || document.xref_start == 0;
        if !bytes.starts_with(HEADER) || repaired || document.max_id > MOST_OBJECTS {
            return Err(unsignable(
                "the PDF has damaged parts a reader repairs as it can: open it, save it as a new \
                 PDF and sign that one",
            ));
        }
        let fields = Fields::read(&document);
        if form(&document).is_some_and(|form| form.has(b"XFA")) {
            return Err(unsignable(
                "the PDF is an XFA form, which only some readers draw: print it to a new PDF and \
                 sign that one",
            ));
        }
        let opened = Self { document, fields };
        opened.allowed(password, field)?;
        Ok(opened)
    }

    fn allowed(&self, password: Option<&str>, field: Option<&str>) -> Result<()> {
        if let Some(state) = &self.document.encryption_state {
            let granted = state.permissions();
            let needed = match field {
                Some(_) => granted.intersects(Permissions::FILLABLE | Permissions::ANNOTABLE),
                None => granted.contains(Permissions::MODIFIABLE | Permissions::ANNOTABLE),
            };
            if !needed && !owns(&self.document, state, password) {
                return Err(unsignable(
                    "the PDF's restrictions do not allow signing it without its owner's password",
                ));
            }
        }
        match (certified(&self.document), field) {
            (Some(NO_CHANGES), _) => Err(unsignable(
                "the PDF is certified by its author to never change, so another signature would \
                 void theirs",
            )),
            (Some(_), None) => Err(unsignable(format!(
                "the PDF is certified by its author, who only lets its own signature fields be \
                 signed: {}",
                self.open_fields_said()
            ))),
            _ => Ok(()),
        }
    }

    /// The names of the signature fields still to be signed.
    pub fn open_fields(&self) -> Vec<String> {
        let open = self.fields.signatures.iter().filter(|field| field.signature.is_none());
        open.map(|field| field.name.clone()).collect()
    }

    pub fn open_fields_said(&self) -> String {
        match self.open_fields() {
            open if open.is_empty() => "it has none left to sign".to_owned(),
            open => format!("give one of them as the field: {}", open.join(", ")),
        }
    }
}

/// The changes one signature or preview adds after a document's own bytes.
pub struct Update {
    held: IncrementalDocument,
    root: ObjectId,
}

fn changing(broken: lopdf::Error) -> Error {
    unsignable(format!("the PDF's structure cannot take a signature: {broken}"))
}

impl Update {
    /// An update after the bytes, which start with the document's own.
    pub fn after(bytes: Vec<u8>, document: Document) -> Result<Self> {
        let root = document.trailer.get(b"Root").and_then(Object::as_reference);
        let root = root.map_err(changing)?;
        Ok(Self { held: IncrementalDocument::create_from(bytes, document), root })
    }

    pub fn last_number(&self) -> u32 {
        self.held.new_document.max_id
    }

    pub fn add(&mut self, object: impl Into<Object>) -> ObjectId {
        self.held.new_document.add_object(object)
    }

    /// Objects already numbered after the last one.
    pub fn take(&mut self, objects: impl IntoIterator<Item = (ObjectId, Object)>) {
        for (id, object) in objects {
            self.held.new_document.max_id = self.held.new_document.max_id.max(id.0);
            self.held.new_document.set_object(id, object);
        }
    }

    pub fn edited(&mut self, id: ObjectId) -> Result<&mut Dictionary> {
        self.held.opt_clone_object_to_new_document(id).map_err(changing)?;
        self.held.new_document.get_dictionary_mut(id).map_err(changing)
    }

    pub fn catalog(&mut self) -> Result<&mut Dictionary> {
        self.edited(self.root)
    }

    /// The object adds a reference to the list it has under a key, wherever that list is.
    fn list(&mut self, holder: ObjectId, key: &[u8], item: ObjectId) -> Result<()> {
        let apart = match self.edited(holder)?.get(key) {
            Ok(Object::Reference(id)) => Some(*id),
            _ => None,
        };
        let stored = apart.filter(|id| self.held.get_prev_documents().has_object(*id));
        let listed = match stored {
            Some(id) => {
                self.held.opt_clone_object_to_new_document(id).map_err(changing)?;
                self.held.new_document.get_object_mut(id).map_err(changing)?
            }
            None => {
                let holder = self.edited(holder)?;
                if apart.is_some() || !holder.has(key) {
                    holder.set(key, Object::Array(Vec::new()));
                }
                holder.get_mut(key).map_err(changing)?
            }
        };
        if listed.is_null() {
            *listed = Object::Array(Vec::new());
        }
        listed.as_array_mut().map_err(changing)?.push(item.into());
        Ok(())
    }

    /// The page shows an annotation.
    pub fn annotate(&mut self, page: ObjectId, annotation: ObjectId) -> Result<()> {
        self.list(page, b"Annots", annotation)
    }

    /// The document's form, on its own object from here on.
    fn form(&mut self) -> Result<ObjectId> {
        let held = match self.catalog()?.get(b"AcroForm") {
            Ok(Object::Reference(id)) => return Ok(*id),
            Ok(Object::Dictionary(held)) => held.clone(),
            _ => Dictionary::new(),
        };
        let id = self.add(held);
        self.catalog()?.set("AcroForm", id);
        Ok(id)
    }

    /// The form says it holds signatures, a new field among them if there is one.
    pub fn enroll(&mut self, field: Option<ObjectId>) -> Result<()> {
        let form = self.form()?;
        if let Some(field) = field {
            self.list(form, b"Fields", field)?;
        }
        let form = self.edited(form)?;
        let flags = form.get(b"SigFlags").and_then(Object::as_i64).unwrap_or_default();
        form.set("SigFlags", flags | SIGNATURES_ONLY_APPENDED);
        Ok(())
    }

    /// The rights a Reader-enabled document grants, which any change voids, are left out.
    pub fn drop_usage_rights(&mut self) -> Result<()> {
        let previous = self.held.get_prev_documents();
        let catalog = previous.catalog().map_err(changing)?;
        let Some(permissions) = held(previous, catalog, b"Perms") else { return Ok(()) };
        let mut kept = permissions.clone();
        let dropped = [kept.remove(b"UR"), kept.remove(b"UR3")];
        if dropped.iter().any(Option::is_some) {
            self.catalog()?.set("Perms", kept);
        }
        Ok(())
    }

    /// The whole file, named by what it holds and by a seed of its own.
    pub fn written(mut self, seed: &[u8]) -> Result<Vec<u8>> {
        let previous = self.held.get_prev_documents();
        let digest = Hash::Sha256.of(&[self.held.get_prev_documents_bytes(), seed]);
        let named = Object::String(digest[..ID_BYTES].to_vec(), StringFormat::Hexadecimal);
        let first = match previous.trailer.get_deref(b"ID", previous).and_then(Object::as_array) {
            Ok(id) => id.first().cloned(),
            Err(_) if previous.was_encrypted() => None,
            Err(_) => Some(named.clone()),
        };
        let trailer = &mut self.held.new_document.trailer;
        let mut kept = Dictionary::new();
        for key in ["Root", "Info", "Prev"] {
            if let Ok(value) = trailer.get(key.as_bytes()) {
                kept.set(key, value.clone());
            }
        }
        if let Some(first) = first {
            kept.set("ID", vec![first, named]);
        }
        *trailer = kept;
        let mut written = Vec::new();
        self.held.save_to(&mut written).map_err(|broken| unsignable(broken.to_string()))?;
        written.push(b'\n');
        Ok(written)
    }
}

/// A signature's place in the form, with the room its bytes will take left empty.
pub fn reserved(room: usize) -> Dictionary {
    dictionary! {
        "Type" => "Sig",
        "Filter" => "Adobe.PPKLite",
        "SubFilter" => "ETSI.CAdES.detached",
        "ByteRange" => vec![0.into(), RANGE.into(), RANGE.into(), RANGE.into()],
        "Contents" => Object::String(vec![0; room], StringFormat::Hexadecimal),
    }
}

/// Where a file waits for its signature, once the ranges it covers are written on it.
pub struct Gap {
    /// The room between the angle brackets.
    inside: Range<usize>,
}

fn found(within: &[u8], wanted: &[u8]) -> Option<usize> {
    within.windows(wanted.len()).position(|held| held == wanted)
}

impl Gap {
    /// The only gap written after the document's own bytes.
    pub fn open(file: &mut [u8], from: usize, room: usize) -> Result<Self> {
        let lost = || unsignable("the signature found no place in the PDF");
        let range = format!("/ByteRange[0 {RANGE} {RANGE} {RANGE}]");
        let ranges = from + found(&file[from..], range.as_bytes()).ok_or_else(lost)?;
        let opening = b"/Contents<";
        let inside = ranges + found(&file[ranges..], opening).ok_or_else(lost)? + opening.len();
        let inside = inside..inside + 2 * room;
        if file.get(inside.end) != Some(&b'>') {
            return Err(lost());
        }
        let after = inside.end + 1;
        let numbers = [inside.start - 1, after, file.len() - after]
            .map(|number| format!("{number:<RANGE_DIGITS$}"));
        let written = format!("/ByteRange[0 {}]", numbers.join(" "));
        file.get_mut(ranges..ranges + range.len())
            .filter(|held| held.len() == written.len())
            .ok_or_else(lost)?
            .copy_from_slice(written.as_bytes());
        Ok(Self { inside })
    }

    /// What the signature covers: everything around it.
    pub fn covered<'a>(&self, file: &'a [u8]) -> [&'a [u8]; 2] {
        [&file[..self.inside.start - 1], &file[self.inside.end + 1..]]
    }

    pub fn fill(&self, file: &mut [u8], signature: &[u8]) -> Result<()> {
        let written: Vec<u8> = signature
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 0xF])
            .map(|digit| b"0123456789ABCDEF"[usize::from(digit)])
            .collect();
        let room = &mut file[self.inside.clone()];
        if written.len() > room.len() {
            return Err(unsignable("the signature and its timestamp are longer than their room"));
        }
        room[..written.len()].copy_from_slice(&written);
        Ok(())
    }
}
