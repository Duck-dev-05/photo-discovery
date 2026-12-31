use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "code", content = "message", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppError {
    InvalidPath(String),
    NotFound(String),
    NotADirectory(String),
    PermissionDenied(String),
    DuplicateRoot(String),
    NestedRoot(String),
    ScanAlreadyRunning(String),
    NoScanTargets(String),
    UnsupportedFormat(String),
    Database(String),
    Internal(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::InvalidPath(m)
            | AppError::NotFound(m)
            | AppError::NotADirectory(m)
            | AppError::PermissionDenied(m)
            | AppError::DuplicateRoot(m)
            | AppError::NestedRoot(m)
            | AppError::ScanAlreadyRunning(m)
            | AppError::NoScanTargets(m)
            | AppError::UnsupportedFormat(m)
            | AppError::Database(m)
            | AppError::Internal(m) => write!(f, "{}", m),
        }
    }
}

impl std::error::Error for AppError {}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        AppError::Database(err.to_string())
    }
}
