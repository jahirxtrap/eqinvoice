/// Why the desk did not do what it was asked, in words for the client.
#[derive(Debug, thiserror::Error)]
pub enum Broken {
    /// The desk will not do it, and says why.
    #[error("{0}")]
    Refused(String),
    /// The SRI held every number tried under other access keys; nothing went out.
    #[error("{0}")]
    NumbersTaken(String),
    /// The book holds nothing under that name.
    #[error("{0}")]
    NotInBook(String),
    /// The environment does not say where the book or the signature is.
    #[error("{0}")]
    SettingsMissing(String),
    #[error(transparent)]
    Library(#[from] eqinvoice::Error),
    #[error("The book could not be read or written: {0}")]
    Disk(#[from] std::io::Error),
    #[error("The book holds a file that does not read: {0}")]
    Data(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Broken>;

pub(crate) fn refused(reason: impl Into<String>) -> Broken {
    Broken::Refused(reason.into())
}

pub(crate) fn absent(reason: impl Into<String>) -> Broken {
    Broken::NotInBook(reason.into())
}
