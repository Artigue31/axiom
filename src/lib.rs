//! Surface de bibliothèque pour Axiom.

pub const AXIOM_VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod ast;
pub mod compiler;
pub mod error;
pub mod runtime;
pub mod tls;
pub mod trace;
pub mod type_checker;

#[cfg(feature = "jit")]
pub mod jit;
#[cfg(feature = "gpu")]
pub mod gpu;
