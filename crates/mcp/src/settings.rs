use std::path::PathBuf;

use crate::errors::{Broken, Result};

const BOOK: &str = "EQINVOICE_BOOK";
const SIGNATURE: &str = "EQINVOICE_P12";
const PASSWORD: &str = "EQINVOICE_P12_PASSWORD";
const TIMESTAMPS: &str = "EQINVOICE_TSA";

/// Where the signature is and what opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureFile {
    pub path: PathBuf,
    pub password: String,
}

/// What the environment says, each part asked for by the work that needs it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    book: Option<String>,
    signature: Option<String>,
    password: Option<String>,
    /// The address of the authority that says when a PDF was signed, if there is one.
    pub timestamps: Option<String>,
}

fn missing(needed: &[(&str, &Option<String>)]) -> Broken {
    let absent = needed.iter().filter(|(_, held)| held.is_none()).map(|(name, _)| *name);
    let absent = absent.collect::<Vec<_>>().join(", ");
    Broken::SettingsMissing(format!("The desk needs {absent} in its environment"))
}

/// The settings a set of variables holds; a blank one is not there.
pub fn read_settings(variable: impl Fn(&str) -> Option<String>) -> Settings {
    let present = |name: &str| variable(name).filter(|value| !value.is_empty());
    Settings {
        book: present(BOOK),
        signature: present(SIGNATURE),
        password: present(PASSWORD),
        timestamps: present(TIMESTAMPS),
    }
}

impl Settings {
    /// What issuing vouchers takes: the book and the signature.
    pub fn issuing(&self) -> Result<(PathBuf, SignatureFile)> {
        let needed = [(BOOK, &self.book), (SIGNATURE, &self.signature), (PASSWORD, &self.password)];
        match (&self.book, self.signing()) {
            (Some(book), Ok(signature)) => Ok((book.into(), signature)),
            _ => Err(missing(&needed)),
        }
    }

    /// What signing a PDF takes: the signature alone.
    pub fn signing(&self) -> Result<SignatureFile> {
        match (&self.signature, &self.password) {
            (Some(path), Some(password)) => {
                Ok(SignatureFile { path: path.into(), password: password.clone() })
            }
            _ => Err(missing(&[(SIGNATURE, &self.signature), (PASSWORD, &self.password)])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete(name: &str) -> Option<String> {
        let value = match name {
            BOOK => "/book",
            SIGNATURE => "/signature.p12",
            TIMESTAMPS => "https://tsa.example",
            _ => "secret",
        };
        Some(value.to_owned())
    }

    #[test]
    fn the_settings_name_whatever_is_missing() {
        let settings = read_settings(|name| complete(name).filter(|_| name == BOOK));
        let said = settings.issuing().unwrap_err().to_string();
        assert!(said.contains(SIGNATURE) && said.contains(PASSWORD) && !said.contains(BOOK));
        let blank = read_settings(|name| complete(name).map(|_| String::new()));
        assert!(blank.issuing().is_err() && blank.signing().is_err());
        assert_eq!(blank.timestamps, None);
    }

    #[test]
    fn complete_settings_say_where_the_book_and_the_signature_are() {
        let settings = read_settings(complete);
        let signature =
            SignatureFile { path: "/signature.p12".into(), password: "secret".to_owned() };
        assert_eq!(settings.issuing().unwrap(), (PathBuf::from("/book"), signature));
        assert_eq!(settings.timestamps.as_deref(), Some("https://tsa.example"));
    }

    #[test]
    fn a_pdf_is_signed_without_a_book() {
        let settings = read_settings(|name| complete(name).filter(|_| name != BOOK));
        settings.signing().unwrap();
        let said = settings.issuing().unwrap_err().to_string();
        assert!(said.contains(BOOK) && !said.contains(SIGNATURE));
    }
}
