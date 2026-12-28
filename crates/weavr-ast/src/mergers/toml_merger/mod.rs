//! TOML manifest and configuration structural merger (`Cargo.toml`, `.weavr.toml`, etc.).
//!
//! Performs deterministic recursive key-level 2-way and 3-way table merging using
//! the workspace `toml` crate with zero C dependencies.
//!
//! Safety guarantees:
//! - Preserves verbatim formatting on pure disjoint key or section additions.
//! - Keeps bare key-value hunks (e.g., inside `[dependencies]`) inline so no
//!   spurious `[table]` section headers corrupt the enclosing section.
//! - Bails out cleanly (`Ok(None)`) on conflicting scalar values, differing arrays,
//!   duplicate keys, mixed section-header boundaries, or unparsable TOML.

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::Path;

use toml::{Table, Value};
use weavr_core::{ConflictHunk, Language};

use crate::error::AstError;
use crate::mergers::confidence::compute_manifest_confidence;
use crate::{AstMergeResult, AstMerger};

/// Structural merger for TOML manifests and configuration files.
#[derive(Debug, Default)]
pub struct TomlMerger;

impl TomlMerger {
    /// Creates a new `TomlMerger`.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl AstMerger for TomlMerger {
    fn supported_languages(&self) -> &[Language] {
        &[Language::Toml]
    }

    fn supports(&self, _path: &Path, language: Language) -> bool {
        language == Language::Toml
    }

    fn try_merge(&self, hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
        if hunk.is_multi_sided() {
            return Ok(None);
        }

        let Some(left_table) = parse_toml_table(&hunk.left.text) else {
            return Ok(None);
        };
        let Some(right_table) = parse_toml_table(&hunk.right.text) else {
            return Ok(None);
        };
        if left_table.is_empty() && right_table.is_empty() {
            return Ok(None);
        }

        let base_table = match &hunk.base {
            Some(b) => {
                let Some(parsed) = parse_toml_table(&b.text) else {
                    return Ok(None);
                };
                Some(parsed)
            }
            None => None,
        };

        // Determine whether this hunk operates on bare key-value entries inside an
        // existing `[section]` or on top-level `[section]` tables.
        let Some(allow_section_headers) = determine_section_header_mode(hunk) else {
            return Ok(None);
        };

        // Fast path: pure disjoint additions with absent/empty base — preserve verbatim text.
        if let Some(verbatim) = try_verbatim_disjoint_toml(
            hunk,
            base_table.as_ref(),
            &left_table,
            &right_table,
            allow_section_headers,
        ) {
            return Ok(Some(verbatim));
        }

        // Recursive 2-way or 3-way table merge
        let mut has_nested = false;
        let merged = if let Some(ref base) = base_table {
            merge_tables_three_way(base, &left_table, &right_table, &mut has_nested)
        } else {
            merge_tables_two_way(&left_table, &right_table, &mut has_nested)
        };

        let Some(merged_table) = merged else {
            return Ok(None);
        };

        if merged_table == left_table && merged_table == right_table {
            return Ok(None);
        }

        let content = if allow_section_headers {
            format_toml_document(&merged_table)?
        } else {
            let indent = detect_indent(if hunk.left.text.trim().is_empty() {
                &hunk.right.text
            } else {
                &hunk.left.text
            });
            format_toml_bare_entries(&merged_table, indent)
        };

        let confidence = compute_manifest_confidence(has_nested, base_table.is_some());
        let description = match (base_table.is_some(), has_nested) {
            (true, true) => "Three-way merged nested TOML tables".to_string(),
            (true, false) => "Three-way merged TOML keys".to_string(),
            (false, true) => "Merged nested TOML tables".to_string(),
            (false, false) => "Merged TOML keys".to_string(),
        };

        Ok(Some(AstMergeResult {
            content,
            confidence,
            description,
        }))
    }
}

fn determine_section_header_mode(hunk: &ConflictHunk) -> Option<bool> {
    let left_has_headers = has_section_headers(&hunk.left.text);
    let right_has_headers = has_section_headers(&hunk.right.text);
    let base_has_headers = hunk
        .base
        .as_ref()
        .is_some_and(|b| has_section_headers(&b.text));

    if !left_has_headers && !right_has_headers && !base_has_headers {
        return Some(false);
    }

    let non_empty_start_with_headers = [
        hunk.left.text.as_str(),
        hunk.right.text.as_str(),
        hunk.base.as_ref().map_or("", |b| b.text.as_str()),
    ]
    .into_iter()
    .filter(|s| !s.trim().is_empty())
    .all(starts_with_section_header);

    if non_empty_start_with_headers || hunk.context.before.is_empty() {
        // Guard against re-parenting bare `key = value` lines after the hunk:
        // emitting or re-ordering `[section]` headers would silently move trailing
        // bare entries into whichever table appears last in the merged output.
        if after_context_starts_with_bare_entry(&hunk.context.after) {
            return None;
        }
        Some(true)
    } else {
        // Mixing bare entries and `[section]` headers mid-file is scope-ambiguous.
        None
    }
}

fn after_context_starts_with_bare_entry(after: &[String]) -> bool {
    for line in after {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        return !trimmed.starts_with('[');
    }
    false
}

fn try_verbatim_disjoint_toml(
    hunk: &ConflictHunk,
    base_table: Option<&Table>,
    left_table: &Table,
    right_table: &Table,
    allow_section_headers: bool,
) -> Option<AstMergeResult> {
    let base_empty = base_table.is_none_or(Table::is_empty)
        && hunk.base.as_ref().is_none_or(|b| b.text.trim().is_empty());
    if !base_empty || left_table.is_empty() || right_table.is_empty() {
        return None;
    }

    let disjoint = left_table.keys().all(|k| !right_table.contains_key(k));
    if !disjoint {
        return None;
    }

    let left_clean = hunk.left.text.trim_end_matches('\n');
    let right_clean = hunk.right.text.trim_end_matches('\n');
    let sep = if allow_section_headers && !right_clean.starts_with('\n') {
        "\n\n"
    } else {
        "\n"
    };
    let content = format!("{left_clean}{sep}{right_clean}");
    let confidence = compute_manifest_confidence(false, hunk.base.is_some());
    Some(AstMergeResult {
        content,
        confidence,
        description: if allow_section_headers {
            "Merged disjoint TOML tables".to_string()
        } else {
            "Merged disjoint TOML keys".to_string()
        },
    })
}

fn parse_toml_table(text: &str) -> Option<Table> {
    if text.trim().is_empty() {
        return Some(Table::new());
    }
    toml::from_str::<Table>(text).ok()
}

fn has_section_headers(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.is_empty() && !trimmed.starts_with('#') && trimmed.starts_with('[')
    })
}

fn starts_with_section_header(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        return trimmed.starts_with('[');
    }
    false
}

fn detect_indent(text: &str) -> &str {
    for line in text.lines() {
        if !line.trim().is_empty() {
            let ws_len = line.len() - line.trim_start_matches([' ', '\t']).len();
            return &line[..ws_len];
        }
    }
    ""
}

/// Two-way recursive merge of two TOML tables.
fn merge_tables_two_way(left: &Table, right: &Table, has_nested: &mut bool) -> Option<Table> {
    let mut merged = Table::new();
    let mut seen = HashSet::new();

    for (key, l_val) in left {
        seen.insert(key.clone());
        if let Some(r_val) = right.get(key) {
            if l_val == r_val {
                merged.insert(key.clone(), l_val.clone());
            } else if let (Value::Table(lt), Value::Table(rt)) = (l_val, r_val) {
                *has_nested = true;
                let sub = merge_tables_two_way(lt, rt, has_nested)?;
                merged.insert(key.clone(), Value::Table(sub));
            } else {
                return None;
            }
        } else {
            merged.insert(key.clone(), l_val.clone());
        }
    }

    for (key, r_val) in right {
        if !seen.contains(key) {
            merged.insert(key.clone(), r_val.clone());
        }
    }

    Some(merged)
}

/// Three-way recursive merge of TOML tables respecting deletions and one-sided edits.
fn merge_tables_three_way(
    base: &Table,
    left: &Table,
    right: &Table,
    has_nested: &mut bool,
) -> Option<Table> {
    let mut merged = Table::new();
    let mut seen = HashSet::new();

    let ordered_keys = base.keys().chain(left.keys()).chain(right.keys());
    for key in ordered_keys {
        if !seen.insert(key.clone()) {
            continue;
        }

        match (base.get(key), left.get(key), right.get(key)) {
            (Some(b), Some(l), Some(r)) => {
                let l_changed = l != b;
                let r_changed = r != b;
                match (l_changed, r_changed) {
                    (false, false) => {
                        merged.insert(key.clone(), b.clone());
                    }
                    (true, false) => {
                        merged.insert(key.clone(), l.clone());
                    }
                    (false, true) => {
                        merged.insert(key.clone(), r.clone());
                    }
                    (true, true) => {
                        if l == r {
                            merged.insert(key.clone(), l.clone());
                        } else if let (Value::Table(bt), Value::Table(lt), Value::Table(rt)) =
                            (b, l, r)
                        {
                            *has_nested = true;
                            let sub = merge_tables_three_way(bt, lt, rt, has_nested)?;
                            merged.insert(key.clone(), Value::Table(sub));
                        } else {
                            return None;
                        }
                    }
                }
            }
            (Some(b), Some(l), None) => {
                if l != b {
                    return None; // Left modified, right deleted
                }
            }
            (Some(b), None, Some(r)) => {
                if r != b {
                    return None; // Right modified, left deleted
                }
            }
            (Some(_) | None, None, None) => {}
            (None, Some(l), Some(r)) => {
                if l == r {
                    merged.insert(key.clone(), l.clone());
                } else if let (Value::Table(lt), Value::Table(rt)) = (l, r) {
                    *has_nested = true;
                    let sub = merge_tables_two_way(lt, rt, has_nested)?;
                    merged.insert(key.clone(), Value::Table(sub));
                } else {
                    return None;
                }
            }
            (None, Some(l), None) => {
                merged.insert(key.clone(), l.clone());
            }
            (None, None, Some(r)) => {
                merged.insert(key.clone(), r.clone());
            }
        }
    }

    Some(merged)
}

fn format_toml_document(table: &Table) -> Result<String, AstError> {
    let rendered = toml::to_string_pretty(table)
        .map_err(|e| AstError::Internal(format!("failed to serialize merged TOML: {e}")))?;
    Ok(rendered
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Formats bare key-value entries inside an enclosing TOML section without
/// emitting `[section]` headers (rendering nested tables as inline tables).
fn format_toml_bare_entries(table: &Table, indent: &str) -> String {
    table
        .iter()
        .map(|(k, v)| format!("{indent}{} = {}", format_toml_key(k), format_toml_inline(v)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_toml_key(key: &str) -> String {
    let is_bare = !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if is_bare {
        key.to_string()
    } else {
        Value::String(key.to_string()).to_string()
    }
}

fn format_toml_inline(value: &Value) -> String {
    match value {
        Value::Table(t) => {
            let entries: Vec<String> = t
                .iter()
                .map(|(k, v)| format!("{} = {}", format_toml_key(k), format_toml_inline(v)))
                .collect();
            if entries.is_empty() {
                "{}".to_string()
            } else {
                format!("{{ {} }}", entries.join(", "))
            }
        }
        Value::Array(arr) => {
            let items: Vec<String> = arr.iter().map(format_toml_inline).collect();
            format!("[{}]", items.join(", "))
        }
        other => other.to_string(),
    }
}
