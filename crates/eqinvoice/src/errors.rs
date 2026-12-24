use crate::codes::codes;

codes! {
    /// Why a signature cannot sign.
    CredentialProblem {
        Missing = "missing",
        Unreadable = "unreadable",
        OutOfDate = "out_of_date",
        NotForSigning = "not_for_signing",
        NotTheIssuers = "not_the_issuers",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The SRI could not be reached or failed on its side; the same voucher can be sent again.
    #[error("{0}")]
    SriUnavailable(String),
    /// The voucher does not satisfy the SRI's rules, or the document holds no voucher.
    #[error("{0}")]
    VoucherInvalid(String),
    /// The signature cannot sign, and `problem` says why.
    #[error("{reason}")]
    CredentialRefused { problem: CredentialProblem, reason: String },
    /// A logo, its typeface or a labels file does not read or cannot be drawn.
    #[error("{0}")]
    AssetInvalid(String),
    /// The PDF cannot be read, or cannot be signed as asked.
    #[error("{0}")]
    PdfRefused(String),
    /// The timestamping authority could not be reached or gave no timestamp; it can be asked again.
    #[error("{0}")]
    TimestampUnavailable(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid(reason: impl Into<String>) -> Error {
    Error::VoucherInvalid(reason.into())
}

pub(crate) fn unusable(reason: impl Into<String>) -> Error {
    Error::AssetInvalid(reason.into())
}

pub(crate) fn unavailable(reason: impl Into<String>) -> Error {
    Error::SriUnavailable(reason.into())
}

pub(crate) fn unsignable(reason: impl Into<String>) -> Error {
    Error::PdfRefused(reason.into())
}

pub(crate) fn unstamped(reason: impl Into<String>) -> Error {
    Error::TimestampUnavailable(reason.into())
}

pub(crate) fn refused(problem: CredentialProblem, reason: impl Into<String>) -> Error {
    Error::CredentialRefused { problem, reason: reason.into() }
}
