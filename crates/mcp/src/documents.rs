use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use eqinvoice::Credential;
use eqinvoice::pdf::{
    PdfSignature, Placement, SignatureRequest, Signer, TimestampAuthority, is_preview, preview,
    sign_preview, verify,
};
use jiff::ZonedDateTime;
use schemars::JsonSchema;
use serde::Serialize;
use tempfile::NamedTempFile;

use crate::errors::{Broken, Result, refused};

const PREVIEW: &str = "-preview";
const SIGNED: &str = "-signed";
const EXTENSION: &str = "pdf";
const MOST_NAMES: usize = 1000;

/// What signing documents works with: the signature, whoever says the time, and the clock.
pub struct Documents {
    pub signature: Box<dyn Fn() -> Result<Credential> + Send + Sync>,
    pub timestamps: Option<String>,
    pub clock: Box<dyn Fn() -> ZonedDateTime + Send + Sync>,
}

/// A PDF as it will look once signed, waiting for the user to approve it.
#[derive(Debug, PartialEq, Serialize, JsonSchema)]
pub struct PreviewedPdf {
    /// The path of the preview to show the user, which sign_pdf takes once approved.
    pub preview: PathBuf,
    /// Whose signature it will carry.
    pub signer: Signer,
    /// Where its stamp goes, or none for a signature with no stamp.
    pub placement: Option<Placement>,
    pub pages: u64,
    /// The name of the field the signature takes.
    pub field: String,
    /// The signature fields the PDF came with and nobody has signed.
    pub open_fields: Vec<String>,
    /// How many signatures it already has.
    pub signatures: u64,
    /// Whether an authority will say when it was signed.
    pub timestamped: bool,
}

/// A PDF signed, beside its original.
#[derive(Debug, PartialEq, Serialize, JsonSchema)]
pub struct SignedPdf {
    pub document: PathBuf,
    pub signature: PdfSignature,
}

/// What a PDF's signatures say, without asking anyone whether a certificate was revoked.
#[derive(Debug, PartialEq, Serialize, JsonSchema)]
pub struct VerifiedPdf {
    /// Whether it is only a preview, which nobody signed.
    pub preview: bool,
    pub signatures: Vec<PdfSignature>,
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path)
        .map_err(|missing| refused(format!("{} could not be read: {missing}", path.display())))
}

fn name_of(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// A name without what an earlier step added to it, numbered or not.
fn without<'a>(name: &'a str, added: &str) -> &'a str {
    let numbered = |rest: &str| match rest.strip_prefix('-') {
        Some(number) => !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit()),
        None => rest.is_empty(),
    };
    match name.rsplit_once(added) {
        Some((before, rest)) if !before.is_empty() && numbered(rest) => before,
        _ => name,
    }
}

/// A new file beside another, under the first free name; only a preview is ever replaced.
fn beside(original: &Path, name: &str, added: &str, content: &[u8]) -> Result<PathBuf> {
    let original = std::path::absolute(original)?;
    let folder = original.parent().unwrap_or(&original);
    let failed = |broken: std::io::Error| {
        refused(format!("nothing could be written in {}: {broken}", folder.display()))
    };
    let mut written = NamedTempFile::new_in(folder).map_err(failed)?;
    written.write_all(content).map_err(failed)?;
    let held = fs::metadata(&original).map_err(failed)?.permissions();
    if !held.readonly() {
        written.as_file().set_permissions(held).map_err(failed)?;
    }
    for number in 1..=MOST_NAMES {
        let again = if number == 1 { String::new() } else { format!("-{number}") };
        let path = folder.join(format!("{name}{added}{again}.{EXTENSION}"));
        if added == PREVIEW && fs::read(&path).is_ok_and(|held| is_preview(&held)) {
            written.persist(&path).map_err(|held| failed(held.error))?;
            return Ok(path);
        }
        written = match written.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(held) if held.error.kind() == ErrorKind::AlreadyExists => held.file,
            Err(held) => return Err(failed(held.error)),
        };
    }
    Err(refused(format!("{} has too many files of that name", folder.display())))
}

impl Documents {
    fn authority(&self) -> Result<Option<TimestampAuthority>> {
        let address = self.timestamps.as_deref();
        Ok(address.map(TimestampAuthority::new).transpose()?)
    }

    /// The PDF as it will look once signed, beside it; it signs nothing.
    pub fn preview(
        &self,
        document: &Path,
        request: &SignatureRequest,
        password: Option<&str>,
    ) -> Result<PreviewedPdf> {
        let authority = self.authority()?;
        let credential = (self.signature)()?;
        let made = preview(&read(document)?, request, &credential, &(self.clock)(), password)?;
        let path = beside(document, &name_of(document), PREVIEW, &made.document)?;
        Ok(PreviewedPdf {
            preview: path,
            signer: made.signer,
            placement: made.placement,
            pages: made.pages,
            field: made.field,
            open_fields: made.open_fields,
            signatures: made.signatures,
            timestamped: authority.is_some(),
        })
    }

    /// The original of an approved preview, signed in a new file; the preview goes.
    pub fn sign(&self, approved: &Path, password: Option<&str>) -> Result<SignedPdf> {
        let authority = self.authority()?;
        let credential = (self.signature)()?;
        let shown = read(approved)?;
        let signed =
            sign_preview(&shown, &credential, &(self.clock)(), password, authority.as_ref())?;
        let name = name_of(approved);
        let name = without(without(&name, PREVIEW), SIGNED);
        let document = beside(approved, name, SIGNED, &signed)?;
        fs::remove_file(approved).ok();
        let own = verify(&signed, password, &[])?.into_iter().find(|held| held.covers_document);
        let signature = own.ok_or_else(|| Broken::Refused("the signature is lost".to_owned()))?;
        Ok(SignedPdf { document, signature })
    }

    /// Every signature of a PDF, trusting only the authorities whose certificates are given.
    pub fn verify(
        &self,
        document: &Path,
        password: Option<&str>,
        authorities: &[PathBuf],
    ) -> Result<VerifiedPdf> {
        let trusted = authorities.iter().map(|path| read(path)).collect::<Result<Vec<_>>>()?;
        let held = read(document)?;
        Ok(VerifiedPdf {
            preview: is_preview(&held),
            signatures: verify(&held, password, &trusted)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use eqinvoice::pdf::Integrity;
    use eqinvoice::simulated_credential;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_name_loses_only_what_a_step_added() {
        for (name, added, expected) in [
            ("deal-preview", PREVIEW, "deal"),
            ("deal-preview-2", PREVIEW, "deal"),
            ("deal-previewed", PREVIEW, "deal-previewed"),
            ("deal.v2-signed-13", SIGNED, "deal.v2"),
            ("deal-signed-by-ana", SIGNED, "deal-signed-by-ana"),
            ("deal-signed-", SIGNED, "deal-signed-"),
            ("-signed", SIGNED, "-signed"),
            ("contrato-ñ", PREVIEW, "contrato-ñ"),
        ] {
            assert_eq!(without(name, added), expected);
        }
    }

    const AGREEMENT: &[u8] = include_bytes!("../../eqinvoice/tests/fixtures/pdf/agreement.pdf");

    fn documents() -> Documents {
        Documents {
            signature: Box::new(|| Ok(simulated_credential("Ana Pérez")?)),
            timestamps: None,
            clock: Box::new(ZonedDateTime::now),
        }
    }

    fn a_folder() -> (TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let agreement = folder.path().join("deal.pdf");
        fs::write(&agreement, AGREEMENT).unwrap();
        (folder, agreement)
    }

    fn names(folder: &TempDir) -> Vec<String> {
        let held = fs::read_dir(folder.path()).unwrap();
        let mut names: Vec<_> =
            held.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn an_approved_preview_becomes_a_signed_file_beside_an_untouched_original() {
        let (folder, agreement) = a_folder();
        let documents = documents();
        let request = SignatureRequest::default();
        let shown = documents.preview(&agreement, &request, None).unwrap();
        assert_eq!((shown.signer.name.as_str(), shown.timestamped), ("Ana Pérez", false));
        let again = documents.preview(&agreement, &request, None).unwrap();
        assert_eq!(names(&folder), ["deal-preview.pdf", "deal.pdf"]);
        assert!(documents.verify(&again.preview, None, &[]).unwrap().preview);

        let signed = documents.sign(&again.preview, None).unwrap();
        assert_eq!(names(&folder), ["deal-signed.pdf", "deal.pdf"]);
        assert_eq!(fs::read(&agreement).unwrap(), AGREEMENT);
        assert_eq!(signed.signature.integrity, Integrity::Intact);
        let held = documents.verify(&signed.document, None, &[]).unwrap();
        assert_eq!((held.preview, held.signatures), (false, vec![signed.signature]));

        let second = documents.preview(&signed.document, &request, None).unwrap();
        documents.sign(&second.preview, None).unwrap();
        assert_eq!(names(&folder), ["deal-signed-2.pdf", "deal-signed.pdf", "deal.pdf"]);
    }

    #[test]
    fn a_file_of_the_users_is_never_replaced_nor_signed_unseen() {
        let (folder, agreement) = a_folder();
        let documents = documents();
        let own = folder.path().join("deal-preview.pdf");
        fs::write(&own, AGREEMENT).unwrap();
        let shown = documents.preview(&agreement, &SignatureRequest::default(), None).unwrap();
        assert_eq!(fs::read(&own).unwrap(), AGREEMENT);
        assert!(shown.preview.ends_with("deal-preview-2.pdf"));
        assert!(matches!(documents.sign(&agreement, None), Err(Broken::Library(_))));
        let nowhere = documents.sign(&folder.path().join("none.pdf"), None);
        assert!(matches!(nowhere, Err(Broken::Refused(_))));
        assert_eq!(names(&folder), ["deal-preview-2.pdf", "deal-preview.pdf", "deal.pdf"]);
    }

    #[test]
    fn a_pdf_is_verified_without_a_signature_of_ones_own() {
        let (_folder, agreement) = a_folder();
        let unset = || Err(Broken::SettingsMissing("no signature".into()));
        let documents = Documents { signature: Box::new(unset), ..documents() };
        assert_eq!(documents.verify(&agreement, None, &[]).unwrap().signatures, []);
        let refused = documents.preview(&agreement, &SignatureRequest::default(), None);
        assert!(matches!(refused, Err(Broken::SettingsMissing(_))));
    }
}
