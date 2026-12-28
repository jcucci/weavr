//! JSON manifest and configuration structural merger (`package.json`, `tsconfig.json`, etc.).
//!
//! Performs deterministic recursive key-level 2-way and 3-way object merging using
//! `serde_json` with zero C dependencies. Supports both complete JSON object hunks
//! and intra-object property fragments (including classic `package.json` trailing-comma
//! conflicts).
//!
//! Safety guarantees:
//! - Skips lockfiles (`package-lock.json`, `npm-shrinkwrap.json`) whose integrity
//!   hashes must be regenerated rather than structurally merged.
//! - Rejects duplicate keys within any single side during parsing.
//! - Preserves verbatim formatting on pure disjoint property additions.
//! - Preserves exact trailing-comma syntax so merged fragments stay valid JSON.
//! - Bails out cleanly (`Ok(None)`) on conflicting scalar values, differing arrays,
//!   type mismatches, or unparsable JSON.

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::Serialize;
use serde_json::{Map, Value};
use weavr_core::{ConflictHunk, HunkContext, Language};

use crate::error::AstError;
use crate::mergers::confidence::compute_manifest_confidence;
use crate::{AstMergeResult, AstMerger};

/// Structural merger for JSON manifests and configuration files.
#[derive(Debug, Default)]
pub struct JsonMerger;

impl JsonMerger {
    /// Creates a new `JsonMerger`.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

/// Lockfile filenames excluded from structural JSON merging.
fn is_json_lockfile(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.eq_ignore_ascii_case("package-lock.json")
        || name.eq_ignore_ascii_case("npm-shrinkwrap.json")
}

impl AstMerger for JsonMerger {
    fn supported_languages(&self) -> &[Language] {
        &[Language::Json]
    }

    fn supports(&self, path: &Path, language: Language) -> bool {
        language == Language::Json && !is_json_lockfile(path)
    }

    fn try_merge(&self, hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
        if hunk.is_multi_sided() {
            return Ok(None);
        }

        // Mode 1: Complete JSON object on both sides
        if let Some(res) = try_merge_full_json_object(hunk)? {
            return Ok(Some(res));
        }

        // Mode 2: Intra-object JSON property fragment (`"key": value,`)
        try_merge_json_object_members(hunk)
    }
}

// ---------------------------------------------------------------------------
// Strict duplicate-key-rejecting JSON parser
// ---------------------------------------------------------------------------

struct StrictValueSeed;

impl<'de> DeserializeSeed<'de> for StrictValueSeed {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(StrictValueVisitor)
    }
}

struct StrictValueVisitor;

impl<'de> Visitor<'de> for StrictValueVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any valid JSON value without duplicate object keys")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        serde_json::Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Value::String(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Value::String(v))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut items = Vec::new();
        while let Some(elem) = seq.next_element_seed(StrictValueSeed)? {
            items.push(elem);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(serde::de::Error::custom(format!(
                    "duplicate JSON key `{key}`"
                )));
            }
            let val = map.next_value_seed(StrictValueSeed)?;
            out.insert(key, val);
        }
        Ok(Value::Object(out))
    }
}

fn parse_strict_json(text: &str) -> Option<Value> {
    let mut de = serde_json::Deserializer::from_str(text);
    let val = StrictValueSeed.deserialize(&mut de).ok()?;
    de.end().ok()?;
    Some(val)
}

fn parse_full_object(text: &str) -> Option<Map<String, Value>> {
    match parse_strict_json(text.trim())? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Mode 1: Complete JSON object merge
// ---------------------------------------------------------------------------

fn try_merge_full_json_object(hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
    let Some(left_map) = parse_full_object(&hunk.left.text) else {
        return Ok(None);
    };
    let Some(right_map) = parse_full_object(&hunk.right.text) else {
        return Ok(None);
    };

    let base_map = match &hunk.base {
        Some(b) if !b.text.trim().is_empty() => {
            let Some(parsed) = parse_full_object(&b.text) else {
                return Ok(None);
            };
            Some(parsed)
        }
        _ => None,
    };

    let mut has_nested = false;
    let merged = if let Some(ref base) = base_map {
        merge_maps_three_way(base, &left_map, &right_map, &mut has_nested)
    } else {
        merge_maps_two_way(&left_map, &right_map, &mut has_nested)
    };

    let Some(merged_map) = merged else {
        return Ok(None);
    };
    if merged_map == left_map && merged_map == right_map {
        return Ok(None);
    }

    let indent_unit = detect_json_indent_unit(&hunk.left.text);
    let base_indent = detect_leading_indent(&hunk.left.text);
    let rendered = serialize_json_pretty(&Value::Object(merged_map), indent_unit)?;
    let content = apply_base_indent(&rendered, base_indent);

    let confidence = compute_manifest_confidence(has_nested, base_map.is_some());
    let description = match (base_map.is_some(), has_nested) {
        (true, true) => "Three-way merged nested JSON objects".to_string(),
        (true, false) => "Three-way merged JSON object keys".to_string(),
        (false, true) => "Merged nested JSON objects".to_string(),
        (false, false) => "Merged JSON object keys".to_string(),
    };

    Ok(Some(AstMergeResult {
        content,
        confidence,
        description,
    }))
}

// ---------------------------------------------------------------------------
// Mode 2: Intra-object JSON property fragments
// ---------------------------------------------------------------------------

struct ParsedMembers {
    map: Map<String, Value>,
    had_trailing_comma: Option<bool>,
}

fn parse_object_members(text: &str) -> Option<ParsedMembers> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(ParsedMembers {
            map: Map::new(),
            had_trailing_comma: None,
        });
    }

    let (body, had_comma) = if let Some(stripped) = trimmed.strip_suffix(',') {
        (stripped, true)
    } else {
        (trimmed, false)
    };

    let wrapped = format!("{{\n{body}\n}}");
    let map = parse_full_object(&wrapped)?;
    Some(ParsedMembers {
        map,
        had_trailing_comma: Some(had_comma),
    })
}

fn try_merge_json_object_members(hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
    let Some(left) = parse_object_members(&hunk.left.text) else {
        return Ok(None);
    };
    let Some(right) = parse_object_members(&hunk.right.text) else {
        return Ok(None);
    };
    if left.map.is_empty() && right.map.is_empty() {
        return Ok(None);
    }

    let base = match &hunk.base {
        Some(b) => {
            let Some(parsed) = parse_object_members(&b.text) else {
                return Ok(None);
            };
            Some(parsed)
        }
        None => None,
    };

    let Some(trailing_comma) = resolve_trailing_comma(
        left.had_trailing_comma,
        right.had_trailing_comma,
        &hunk.context,
    ) else {
        return Ok(None);
    };

    // Fast path: pure disjoint property additions with absent/empty base — preserve verbatim!
    let base_empty = base.as_ref().is_none_or(|b| b.map.is_empty())
        && hunk.base.as_ref().is_none_or(|b| b.text.trim().is_empty());
    if base_empty && !left.map.is_empty() && !right.map.is_empty() {
        let disjoint = left.map.keys().all(|k| !right.map.contains_key(k));
        if disjoint {
            let left_with_comma = set_trailing_comma(&hunk.left.text, true);
            let right_adjusted = set_trailing_comma(&hunk.right.text, trailing_comma);
            let content = format!("{left_with_comma}\n{right_adjusted}");
            let confidence = compute_manifest_confidence(false, hunk.base.is_some());
            return Ok(Some(AstMergeResult {
                content,
                confidence,
                description: "Merged disjoint JSON object properties".to_string(),
            }));
        }
    }

    let mut has_nested = false;
    let merged = if let Some(ref b) = base {
        merge_maps_three_way(&b.map, &left.map, &right.map, &mut has_nested)
    } else {
        merge_maps_two_way(&left.map, &right.map, &mut has_nested)
    };

    let Some(merged_map) = merged else {
        return Ok(None);
    };

    if merged_map == left.map && merged_map == right.map {
        return Ok(None);
    }

    // Deleting every entry at the end of a JSON object (`!trailing_comma`) can leave
    // a dangling comma on the preceding clean line outside the hunk, producing invalid JSON.
    if merged_map.is_empty() && !trailing_comma {
        return Ok(None);
    }

    let sample = if hunk.left.text.trim().is_empty() {
        &hunk.right.text
    } else {
        &hunk.left.text
    };
    let member_indent = detect_leading_indent(sample);
    let indent_unit = detect_member_indent_unit(sample, member_indent);
    let content = format_json_members(&merged_map, member_indent, indent_unit, trailing_comma)?;

    let confidence = compute_manifest_confidence(has_nested, base.is_some());
    let description = match (base.is_some(), has_nested) {
        (true, true) => "Three-way merged nested JSON properties".to_string(),
        (true, false) => "Three-way merged JSON object properties".to_string(),
        (false, true) => "Merged nested JSON properties".to_string(),
        (false, false) => "Merged JSON object properties".to_string(),
    };

    Ok(Some(AstMergeResult {
        content,
        confidence,
        description,
    }))
}

fn resolve_trailing_comma(
    left: Option<bool>,
    right: Option<bool>,
    context: &HunkContext,
) -> Option<bool> {
    match (left, right) {
        (Some(a), Some(b)) if a == b => Some(a),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (Some(_), Some(_)) => {
            // One side ended with `,` and the other didn't — inspect `context.after`.
            for line in &context.after {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.starts_with('}') {
                    return Some(false);
                }
                if trimmed.starts_with('"') {
                    return Some(true);
                }
                return None;
            }
            None
        }
        (None, None) => None,
    }
}

fn set_trailing_comma(text: &str, want_comma: bool) -> String {
    let trimmed = text.trim_end_matches('\n');
    let mut lines: Vec<String> = trimmed.lines().map(ToString::to_string).collect();

    if let Some(last_idx) = lines.iter().rposition(|l| !l.trim().is_empty()) {
        let line = lines[last_idx].trim_end();
        if want_comma {
            if !line.ends_with(',') {
                lines[last_idx] = format!("{line},");
            }
        } else if let Some(stripped) = line.strip_suffix(',') {
            lines[last_idx] = stripped.to_string();
        }
    }

    lines.join("\n")
}

// ---------------------------------------------------------------------------
// Recursive 2-way & 3-way JSON object merge
// ---------------------------------------------------------------------------

fn merge_maps_two_way(
    left: &Map<String, Value>,
    right: &Map<String, Value>,
    has_nested: &mut bool,
) -> Option<Map<String, Value>> {
    let mut merged = Map::new();
    let mut seen = HashSet::new();

    for (key, l_val) in left {
        seen.insert(key.clone());
        if let Some(r_val) = right.get(key) {
            if l_val == r_val {
                merged.insert(key.clone(), l_val.clone());
            } else if let (Value::Object(lo), Value::Object(ro)) = (l_val, r_val) {
                *has_nested = true;
                let sub = merge_maps_two_way(lo, ro, has_nested)?;
                merged.insert(key.clone(), Value::Object(sub));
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

fn merge_maps_three_way(
    base: &Map<String, Value>,
    left: &Map<String, Value>,
    right: &Map<String, Value>,
    has_nested: &mut bool,
) -> Option<Map<String, Value>> {
    let mut merged = Map::new();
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
                        } else if let (Value::Object(bo), Value::Object(lo), Value::Object(ro)) =
                            (b, l, r)
                        {
                            *has_nested = true;
                            let sub = merge_maps_three_way(bo, lo, ro, has_nested)?;
                            merged.insert(key.clone(), Value::Object(sub));
                        } else {
                            return None;
                        }
                    }
                }
            }
            (Some(b), Some(l), None) => {
                if l != b {
                    return None;
                }
            }
            (Some(b), None, Some(r)) => {
                if r != b {
                    return None;
                }
            }
            (Some(_) | None, None, None) => {}
            (None, Some(l), Some(r)) => {
                if l == r {
                    merged.insert(key.clone(), l.clone());
                } else if let (Value::Object(lo), Value::Object(ro)) = (l, r) {
                    *has_nested = true;
                    let sub = merge_maps_two_way(lo, ro, has_nested)?;
                    merged.insert(key.clone(), Value::Object(sub));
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

// ---------------------------------------------------------------------------
// Formatting helpers
// ---------------------------------------------------------------------------

fn detect_leading_indent(text: &str) -> &str {
    for line in text.lines() {
        if !line.trim().is_empty() {
            let ws_len = line.len() - line.trim_start_matches([' ', '\t']).len();
            return &line[..ws_len];
        }
    }
    ""
}

fn detect_json_indent_unit(text: &str) -> &'static str {
    let base_len = detect_leading_indent(text).len();
    for line in text.lines().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        let ws_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        if ws_len > base_len {
            let step = &line[base_len..ws_len];
            if step.starts_with('\t') {
                return "\t";
            }
            if step.len() >= 4 {
                return "    ";
            }
            return "  ";
        }
    }
    "  "
}

fn detect_member_indent_unit(text: &str, member_indent: &str) -> &'static str {
    if member_indent.starts_with('\t') {
        return "\t";
    }
    for line in text.lines().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        let ws_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        if ws_len > member_indent.len() {
            let step = &line[member_indent.len()..ws_len];
            if step.starts_with('\t') {
                return "\t";
            }
            if step.len() >= 4 {
                return "    ";
            }
            return "  ";
        }
    }
    if member_indent.len() == 4 {
        "  "
    } else if !member_indent.is_empty() && member_indent.len().is_multiple_of(4) {
        "    "
    } else {
        "  "
    }
}

fn serialize_json_pretty(value: &Value, indent_unit: &str) -> Result<String, AstError> {
    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent_unit.as_bytes());
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    value
        .serialize(&mut ser)
        .map_err(|e| AstError::Internal(format!("failed to serialize merged JSON: {e}")))?;
    String::from_utf8(buf)
        .map_err(|e| AstError::Internal(format!("merged JSON was not valid UTF-8: {e}")))
}

fn apply_base_indent(rendered: &str, base_indent: &str) -> String {
    if base_indent.is_empty() {
        return rendered.to_string();
    }
    rendered
        .lines()
        .map(|l| format!("{base_indent}{l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_json_members(
    map: &Map<String, Value>,
    member_indent: &str,
    indent_unit: &str,
    trailing_comma: bool,
) -> Result<String, AstError> {
    if map.is_empty() {
        return Ok(String::new());
    }

    let len = map.len();
    let mut out_entries = Vec::with_capacity(len);
    for (idx, (key, val)) in map.iter().enumerate() {
        let key_json = serde_json::to_string(key)
            .map_err(|e| AstError::Internal(format!("failed to serialize JSON key: {e}")))?;
        let val_json = serialize_json_pretty(val, indent_unit)?;
        let val_lines: Vec<&str> = val_json.lines().collect();

        let mut entry = String::new();
        for (li, line) in val_lines.iter().enumerate() {
            if li == 0 {
                entry.push_str(member_indent);
                entry.push_str(&key_json);
                entry.push_str(": ");
                entry.push_str(line);
            } else {
                entry.push('\n');
                entry.push_str(member_indent);
                entry.push_str(line);
            }
        }

        let is_last = idx + 1 == len;
        if !is_last || trailing_comma {
            entry.push(',');
        }
        out_entries.push(entry);
    }

    Ok(out_entries.join("\n"))
}
