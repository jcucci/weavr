//! Rust AST merger — structural merge for Rust source code.
//!
//! Uses `syn` for parsing and preserves verbatim formatting for pure disjoint
//! additions (falling back to `prettyplease` when structural re-emission is
//! required). Handles use-statement dedup, disjoint top-level items, `impl`
//! block methods, `struct` fields, `enum` variants, `match` arms, and struct
//! literal initializers.

mod format;
mod identity;
mod impl_merge;
mod intra_merge;
mod item_merge;
mod parse;
mod tokens;
mod use_merge;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::Path;

use syn::Item;
use weavr_core::{ConflictHunk, Language};

use crate::error::AstError;
use crate::mergers::confidence::compute_mixed_confidence;
use crate::{AstMergeResult, AstMerger};

use self::format::format_items;
use self::identity::ItemIdentity;
use self::item_merge::{merge_three_way, merge_two_way};
use self::parse::{parse_fragment, ParsedFragment};

/// AST-based merger for Rust source code.
///
/// Parses conflict hunks with `syn`, merges at the item or intra-declaration
/// level, and preserves original formatting on pure disjoint additions while
/// using `prettyplease` for deterministic structural re-emission.
#[derive(Debug, Default)]
pub struct RustMerger;

impl RustMerger {
    /// Creates a new `RustMerger`.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl AstMerger for RustMerger {
    fn supported_languages(&self) -> &[Language] {
        &[Language::Rust]
    }

    fn supports(&self, _path: &Path, language: Language) -> bool {
        language == Language::Rust
    }

    fn try_merge(&self, hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
        if hunk.is_multi_sided() {
            return Ok(None);
        }

        // Stage 1: Top-level item parsing (uses, functions, structs, enums, impls, etc.)
        if let (ParsedFragment::Items(left), ParsedFragment::Items(right)) = (
            parse_fragment(&hunk.left.text),
            parse_fragment(&hunk.right.text),
        ) {
            let base = hunk
                .base
                .as_ref()
                .and_then(|b| match parse_fragment(&b.text) {
                    ParsedFragment::Items(items) => Some(items),
                    ParsedFragment::Unparsable => None,
                });

            // Fast path: pure disjoint non-`use` top-level additions with empty/absent base.
            // Preserve verbatim source text so multi-line formatting, method chains, and
            // comments are never altered by prettyplease round-tripping.
            if let Some(verbatim) =
                try_verbatim_disjoint_items(hunk, base.as_deref(), &left, &right)
            {
                return Ok(Some(verbatim));
            }

            let merged = if let Some(ref base_items) = base {
                merge_three_way(base_items, &left, &right)?
            } else {
                merge_two_way(&left, &right)?
            };

            return match merged {
                Some(result) => {
                    let content = format_items(&result.items)?;
                    Ok(Some(AstMergeResult {
                        content,
                        confidence: result.confidence,
                        description: result.description,
                    }))
                }
                None => Ok(None),
            };
        }

        // Stage 2: Intra-declaration fragment merging (struct fields, enum variants,
        // match arms, struct literals, and compound boundary-spanning hunks).
        intra_merge::try_merge_intra_declaration(hunk)
    }
}

/// Preserves original source formatting verbatim when both sides consist solely
/// of disjoint non-`use` top-level items (with no base items to delete/modify).
fn try_verbatim_disjoint_items(
    hunk: &ConflictHunk,
    base: Option<&[Item]>,
    left: &[Item],
    right: &[Item],
) -> Option<AstMergeResult> {
    let base_empty = base.is_none_or(<[Item]>::is_empty)
        && hunk.base.as_ref().is_none_or(|b| b.text.trim().is_empty());
    if !base_empty {
        return None;
    }

    let has_use = left
        .iter()
        .chain(right.iter())
        .any(|item| matches!(item, Item::Use(_)));
    if has_use {
        return None;
    }

    if left.is_empty() && right.is_empty() {
        return None;
    }

    let left_clean = hunk.left.text.trim_end_matches('\n');
    let right_clean = hunk.right.text.trim_end_matches('\n');
    let has_base = hunk.base.is_some();

    if left.is_empty() {
        return Some(AstMergeResult {
            content: right_clean.to_string(),
            confidence: compute_mixed_confidence(false, false, has_base),
            description: "Merged disjoint Rust items".to_string(),
        });
    }
    if right.is_empty() {
        return Some(AstMergeResult {
            content: left_clean.to_string(),
            confidence: compute_mixed_confidence(false, false, has_base),
            description: "Merged disjoint Rust items".to_string(),
        });
    }

    // Require strictly disjoint, internally unique identities across both sides
    let mut seen = HashSet::with_capacity(left.len() + right.len());
    for item in left.iter().chain(right.iter()) {
        if !seen.insert(ItemIdentity::from_item(item)) {
            return None;
        }
    }

    let content = if right_clean.starts_with('\n') {
        format!("{left_clean}\n{right_clean}")
    } else {
        format!("{left_clean}\n\n{right_clean}")
    };

    Some(AstMergeResult {
        content,
        confidence: compute_mixed_confidence(false, false, has_base),
        description: if has_base {
            "Three-way merged disjoint Rust items".to_string()
        } else {
            "Merged disjoint Rust items".to_string()
        },
    })
}
