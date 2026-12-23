use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use eqinvoice::ride::{ImageLogo, Logo, MarkLogo, NAME_GAP, NAME_SIZE};
use eqinvoice::{
    AnyVoucher, Buyer, Environment, Message, VoucherKind, read_voucher, voucher_number,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;

use crate::errors::{Result, absent};
use crate::model::{Draft, Filed, KeptDraft, Profile, Sizing, Standing, StandingField, renumbered};

const PROFILE: &str = "profile.json";
const EXTRA: &str = "extra.json";
const CLIENTS: &str = "clients";
const DRAFTS: &str = "drafts";
const VOUCHERS: &str = "vouchers";
const BRAND: &str = "brand";
const SIGNED: &str = "signed.xml";
const AUTHORIZED: &str = "authorized.xml";
const REFUSED: &str = "refused.json";
const TAKEN: &str = "taken.json";
const REPLACED: &str = "replaced.json";
const PRINTED: &str = "printed.pdf";
const DATA: &str = "json";
const PREVIEW: &str = "pdf";
const TYPEFACE: &str = "ttf";
const MARK: &str = "mark.svg";
const NAME: &str = "name.svg";
const SIZING: &str = "lockup.json";
const PICTURES: [&str; 2] = ["logo.png", "logo.jpg"];
const NEVER_IN_A_NAME: [char; 9] = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

fn write(path: &Path, content: &[u8]) -> Result<()> {
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder)?;
    let mut written = NamedTempFile::new_in(folder)?;
    written.write_all(content)?;
    written.persist(path).map_err(|failed| failed.error)?;
    Ok(())
}

fn keep(path: &Path, held: &impl Serialize) -> Result<()> {
    write(path, &serde_json::to_vec_pretty(held)?)
}

fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(content) => Ok(Some(serde_json::from_slice(&content)?)),
        Err(missing) if missing.kind() == ErrorKind::NotFound => Ok(None),
        Err(broken) => Err(broken.into()),
    }
}

/// What a folder holds, sorted by name; nothing if it is not there.
fn entries(folder: &Path) -> Result<Vec<PathBuf>> {
    let listed = match fs::read_dir(folder) {
        Ok(listed) => listed,
        Err(missing) if missing.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(broken) => return Err(broken.into()),
    };
    let mut found = listed.map(|entry| Ok(entry?.path())).collect::<Result<Vec<_>>>()?;
    found.sort();
    Ok(found)
}

fn files(folder: &Path, extension: &str) -> Result<Vec<PathBuf>> {
    let mut found = entries(folder)?;
    found.retain(|path| path.extension().is_some_and(|held| held == extension));
    Ok(found)
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn existing(path: PathBuf) -> Option<PathBuf> {
    path.is_file().then_some(path)
}

/// Whether a name stays inside the folder it is asked in, on every system.
fn plain(name: &str) -> bool {
    name.contains(char::is_alphanumeric)
        && !name.contains(|held: char| held.is_control() || NEVER_IN_A_NAME.contains(&held))
}

/// One issuer's folder: its profile, its clients, its drafts and its vouchers.
#[derive(Clone, Debug)]
pub struct Book {
    root: PathBuf,
}

/// The series a voucher takes its number from.
#[derive(Clone, Copy, Debug)]
pub struct Series<'a> {
    pub environment: Environment,
    pub kind: VoucherKind,
    pub establishment: &'a str,
    pub point: &'a str,
}

impl<'a> Series<'a> {
    pub fn of(voucher: &'a AnyVoucher) -> Self {
        let held = voucher.numbered();
        Self {
            environment: held.environment,
            kind: held.kind,
            establishment: &held.establishment,
            point: &held.point,
        }
    }
}

impl Book {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn profile(&self) -> Result<Profile> {
        load(&self.root.join(PROFILE))?
            .ok_or_else(|| absent("The book has no issuer yet: configure it first"))
    }

    pub fn keep_profile(&self, profile: &Profile) -> Result<()> {
        keep(&self.root.join(PROFILE), profile)
    }

    /// The fields every new draft of their kinds carries; none in a book that keeps none.
    pub fn extra_fields(&self) -> Result<Vec<StandingField>> {
        Ok(load(&self.root.join(EXTRA))?.unwrap_or_default())
    }

    pub fn keep_extra_fields(&self, fields: &[StandingField]) -> Result<()> {
        keep(&self.root.join(EXTRA), &fields)
    }

    fn client_file(&self, identification: &str) -> Result<PathBuf> {
        if !plain(identification) {
            return Err(absent(format!("No client {identification} in the book")));
        }
        Ok(self.root.join(CLIENTS).join(format!("{identification}.{DATA}")))
    }

    pub fn client(&self, identification: &str) -> Result<Buyer> {
        load(&self.client_file(identification)?)?
            .ok_or_else(|| absent(format!("No client {identification} in the book")))
    }

    pub fn clients(&self) -> Result<Vec<Buyer>> {
        let listed = files(&self.root.join(CLIENTS), DATA)?;
        listed.iter().filter_map(|path| load(path).transpose()).collect()
    }

    pub fn keep_client(&self, buyer: &Buyer) -> Result<()> {
        let identification = buyer.identification.as_deref().unwrap_or_default();
        keep(&self.client_file(identification)?, buyer)
    }

    pub fn forget_client(&self, identification: &str) -> Result<()> {
        let path = existing(self.client_file(identification)?)
            .ok_or_else(|| absent(format!("No client {identification} in the book")))?;
        Ok(fs::remove_file(path)?)
    }

    fn draft_file(&self, identifier: &str, extension: &str) -> Result<PathBuf> {
        if !plain(identifier) {
            return Err(absent(format!("No draft {identifier} in the book")));
        }
        Ok(self.root.join(DRAFTS).join(format!("{identifier}.{extension}")))
    }

    pub fn draft(&self, identifier: &str) -> Result<Draft> {
        load::<KeptDraft>(&self.draft_file(identifier, DATA)?)?
            .map(Draft::from)
            .ok_or_else(|| absent(format!("No draft {identifier} in the book")))
    }

    /// Every draft, the oldest first.
    pub fn drafts(&self) -> Result<Vec<Draft>> {
        let listed = files(&self.root.join(DRAFTS), DATA)?;
        let mut held = listed
            .iter()
            .filter_map(|path| load::<KeptDraft>(path).transpose())
            .map(|draft| draft.map(Draft::from))
            .collect::<Result<Vec<_>>>()?;
        held.sort_by_key(|draft| draft.created_at);
        Ok(held)
    }

    pub fn keep_draft(&self, draft: &Draft, preview: &[u8]) -> Result<()> {
        write(&self.draft_file(&draft.identifier, PREVIEW)?, preview)?;
        keep(&self.draft_file(&draft.identifier, DATA)?, draft)
    }

    pub fn preview(&self, identifier: &str) -> Result<PathBuf> {
        self.draft_file(identifier, PREVIEW)
    }

    pub fn discard_draft(&self, identifier: &str) -> Result<()> {
        let held = existing(self.draft_file(identifier, DATA)?)
            .ok_or_else(|| absent(format!("No draft {identifier} in the book")))?;
        fs::remove_file(held)?;
        remove(&self.draft_file(identifier, PREVIEW)?)
    }

    fn shelf(&self, environment: Environment, kind: VoucherKind) -> PathBuf {
        self.root.join(VOUCHERS).join(environment.code()).join(kind.code())
    }

    fn folder(&self, voucher: &AnyVoucher) -> PathBuf {
        let held = voucher.numbered();
        self.shelf(held.environment, held.kind).join(held.number())
    }

    /// The sequential after the highest one the series took.
    pub fn next_sequential(&self, series: Series) -> Result<u64> {
        let prefix = format!("{}-{}-", series.establishment, series.point);
        let taken = entries(&self.shelf(series.environment, series.kind))?
            .into_iter()
            .filter(|path| path.is_dir())
            .filter_map(|path| name_of(&path).strip_prefix(&prefix)?.parse::<u64>().ok())
            .max();
        Ok(taken.unwrap_or_default() + 1)
    }

    /// The next sequential, taken for good by creating its folder.
    pub fn reserve(&self, series: Series) -> Result<u64> {
        let shelf = self.shelf(series.environment, series.kind);
        fs::create_dir_all(&shelf)?;
        loop {
            let sequential = self.next_sequential(series)?;
            let number = voucher_number(series.establishment, series.point, sequential);
            match fs::create_dir(shelf.join(number)) {
                Ok(()) => return Ok(sequential),
                Err(taken) if taken.kind() == ErrorKind::AlreadyExists => {}
                Err(broken) => return Err(broken.into()),
            }
        }
    }

    pub fn release(&self, voucher: &AnyVoucher) -> Result<()> {
        Ok(fs::remove_dir(self.folder(voucher))?)
    }

    pub fn keep_signed(&self, voucher: &AnyVoucher, document: &[u8]) -> Result<()> {
        write(&self.folder(voucher).join(SIGNED), document)
    }

    pub fn keep_authorized(
        &self,
        voucher: &AnyVoucher,
        record: &str,
        printed: &[u8],
    ) -> Result<()> {
        let folder = self.folder(voucher);
        write(&folder.join(PRINTED), printed)?;
        write(&folder.join(AUTHORIZED), record.as_bytes())
    }

    pub fn keep_refused(&self, voucher: &AnyVoucher, messages: &[Message]) -> Result<()> {
        keep(&self.folder(voucher).join(REFUSED), &messages)
    }

    /// The number kept for good with the SRI's word that it was taken; its document goes.
    pub fn keep_taken(&self, voucher: &AnyVoucher, messages: &[Message]) -> Result<()> {
        let folder = self.folder(voucher);
        keep(&folder.join(TAKEN), &messages)?;
        remove(&folder.join(SIGNED))
    }

    pub fn keep_replaced(&self, voucher: &AnyVoucher, numbers: &[String]) -> Result<()> {
        keep(&self.folder(voucher).join(REPLACED), &numbers)
    }

    /// The numbers the SRI held as taken before this voucher went out under its own.
    pub fn replaced(&self, voucher: &AnyVoucher) -> Result<Vec<String>> {
        Ok(load(&self.folder(voucher).join(REPLACED))?.unwrap_or_default())
    }

    pub fn signed_document(&self, voucher: &AnyVoucher) -> Result<Vec<u8>> {
        Ok(fs::read(self.folder(voucher).join(SIGNED))?)
    }

    pub fn filed(
        &self,
        environment: Environment,
        kind: VoucherKind,
        number: &str,
    ) -> Result<Filed> {
        let unknown = || absent(format!("No {kind} {number} in the {environment} environment"));
        if !plain(number) {
            return Err(unknown());
        }
        let folder = self.shelf(environment, kind).join(number);
        if folder.join(TAKEN).is_file() {
            return Err(absent(format!(
                "The SRI already had {kind} {number} under another access key; nothing went out \
                 with it"
            )));
        }
        let signed = existing(folder.join(SIGNED)).ok_or_else(unknown)?;
        let voucher = read_voucher(&fs::read(&signed)?)?;
        let authorized = existing(folder.join(AUTHORIZED));
        let refused: Option<Vec<Message>> = load(&folder.join(REFUSED))?;
        let replaced = self.replaced(&voucher)?;
        let standing = match (&authorized, &refused) {
            (Some(_), _) => Standing::Authorized,
            (None, Some(_)) => Standing::Refused,
            (None, None) => Standing::Pending,
        };
        Ok(Filed {
            voucher,
            standing,
            signed,
            authorized,
            printed: existing(folder.join(PRINTED)),
            messages: refused.unwrap_or_default(),
            renumbered: renumbered(number, &replaced),
            replaced,
        })
    }

    pub fn vouchers(&self, environment: Environment) -> Result<Vec<Filed>> {
        let mut found = Vec::new();
        for kind in VoucherKind::ALL {
            for folder in entries(&self.shelf(environment, *kind))? {
                if folder.join(SIGNED).is_file() {
                    found.push(self.filed(environment, *kind, &name_of(&folder))?);
                }
            }
        }
        Ok(found)
    }

    pub fn logo(&self) -> Result<Option<Logo>> {
        let brand = self.root.join(BRAND);
        let font = files(&brand, TYPEFACE)?.into_iter().next();
        let mark = (existing(brand.join(MARK)), existing(brand.join(NAME)), font);
        if let (Some(mark), Some(name), Some(font)) = mark {
            let sizing: Sizing = load(&brand.join(SIZING))?.unwrap_or_default();
            return Ok(Some(Logo::Mark(MarkLogo {
                mark,
                name,
                font,
                name_size: sizing.name_size.unwrap_or(NAME_SIZE),
                gap: sizing.gap.unwrap_or(NAME_GAP),
            })));
        }
        let picture = PICTURES.iter().find_map(|name| existing(brand.join(name)));
        Ok(picture.map(|path| Logo::Image(ImageLogo { path, one_ink_path: None })))
    }
}

/// The file gone, whether or not it was there.
fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(broken) if broken.kind() != ErrorKind::NotFound => Err(broken.into()),
        _ => Ok(()),
    }
}
