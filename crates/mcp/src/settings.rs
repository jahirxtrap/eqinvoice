use std::path::PathBuf;

use crate::errors::{Broken, Result};

const BOOK: &str = "EQINVOICE_BOOK";
const SIGNATURE: &str = "EQINVOICE_P12";
const PASSWORD: &str = "EQINVOICE_P12_PASSWORD";

/// Where the book and the signature are, as the environment says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub book: PathBuf,
    pub signature: PathBuf,
    pub password: String,
}

/// The settings a set of variables holds, naming whichever are missing.
pub fn read_settings(variable: impl Fn(&str) -> Option<String>) -> Result<Settings> {
    let present = |name: &str| variable(name).filter(|value| !value.is_empty());
    match (present(BOOK), present(SIGNATURE), present(PASSWORD)) {
        (Some(book), Some(signature), Some(password)) => {
            Ok(Settings { book: book.into(), signature: signature.into(), password })
        }
        _ => {
            let missing: Vec<_> = [BOOK, SIGNATURE, PASSWORD]
                .into_iter()
                .filter(|name| present(name).is_none())
                .collect();
            Err(Broken::SettingsMissing(format!(
                "The desk needs {} in its environment",
                missing.join(", ")
            )))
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
            _ => "secret",
        };
        Some(value.to_owned())
    }

    #[test]
    fn the_settings_name_whatever_is_missing() {
        let read = read_settings(|name| complete(name).filter(|_| name == BOOK));
        let said = read.unwrap_err().to_string();
        assert!(said.contains(SIGNATURE) && said.contains(PASSWORD) && !said.contains(BOOK));
        let blank = read_settings(|name| complete(name).map(|_| String::new()));
        assert!(blank.is_err());
    }

    #[test]
    fn complete_settings_say_where_the_book_and_the_signature_are() {
        let settings = read_settings(complete).unwrap();
        assert_eq!(settings.book, PathBuf::from("/book"));
        assert_eq!(settings.signature, PathBuf::from("/signature.p12"));
        assert_eq!(settings.password, "secret");
    }
}
