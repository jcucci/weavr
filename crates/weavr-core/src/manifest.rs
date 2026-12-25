//! Resolution manifest types for multi-file, hash-guarded agent workflows.
//!
//! These types define the structured resolution protocol shared across the CLI
//! (`weavr resolve`), TUI proposals, and MCP integrations. All types in this
//! module are pure data structures with deterministic validation and no I/O.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Current supported version of the multi-file resolution manifest schema.
pub const MANIFEST_VERSION: u32 = 1;

const fn default_manifest_version() -> u32 {
    MANIFEST_VERSION
}

/// Errors produced when validating a resolution manifest or input payload.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ManifestError {
    /// The manifest declares a schema version not supported by this build.
    #[error("unsupported manifest version {found} (supported: {supported})")]
    UnsupportedVersion {
        /// Version found in the manifest.
        found: u32,
        /// Supported schema version.
        supported: u32,
    },

    /// A hunk resolution specified a confidence value outside `0..=100`.
    #[error("hunk_id {hunk_id}: confidence {confidence} exceeds maximum of 100")]
    InvalidConfidence {
        /// Hunk identifier with the invalid confidence.
        hunk_id: u32,
        /// Provided confidence value.
        confidence: u8,
    },

    /// A multi-file manifest contains duplicate entries for the same path.
    #[error("duplicate file entry in manifest: {}", .0.display())]
    DuplicateFile(PathBuf),

    /// A file's resolution list contains duplicate entries for the same hunk ID.
    #[error("duplicate hunk_id {hunk_id} in resolutions")]
    DuplicateHunkId {
        /// Duplicated hunk identifier.
        hunk_id: u32,
    },
}

/// Strategy identifier accepted in resolution manifests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManifestStrategy {
    /// Accept left (`ours`/`HEAD`) content.
    Left,
    /// Accept right (`theirs`/`MERGE_HEAD`) content.
    Right,
    /// Combine both sides.
    Both,
    /// Apply explicit user/agent-provided content (`content` field required).
    Manual,
    /// Deterministic AST-based structural merge.
    Ast,
    /// AI-assisted resolution.
    Ai,
}

impl ManifestStrategy {
    /// Returns the canonical snake\_case string representation of this strategy.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Both => "both",
            Self::Manual => "manual",
            Self::Ast => "ast",
            Self::Ai => "ai",
        }
    }
}

impl fmt::Display for ManifestStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A single per-hunk resolution entry within a manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestHunkResolution {
    /// Target hunk identifier within the file.
    pub hunk_id: u32,
    /// Optional optimistic concurrency check matching
    /// [`ConflictHunk::content_hash_hex`](crate::ConflictHunk::content_hash_hex).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_hash: Option<String>,
    /// Resolution strategy to apply.
    pub strategy: ManifestStrategy,
    /// Explicit replacement text (required when `strategy` is [`ManifestStrategy::Manual`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// Optional confidence score (`0..=100`) supplied by the author or agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<u8>,
    /// Optional human-readable rationale explaining why this resolution was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

/// Per-file resolution entries within a [`ResolutionManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileManifest {
    /// Target file path.
    pub path: PathBuf,
    /// Per-hunk resolutions to apply to `path`.
    pub resolutions: Vec<ManifestHunkResolution>,
}

/// Versioned multi-file resolution manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolutionManifest {
    /// Schema version (defaults to [`MANIFEST_VERSION`]).
    #[serde(default = "default_manifest_version")]
    pub version: u32,
    /// Per-file resolution entries.
    pub files: Vec<FileManifest>,
}

impl ResolutionManifest {
    /// Validates manifest schema invariants without performing filesystem I/O.
    ///
    /// Checks:
    /// - `version == MANIFEST_VERSION`
    /// - No duplicate file paths
    /// - Within each file, no duplicate `hunk_id`s and all `confidence` values are `<= 100`
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestError`] describing the first invariant violation found.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.version != MANIFEST_VERSION {
            return Err(ManifestError::UnsupportedVersion {
                found: self.version,
                supported: MANIFEST_VERSION,
            });
        }

        let mut seen_paths = HashSet::with_capacity(self.files.len());
        for file in &self.files {
            if !seen_paths.insert(&file.path) {
                return Err(ManifestError::DuplicateFile(file.path.clone()));
            }
            validate_entries(&file.resolutions)?;
        }

        Ok(())
    }
}

/// Legacy single-file resolution list (`{ "resolutions": [...] }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SingleFileResolutions {
    /// Per-hunk resolutions applied to the target file(s).
    pub resolutions: Vec<ManifestHunkResolution>,
}

impl SingleFileResolutions {
    /// Validates resolution list invariants without performing filesystem I/O.
    ///
    /// Checks that there are no duplicate `hunk_id`s and that all `confidence`
    /// values are `<= 100`.
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestError`] describing the first invariant violation found.
    pub fn validate(&self) -> Result<(), ManifestError> {
        validate_entries(&self.resolutions)
    }
}

fn validate_entries(entries: &[ManifestHunkResolution]) -> Result<(), ManifestError> {
    let mut seen_ids = HashSet::with_capacity(entries.len());
    for entry in entries {
        if !seen_ids.insert(entry.hunk_id) {
            return Err(ManifestError::DuplicateHunkId {
                hunk_id: entry.hunk_id,
            });
        }
        if let Some(confidence) = entry.confidence {
            if confidence > 100 {
                return Err(ManifestError::InvalidConfidence {
                    hunk_id: entry.hunk_id,
                    confidence,
                });
            }
        }
    }
    Ok(())
}

/// Parsed resolution input supporting both multi-file manifests and legacy
/// single-file resolution maps.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawResolveInput")]
pub enum ResolveInput {
    /// Versioned multi-file manifest (`{ "version": 1, "files": [...] }`).
    Manifest(ResolutionManifest),
    /// Legacy single-file resolution list (`{ "resolutions": [...] }`).
    SingleFile(SingleFileResolutions),
}

impl ResolveInput {
    /// Returns `true` if any hunk resolution entry in the input uses `strategy`.
    #[must_use]
    pub fn uses_strategy(&self, strategy: ManifestStrategy) -> bool {
        match self {
            Self::Manifest(manifest) => manifest
                .files
                .iter()
                .flat_map(|f| f.resolutions.iter())
                .any(|e| e.strategy == strategy),
            Self::SingleFile(single) => single.resolutions.iter().any(|e| e.strategy == strategy),
        }
    }
}

impl Serialize for ResolveInput {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Manifest(manifest) => manifest.serialize(serializer),
            Self::SingleFile(single) => single.serialize(serializer),
        }
    }
}

/// Intermediate struct for deserializing [`ResolveInput`] with precise error messages.
#[derive(Deserialize)]
struct RawResolveInput {
    version: Option<u32>,
    files: Option<Vec<FileManifest>>,
    resolutions: Option<Vec<ManifestHunkResolution>>,
}

impl TryFrom<RawResolveInput> for ResolveInput {
    type Error = String;

    fn try_from(raw: RawResolveInput) -> Result<Self, Self::Error> {
        match (raw.files, raw.resolutions) {
            (Some(_), Some(_)) => {
                Err("resolutions JSON cannot specify both \"files\" and \"resolutions\"".into())
            }
            (None, None) => {
                Err("resolutions JSON must specify either \"files\" or \"resolutions\"".into())
            }
            (Some(files), None) => {
                let version = raw.version.unwrap_or(MANIFEST_VERSION);
                let manifest = ResolutionManifest { version, files };
                manifest.validate().map_err(|e| e.to_string())?;
                Ok(Self::Manifest(manifest))
            }
            (None, Some(resolutions)) => {
                if raw.version.is_some() {
                    return Err(
                        "\"version\" is only valid with multi-file \"files\" manifests, not single-file \"resolutions\"".into(),
                    );
                }
                let single = SingleFileResolutions { resolutions };
                single.validate().map_err(|e| e.to_string())?;
                Ok(Self::SingleFile(single))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_multi_file_manifest() {
        let json = r#"{
            "version": 1,
            "files": [
                {
                    "path": "src/lib.rs",
                    "resolutions": [
                        {
                            "hunk_id": 0,
                            "expected_hash": "a1b2c3d4e5f60708",
                            "strategy": "manual",
                            "content": "merged()",
                            "confidence": 92,
                            "rationale": "Preserved both error variants"
                        }
                    ]
                }
            ]
        }"#;

        let input: ResolveInput = serde_json::from_str(json).unwrap();
        let ResolveInput::Manifest(manifest) = input else {
            panic!("expected Manifest variant");
        };
        assert_eq!(manifest.version, 1);
        assert_eq!(manifest.files.len(), 1);
        assert_eq!(manifest.files[0].path, PathBuf::from("src/lib.rs"));
        let entry = &manifest.files[0].resolutions[0];
        assert_eq!(entry.hunk_id, 0);
        assert_eq!(entry.expected_hash.as_deref(), Some("a1b2c3d4e5f60708"));
        assert_eq!(entry.strategy, ManifestStrategy::Manual);
        assert_eq!(entry.content.as_deref(), Some("merged()"));
        assert_eq!(entry.confidence, Some(92));
        assert_eq!(
            entry.rationale.as_deref(),
            Some("Preserved both error variants")
        );
    }

    #[test]
    fn parse_multi_file_manifest_defaults_version() {
        let json = r#"{
            "files": [
                {
                    "path": "a.rs",
                    "resolutions": [{"hunk_id": 0, "strategy": "left"}]
                }
            ]
        }"#;
        let input: ResolveInput = serde_json::from_str(json).unwrap();
        let ResolveInput::Manifest(manifest) = input else {
            panic!("expected Manifest variant");
        };
        assert_eq!(manifest.version, MANIFEST_VERSION);
    }

    #[test]
    fn parse_legacy_single_file_with_metadata() {
        let json = r#"{
            "resolutions": [
                {
                    "hunk_id": 0,
                    "expected_hash": "0123456789abcdef",
                    "strategy": "right",
                    "confidence": 85,
                    "rationale": "Theirs is newer"
                }
            ]
        }"#;
        let input: ResolveInput = serde_json::from_str(json).unwrap();
        let ResolveInput::SingleFile(single) = input else {
            panic!("expected SingleFile variant");
        };
        assert_eq!(single.resolutions.len(), 1);
        assert_eq!(single.resolutions[0].strategy, ManifestStrategy::Right);
        assert_eq!(single.resolutions[0].confidence, Some(85));
        assert_eq!(
            single.resolutions[0].rationale.as_deref(),
            Some("Theirs is newer")
        );
    }

    #[test]
    fn reject_both_files_and_resolutions() {
        let json = r#"{
            "files": [],
            "resolutions": []
        }"#;
        let err = serde_json::from_str::<ResolveInput>(json)
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot specify both"), "{err}");
    }

    #[test]
    fn reject_neither_files_nor_resolutions() {
        let json = r"{}";
        let err = serde_json::from_str::<ResolveInput>(json)
            .unwrap_err()
            .to_string();
        assert!(err.contains("must specify either"), "{err}");
    }

    #[test]
    fn reject_unsupported_version() {
        let json = r#"{
            "version": 99,
            "files": []
        }"#;
        let err = serde_json::from_str::<ResolveInput>(json)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unsupported manifest version 99"), "{err}");
    }

    #[test]
    fn reject_version_on_single_file_format() {
        let json = r#"{
            "version": 99,
            "resolutions": []
        }"#;
        let err = serde_json::from_str::<ResolveInput>(json)
            .unwrap_err()
            .to_string();
        assert!(err.contains("\"version\" is only valid"), "{err}");
    }

    #[test]
    fn reject_confidence_above_100() {
        let json = r#"{
            "resolutions": [
                {"hunk_id": 0, "strategy": "left", "confidence": 101}
            ]
        }"#;
        let err = serde_json::from_str::<ResolveInput>(json)
            .unwrap_err()
            .to_string();
        assert!(err.contains("confidence 101 exceeds maximum"), "{err}");
    }

    #[test]
    fn reject_duplicate_files_in_manifest() {
        let json = r#"{
            "version": 1,
            "files": [
                {"path": "a.rs", "resolutions": []},
                {"path": "a.rs", "resolutions": []}
            ]
        }"#;
        let err = serde_json::from_str::<ResolveInput>(json)
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate file entry"), "{err}");
    }

    #[test]
    fn reject_duplicate_hunk_ids() {
        let json = r#"{
            "resolutions": [
                {"hunk_id": 0, "strategy": "left"},
                {"hunk_id": 0, "strategy": "right"}
            ]
        }"#;
        let err = serde_json::from_str::<ResolveInput>(json)
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate hunk_id 0"), "{err}");
    }

    #[test]
    fn uses_strategy_detects_across_formats() {
        let manifest: ResolveInput = serde_json::from_str(
            r#"{
                "version": 1,
                "files": [
                    {"path": "a.rs", "resolutions": [{"hunk_id": 0, "strategy": "left"}]},
                    {"path": "b.rs", "resolutions": [{"hunk_id": 0, "strategy": "ast"}]}
                ]
            }"#,
        )
        .unwrap();
        assert!(manifest.uses_strategy(ManifestStrategy::Ast));
        assert!(manifest.uses_strategy(ManifestStrategy::Left));
        assert!(!manifest.uses_strategy(ManifestStrategy::Ai));
    }

    #[test]
    fn serialize_roundtrip_manifest() {
        let manifest = ResolveInput::Manifest(ResolutionManifest {
            version: MANIFEST_VERSION,
            files: vec![FileManifest {
                path: PathBuf::from("src/main.rs"),
                resolutions: vec![ManifestHunkResolution {
                    hunk_id: 0,
                    expected_hash: Some("0123456789abcdef".into()),
                    strategy: ManifestStrategy::Left,
                    content: None,
                    confidence: Some(95),
                    rationale: Some("Keep local behavior".into()),
                }],
            }],
        });
        let json = serde_json::to_string(&manifest).unwrap();
        let parsed: ResolveInput = serde_json::from_str(&json).unwrap();
        assert_eq!(manifest, parsed);
    }
}
