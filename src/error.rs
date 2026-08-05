//! Définition des erreurs du langage Axiom

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    Parse(String),
    TypeError(String),
    Runtime(String),
    Io(String),
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Parse(msg) => write!(f, "Parse error: {}", msg),
            Error::TypeError(msg) => write!(f, "Type error: {}", msg),
            Error::Runtime(msg) => write!(f, "Runtime error: {}", msg),
            Error::Io(msg) => write!(f, "I/O error: {}", msg),
            Error::Other(msg) => write!(f, "Error: {}", msg),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

impl From<Box<bincode::ErrorKind>> for Error {
    fn from(e: Box<bincode::ErrorKind>) -> Self {
        Error::Other(e.to_string())
    }
}

impl From<tokio::sync::mpsc::error::SendError<crate::runtime::Value>> for Error {
    fn from(e: tokio::sync::mpsc::error::SendError<crate::runtime::Value>) -> Self {
        Error::Runtime(format!("Send error: {}", e))
    }
}

pub type Result<T> = std::result::Result<T, Error>;