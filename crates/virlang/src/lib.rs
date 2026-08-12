//! Pest-based compiler for bounded Virgil and Felix declarations.

pub mod compiler;
pub mod error;
pub mod manifest;

mod validate;

pub use compiler::{AuthorPlane, CompileOptions, LanguageProfile, compile};
pub use error::{CompileError, SourceLocation};
pub use manifest::{
    Capability, DeclarationKind, FieldValue, MANIFEST_SCHEMA_VERSION, ManifestDeclaration,
    VirlangManifest,
};
