//! Language-specific AST and manifest merger implementations.
//!
//! Each merger is gated behind a feature flag and provides language-aware
//! structural merging for a specific language or manifest format.
//!
//! Shared infrastructure (set merging, confidence scoring, test helpers) lives
//! in `common`, `confidence`, and `test_utils` — these are compiled when any
//! merger feature is active, not gated to a single language.

#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go"
))]
pub(crate) mod common;
#[cfg(any(
    feature = "rust",
    feature = "csharp",
    feature = "typescript",
    feature = "go",
    feature = "toml",
    feature = "json"
))]
pub(crate) mod confidence;
#[cfg(all(
    test,
    any(
        feature = "rust",
        feature = "csharp",
        feature = "typescript",
        feature = "go",
        feature = "toml",
        feature = "json"
    )
))]
pub(crate) mod test_utils;

#[cfg(feature = "rust")]
pub mod rust_merger;

#[cfg(feature = "csharp")]
pub mod csharp_merger;

#[cfg(feature = "typescript")]
pub mod typescript_merger;

#[cfg(feature = "go")]
pub mod go_merger;

#[cfg(feature = "toml")]
pub mod toml_merger;

#[cfg(feature = "json")]
pub mod json_merger;
