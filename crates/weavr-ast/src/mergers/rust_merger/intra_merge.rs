//! Intra-declaration structural merging for Rust conflict fragments.
//!
//! Git and Jujutsu often narrow conflicts to lines *inside* a declaration or
//! expression rather than the entire top-level item:
//! - Named `struct` fields (`pub field: Type,`)
//! - `enum` variants (`Variant { ... },` / `Variant(T),` / `UnitVariant,`)
//! - `match` arms (`Enum::Variant { .. } => expr,`)
//! - Struct literal expressions (`Config { a: 1, b: 2 }`) and multi-line field initializers
//! - Compound hunks spanning two adjacent mergeable regions separated by an identical
//!   declaration boundary (e.g., `}\npub fn default_config() -> Config {`)
//!
//! Every strategy enforces strict soundness checks and bails out (`Ok(None)`) on
//! any ambiguity or order-sensitive construct.

use std::collections::HashSet;

use quote::ToTokens;
use syn::{Arm, ExprStruct, Field, FieldValue, Fields, ItemEnum, ItemStruct, Member, Pat, Variant};
use weavr_core::{ConflictHunk, HunkContent, HunkContext, HunkState};

use super::impl_merge::merge_keyed_members;
use super::tokens::{render_tokens, tokens_equal};
use crate::error::AstError;
use crate::mergers::confidence::compute_mixed_confidence;
use crate::AstMergeResult;

/// Coarse classification of the enclosing Rust block inferred from `context.before`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnclosingBlock {
    Struct,
    Enum,
    Match,
}

/// Attempts to merge a conflict hunk whose sides are intra-declaration fragments.
///
/// Tries single-construct fragment mergers first, then falls back to a
/// non-recursive compound boundary split when a hunk spans two adjacent
/// mergeable fragments separated by identical block-boundary lines.
pub(super) fn try_merge_intra_declaration(
    hunk: &ConflictHunk,
) -> Result<Option<AstMergeResult>, AstError> {
    if let Some(res) = try_merge_single_fragment(hunk)? {
        return Ok(Some(res));
    }

    try_merge_compound_boundary(hunk)
}

/// Tries each single-construct intra-declaration fragment merger in strict order.
fn try_merge_single_fragment(hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
    if let Some(res) = try_merge_struct_literal(hunk)? {
        return Ok(Some(res));
    }
    if let Some(res) = try_merge_match_arms(hunk)? {
        return Ok(Some(res));
    }
    if let Some(res) = try_merge_struct_fields(hunk)? {
        return Ok(Some(res));
    }
    if let Some(res) = try_merge_struct_literal_fields(hunk)? {
        return Ok(Some(res));
    }
    if let Some(res) = try_merge_enum_variants(hunk)? {
        return Ok(Some(res));
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Context & formatting utilities
// ---------------------------------------------------------------------------

/// Extracts the leading ASCII spaces/tabs of the first non-empty line.
fn detect_indent(text: &str) -> &str {
    for line in text.lines() {
        if !line.trim().is_empty() {
            let ws_len = line.len() - line.trim_start_matches([' ', '\t']).len();
            return &line[..ws_len];
        }
    }
    ""
}

/// Returns `true` if `context.before` ends with an unclosed `(` or `[` as its
/// innermost open delimiter (e.g., function parameter list, call args, or array).
fn has_unclosed_paren_or_bracket(context: &HunkContext) -> bool {
    let mut stack: Vec<char> = Vec::new();
    let mut in_block_comment: usize = 0;

    for line in &context.before {
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if in_block_comment > 0 {
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                    in_block_comment += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    in_block_comment -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                break;
            }
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                in_block_comment += 1;
                i += 2;
                continue;
            }
            if let Some(next_i) = skip_rust_literal(bytes, i) {
                i = next_i;
                continue;
            }
            match bytes[i] {
                b'(' => stack.push('('),
                b'[' => stack.push('['),
                b'{' => stack.push('{'),
                b')' | b']' | b'}' => {
                    stack.pop();
                }
                _ => {}
            }
            i += 1;
        }
    }
    matches!(stack.last(), Some('(' | '['))
}

/// Returns `true` if the first non-empty code line in `context.after` starts with
/// `)` or `]` (strong signal of a positional `fn(...)` parameter list or array
/// even when the opening delimiter fell outside `context.before`).
fn has_closing_paren_or_bracket_after(context: &HunkContext) -> bool {
    for line in &context.after {
        let trimmed = strip_line_comment(line).trim();
        if trimmed.is_empty() {
            continue;
        }
        return trimmed.starts_with(')') || trimmed.starts_with(']');
    }
    false
}

/// Advances past a Rust string literal (`"..."`), raw string literal (`r#"..."#`),
/// or char literal (`'x'`, `'\''`, `'"'`) starting at `pos`. Returns `None` if
/// `bytes[pos..]` does not begin a literal (e.g. a lifetime `'a`).
fn skip_rust_literal(bytes: &[u8], pos: usize) -> Option<usize> {
    // Raw string literal: r"..." or r#"..."# (optional leading `b` or `c`)
    let raw_start = match bytes[pos] {
        b'r' => Some(pos + 1),
        b'b' | b'c' if pos + 1 < bytes.len() && bytes[pos + 1] == b'r' => Some(pos + 2),
        _ => None,
    };
    if let Some(mut j) = raw_start {
        let mut hashes = 0usize;
        while j < bytes.len() && bytes[j] == b'#' {
            hashes += 1;
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'"' {
            j += 1;
            while j < bytes.len() {
                if bytes[j] == b'"' {
                    let mut matched = 0usize;
                    while matched < hashes
                        && j + 1 + matched < bytes.len()
                        && bytes[j + 1 + matched] == b'#'
                    {
                        matched += 1;
                    }
                    if matched == hashes {
                        return Some(j + 1 + hashes);
                    }
                }
                j += 1;
            }
            return Some(bytes.len());
        }
    }

    // Regular string literal: "..."
    if bytes[pos] == b'"' {
        let mut j = pos + 1;
        while j < bytes.len() {
            if bytes[j] == b'\\' {
                j = (j + 2).min(bytes.len());
                continue;
            }
            if bytes[j] == b'"' {
                return Some(j + 1);
            }
            j += 1;
        }
        return Some(bytes.len());
    }

    // Char literal: 'x', '\n', '\'', '"', '\u{...}' (distinguished from lifetime `'a`)
    if bytes[pos] == b'\'' && pos + 2 < bytes.len() {
        if bytes[pos + 1] == b'\\' {
            let mut j = pos + 2;
            if j < bytes.len() {
                j += 1;
            }
            while j < bytes.len() && bytes[j] != b'\'' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'\'' {
                return Some(j + 1);
            }
        } else if bytes[pos + 1] != b'\'' {
            // Decode UTF-8 char length starting at pos + 1
            let rest = std::str::from_utf8(&bytes[pos + 1..]).ok()?;
            let ch = rest.chars().next()?;
            let close_pos = pos + 1 + ch.len_utf8();
            if close_pos < bytes.len() && bytes[close_pos] == b'\'' {
                return Some(close_pos + 1);
            }
        }
    }

    None
}

/// Scans `context.before` backwards to identify the nearest enclosing unclosed
/// `struct`, `enum`, or `match` header, if visible within the captured context.
fn enclosing_block_kind(context: &HunkContext) -> Option<EnclosingBlock> {
    let mut brace_depth: i32 = 0;
    for line in context.before.iter().rev() {
        let code = strip_line_comment(line).trim();
        let opens = i32::try_from(code.chars().filter(|&c| c == '{').count()).unwrap_or(0);
        let closes = i32::try_from(code.chars().filter(|&c| c == '}').count()).unwrap_or(0);
        brace_depth += opens - closes;

        if brace_depth > 0 {
            if has_keyword_before_brace(code, "enum") {
                return Some(EnclosingBlock::Enum);
            }
            if has_keyword_before_brace(code, "struct") {
                return Some(EnclosingBlock::Struct);
            }
            if has_keyword_before_brace(code, "match") {
                return Some(EnclosingBlock::Match);
            }
            // Entered another kind of block (fn, impl, if, etc.)
            return None;
        }
    }
    None
}

/// Returns `true` if `code` contains `keyword` as a standalone word followed later by `{`.
fn has_keyword_before_brace(code: &str, keyword: &str) -> bool {
    let Some((before_brace, _)) = code.split_once('{') else {
        return false;
    };
    before_brace
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|tok| tok == keyword)
}

/// Returns `true` if any line in `context.before` contains a `#[repr(...)]` attribute.
fn context_has_repr(context: &HunkContext) -> bool {
    context.before.iter().any(|line| {
        let trimmed = strip_line_comment(line).trim();
        trimmed.contains("#[repr(") || trimmed.contains("#[ repr(")
    })
}

/// Strips a trailing `// ...` comment from a single line (respecting string,
/// raw string, char literals, and inline `/* ... */` block comments).
fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_block_comment: usize = 0;
    let mut i = 0;
    while i < bytes.len() {
        if in_block_comment > 0 {
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                in_block_comment += 1;
                i += 2;
            } else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                in_block_comment -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return &line[..i];
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            in_block_comment += 1;
            i += 2;
            continue;
        }
        if let Some(next_i) = skip_rust_literal(bytes, i) {
            i = next_i;
            continue;
        }
        i += 1;
    }
    line
}

/// Returns `true` if two slices of `ToTokens` nodes have identical token streams.
fn slices_tokens_equal<T: ToTokens>(a: &[T], b: &[T]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| tokens_equal(x, y))
}

/// Ensures the last non-empty code line of `text` ends with a trailing comma
/// (preserving any inline `//` comment). When `allow_brace_end` is `true`, a
/// line whose code ends with `}` is accepted as-is (valid for Rust match arms).
fn ensure_trailing_comma(text: &str, allow_brace_end: bool) -> String {
    let trimmed = text.trim_end_matches('\n');
    let mut lines: Vec<String> = trimmed.lines().map(ToString::to_string).collect();

    if let Some(last_idx) = lines
        .iter()
        .rposition(|l| !strip_line_comment(l).trim().is_empty())
    {
        let line = &lines[last_idx];
        let code = strip_line_comment(line);
        let comment = &line[code.len()..];
        let code_trimmed = code.trim_end();
        let needs_comma =
            !(code_trimmed.ends_with(',') || (allow_brace_end && code_trimmed.ends_with('}')));

        if needs_comma {
            let trailing_ws = &code[code_trimmed.len()..];
            lines[last_idx] = format!("{code_trimmed},{trailing_ws}{comment}");
        }
    }

    lines.join("\n")
}

/// Concatenates two disjoint verbatim fragment sides while ensuring the first
/// side terminates with a separator comma when required.
fn concat_verbatim_fragments(left: &str, right: &str, allow_brace_end: bool) -> String {
    let left_clean = left.trim_end_matches('\n');
    let right_clean = right.trim_end_matches('\n');
    if left_clean.trim().is_empty() {
        return right_clean.to_string();
    }
    if right_clean.trim().is_empty() {
        return left_clean.to_string();
    }
    let left_with_comma = ensure_trailing_comma(left_clean, allow_brace_end);
    format!("{left_with_comma}\n{right_clean}")
}

/// Re-indents `lines` (which currently start at `strip_indent` spaces) to `target_indent`.
fn reindent_lines(lines: &[&str], strip_indent: usize, target_indent: &str) -> String {
    lines
        .iter()
        .map(|line| {
            let trimmed_end = line.trim_end();
            if trimmed_end.is_empty() {
                String::new()
            } else {
                let stripped = strip_leading_spaces(trimmed_end, strip_indent);
                format!("{target_indent}{stripped}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn strip_leading_spaces(line: &str, max_spaces: usize) -> &str {
    let mut count = 0;
    for b in line.bytes() {
        if b == b' ' && count < max_spaces {
            count += 1;
        } else {
            break;
        }
    }
    &line[count..]
}

/// Returns `true` if `base` is absent or contains only whitespace.
fn is_empty_base(hunk: &ConflictHunk) -> bool {
    hunk.base.as_ref().is_none_or(|b| b.text.trim().is_empty())
}

// ---------------------------------------------------------------------------
// 1. Struct literal expressions (`syn::ExprStruct`)
// ---------------------------------------------------------------------------

fn try_merge_struct_literal(hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
    let left_trimmed = hunk.left.text.trim();
    let right_trimmed = hunk.right.text.trim();
    if left_trimmed.is_empty() || right_trimmed.is_empty() {
        return Ok(None);
    }

    let Ok(left_expr) = syn::parse_str::<ExprStruct>(left_trimmed) else {
        return Ok(None);
    };
    let Ok(right_expr) = syn::parse_str::<ExprStruct>(right_trimmed) else {
        return Ok(None);
    };

    let base_expr = match &hunk.base {
        Some(b) if !b.text.trim().is_empty() => {
            let Ok(parsed) = syn::parse_str::<ExprStruct>(b.text.trim()) else {
                return Ok(None);
            };
            Some(parsed)
        }
        _ => None,
    };

    if !struct_expr_headers_equal(&left_expr, &right_expr) {
        return Ok(None);
    }
    if let Some(ref b) = base_expr {
        if !struct_expr_headers_equal(b, &left_expr) {
            return Ok(None);
        }
    }

    if tokens_equal(&left_expr, &right_expr) {
        return Ok(None);
    }

    let base_fields: Option<Vec<FieldValue>> = base_expr
        .as_ref()
        .map(|b| b.fields.iter().cloned().collect());
    let left_fields: Vec<FieldValue> = left_expr.fields.iter().cloned().collect();
    let right_fields: Vec<FieldValue> = right_expr.fields.iter().cloned().collect();

    let Some(merged_fields) = merge_keyed_members(
        base_fields.as_deref(),
        &left_fields,
        &right_fields,
        field_value_key,
    ) else {
        return Ok(None);
    };

    if slices_tokens_equal(&merged_fields, &left_fields)
        && slices_tokens_equal(&merged_fields, &right_fields)
    {
        return Ok(None);
    }

    let mut merged = left_expr.clone();
    merged.fields = merged_fields.into_iter().collect();

    let indent = detect_indent(&hunk.left.text);
    let content = format_expr_struct(&merged, indent)?;
    let confidence = compute_mixed_confidence(false, true, base_expr.is_some());

    Ok(Some(AstMergeResult {
        content,
        confidence,
        description: "Merged struct literal fields".to_string(),
    }))
}

fn struct_expr_headers_equal(a: &ExprStruct, b: &ExprStruct) -> bool {
    a.attrs.len() == b.attrs.len()
        && a.attrs
            .iter()
            .zip(&b.attrs)
            .all(|(x, y)| tokens_equal(x, y))
        && match (&a.qself, &b.qself) {
            (Some(qa), Some(qb)) => qa.position == qb.position && tokens_equal(&qa.ty, &qb.ty),
            (None, None) => true,
            _ => false,
        }
        && tokens_equal(&a.path, &b.path)
        && a.dot2_token.is_some() == b.dot2_token.is_some()
        && match (&a.rest, &b.rest) {
            (Some(ra), Some(rb)) => tokens_equal(ra, rb),
            (None, None) => true,
            _ => false,
        }
}

fn field_value_key(fv: &FieldValue) -> Option<String> {
    match &fv.member {
        Member::Named(ident) => Some(ident.to_string()),
        Member::Unnamed(_) => None,
    }
}

fn format_expr_struct(expr: &ExprStruct, indent: &str) -> Result<String, AstError> {
    let wrapped_tokens = quote::quote! {
        fn __weavr_dummy__() {
            let _ = #expr;
        }
    };
    let reparsed = syn::parse_file(&wrapped_tokens.to_string()).map_err(|e| {
        AstError::Internal(format!("failed to re-parse struct literal expression: {e}"))
    })?;
    let formatted = prettyplease::unparse(&reparsed);
    let raw_lines: Vec<&str> = formatted.lines().collect();

    // Expect at least: `fn __weavr_dummy__() {`, `    let _ = ...;`, `}`
    if raw_lines.len() < 3 {
        return Err(AstError::Internal(
            "unexpected prettyplease output for struct literal".to_string(),
        ));
    }

    let inner = &raw_lines[1..raw_lines.len() - 1];
    let mut out = Vec::with_capacity(inner.len());
    for (idx, line) in inner.iter().enumerate() {
        let mut s = strip_leading_spaces(line.trim_end(), 4);
        if idx == 0 {
            s = s.strip_prefix("let _ = ").unwrap_or(s);
        }
        if idx + 1 == inner.len() {
            s = s.strip_suffix(';').unwrap_or(s);
        }
        if s.is_empty() {
            out.push(String::new());
        } else {
            out.push(format!("{indent}{s}"));
        }
    }

    Ok(out.join("\n"))
}

// ---------------------------------------------------------------------------
// 2. Match arms fragment (`Vec<syn::Arm>`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MatchArmKey {
    Path(String),
    Constructor(String),
    Literal(String),
}

fn parse_match_arms(text: &str) -> Option<Vec<Arm>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    let wrapped = format!("match __weavr_dummy__ {{\n{trimmed}\n}}");
    let expr = syn::parse_str::<syn::ExprMatch>(&wrapped).ok()?;
    Some(expr.arms)
}

/// Extracts a strictly disjoint, order-independent key for a `match` arm.
///
/// Rejects guarded arms, wildcards (`_`), bare identifier bindings (`x`),
/// or-patterns (`A | B`), range patterns, slices, and tuples so match arm
/// reordering can never alter evaluation semantics.
fn match_arm_key(arm: &Arm) -> Option<MatchArmKey> {
    // Note: in `syn` v3, match guards are represented inside `Pat` (not on `Arm`),
    // so only accepting explicit unguarded path/constructor/literal patterns below
    // automatically rejects guarded arms, wildcards, bare bindings, or-patterns,
    // and range/slice/tuple patterns.
    match &arm.pat {
        Pat::Path(p) if p.qself.is_none() && p.path.segments.len() >= 2 => {
            Some(MatchArmKey::Path(render_tokens(&p.path)))
        }
        Pat::TupleStruct(ts) if ts.qself.is_none() => {
            Some(MatchArmKey::Constructor(render_tokens(&ts.path)))
        }
        Pat::Struct(ps) if ps.qself.is_none() => {
            Some(MatchArmKey::Constructor(render_tokens(&ps.path)))
        }
        Pat::Lit(lit) => Some(MatchArmKey::Literal(render_tokens(lit))),
        _ => None,
    }
}

fn try_merge_match_arms(hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
    let Some(left_arms) = parse_match_arms(&hunk.left.text) else {
        return Ok(None);
    };
    let Some(right_arms) = parse_match_arms(&hunk.right.text) else {
        return Ok(None);
    };
    if left_arms.is_empty() && right_arms.is_empty() {
        return Ok(None);
    }

    let base_arms = match &hunk.base {
        Some(b) => {
            let Some(parsed) = parse_match_arms(&b.text) else {
                return Ok(None);
            };
            Some(parsed)
        }
        None => None,
    };

    let Some(merged_arms) =
        merge_keyed_members(base_arms.as_deref(), &left_arms, &right_arms, match_arm_key)
    else {
        return Ok(None);
    };

    if slices_tokens_equal(&merged_arms, &left_arms)
        && slices_tokens_equal(&merged_arms, &right_arms)
    {
        return Ok(None);
    }

    // Pure disjoint additions with no base content -> preserve verbatim formatting
    let is_disjoint_verbatim =
        is_empty_base(hunk) && are_keys_disjoint(&left_arms, &right_arms, match_arm_key);

    let content = if is_disjoint_verbatim {
        concat_verbatim_fragments(&hunk.left.text, &hunk.right.text, true)
    } else {
        let indent = detect_indent(if hunk.left.text.trim().is_empty() {
            &hunk.right.text
        } else {
            &hunk.left.text
        });
        format_match_arms(&merged_arms, indent)?
    };

    let confidence = compute_mixed_confidence(false, true, base_arms.is_some());
    Ok(Some(AstMergeResult {
        content,
        confidence,
        description: "Merged disjoint match arms".to_string(),
    }))
}

fn format_match_arms(arms: &[Arm], indent: &str) -> Result<String, AstError> {
    if arms.is_empty() {
        return Ok(String::new());
    }

    let wrapped_tokens = quote::quote! {
        fn __weavr_dummy__() {
            match __weavr_dummy__ {
                #(#arms)*
            }
        }
    };
    let reparsed = syn::parse_file(&wrapped_tokens.to_string())
        .map_err(|e| AstError::Internal(format!("failed to re-parse match arms: {e}")))?;
    let formatted = prettyplease::unparse(&reparsed);
    let raw_lines: Vec<&str> = formatted.lines().collect();

    // Expect: `fn __weavr_dummy__() {`, `    match __weavr_dummy__ {`, <arms...>, `    }`, `}`
    if raw_lines.len() < 4 {
        return Err(AstError::Internal(
            "unexpected prettyplease output for match arms".to_string(),
        ));
    }

    let inner = &raw_lines[2..raw_lines.len() - 2];
    Ok(reindent_lines(inner, 8, indent))
}

// ---------------------------------------------------------------------------
// 3. Struct fields fragment (`Vec<syn::Field>`)
// ---------------------------------------------------------------------------

fn parse_struct_fields(text: &str) -> Option<Vec<Field>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    let wrapped = format!("struct __WeavrDummy__ {{\n{trimmed}\n}}");
    let item = syn::parse_str::<ItemStruct>(&wrapped).ok()?;
    match item.fields {
        Fields::Named(named) => Some(named.named.into_iter().collect()),
        _ => None,
    }
}

fn try_merge_struct_fields(hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
    if has_unclosed_paren_or_bracket(&hunk.context)
        || has_closing_paren_or_bracket_after(&hunk.context)
    {
        return Ok(None);
    }
    if matches!(
        enclosing_block_kind(&hunk.context),
        Some(EnclosingBlock::Enum | EnclosingBlock::Match)
    ) {
        return Ok(None);
    }

    let Some(left_fields) = parse_struct_fields(&hunk.left.text) else {
        return Ok(None);
    };
    let Some(right_fields) = parse_struct_fields(&hunk.right.text) else {
        return Ok(None);
    };
    if left_fields.is_empty() && right_fields.is_empty() {
        return Ok(None);
    }

    let base_fields = match &hunk.base {
        Some(b) => {
            let Some(parsed) = parse_struct_fields(&b.text) else {
                return Ok(None);
            };
            Some(parsed)
        }
        None => None,
    };

    let field_key = |f: &Field| f.ident.as_ref().map(ToString::to_string);

    let Some(merged_fields) = merge_keyed_members(
        base_fields.as_deref(),
        &left_fields,
        &right_fields,
        field_key,
    ) else {
        return Ok(None);
    };

    if slices_tokens_equal(&merged_fields, &left_fields)
        && slices_tokens_equal(&merged_fields, &right_fields)
    {
        return Ok(None);
    }

    let is_disjoint_verbatim =
        is_empty_base(hunk) && are_keys_disjoint(&left_fields, &right_fields, field_key);

    let content = if is_disjoint_verbatim {
        concat_verbatim_fragments(&hunk.left.text, &hunk.right.text, false)
    } else {
        let indent = detect_indent(if hunk.left.text.trim().is_empty() {
            &hunk.right.text
        } else {
            &hunk.left.text
        });
        format_struct_fields(&merged_fields, indent)?
    };

    let confidence = compute_mixed_confidence(false, true, base_fields.is_some());
    Ok(Some(AstMergeResult {
        content,
        confidence,
        description: "Merged struct fields".to_string(),
    }))
}

fn format_struct_fields(fields: &[Field], indent: &str) -> Result<String, AstError> {
    if fields.is_empty() {
        return Ok(String::new());
    }

    let wrapped_tokens = quote::quote! {
        struct __WeavrDummy__ {
            #(#fields,)*
        }
    };
    let reparsed = syn::parse_file(&wrapped_tokens.to_string())
        .map_err(|e| AstError::Internal(format!("failed to re-parse struct fields: {e}")))?;
    let formatted = prettyplease::unparse(&reparsed);
    let raw_lines: Vec<&str> = formatted.lines().collect();

    if raw_lines.len() < 2 {
        return Err(AstError::Internal(
            "unexpected prettyplease output for struct fields".to_string(),
        ));
    }

    let inner = &raw_lines[1..raw_lines.len() - 1];
    Ok(reindent_lines(inner, 4, indent))
}

// ---------------------------------------------------------------------------
// 4. Struct literal field-initializer fragments (`field: expr,`)
// ---------------------------------------------------------------------------

fn parse_struct_literal_fields(text: &str) -> Option<Vec<FieldValue>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    let wrapped = format!("__WeavrDummy__ {{\n{trimmed}\n}}");
    let expr = syn::parse_str::<ExprStruct>(&wrapped).ok()?;
    if expr.dot2_token.is_some() || expr.rest.is_some() {
        return None;
    }
    let fields: Vec<FieldValue> = expr.fields.into_iter().collect();
    // Require explicit `name: expr` syntax so bare identifiers aren't confused
    // with enum variants or expression lists.
    if fields
        .iter()
        .any(|fv| fv.colon_token.is_none() || !matches!(fv.member, Member::Named(_)))
    {
        return None;
    }
    Some(fields)
}

fn try_merge_struct_literal_fields(
    hunk: &ConflictHunk,
) -> Result<Option<AstMergeResult>, AstError> {
    if has_unclosed_paren_or_bracket(&hunk.context)
        || has_closing_paren_or_bracket_after(&hunk.context)
    {
        return Ok(None);
    }
    if matches!(
        enclosing_block_kind(&hunk.context),
        Some(EnclosingBlock::Enum | EnclosingBlock::Match | EnclosingBlock::Struct)
    ) {
        return Ok(None);
    }

    let Some(left_fields) = parse_struct_literal_fields(&hunk.left.text) else {
        return Ok(None);
    };
    let Some(right_fields) = parse_struct_literal_fields(&hunk.right.text) else {
        return Ok(None);
    };
    if left_fields.is_empty() && right_fields.is_empty() {
        return Ok(None);
    }

    let base_fields = match &hunk.base {
        Some(b) => {
            let Some(parsed) = parse_struct_literal_fields(&b.text) else {
                return Ok(None);
            };
            Some(parsed)
        }
        None => None,
    };

    let Some(merged_fields) = merge_keyed_members(
        base_fields.as_deref(),
        &left_fields,
        &right_fields,
        field_value_key,
    ) else {
        return Ok(None);
    };

    if slices_tokens_equal(&merged_fields, &left_fields)
        && slices_tokens_equal(&merged_fields, &right_fields)
    {
        return Ok(None);
    }

    let is_disjoint_verbatim =
        is_empty_base(hunk) && are_keys_disjoint(&left_fields, &right_fields, field_value_key);

    let content = if is_disjoint_verbatim {
        concat_verbatim_fragments(&hunk.left.text, &hunk.right.text, false)
    } else {
        let indent = detect_indent(if hunk.left.text.trim().is_empty() {
            &hunk.right.text
        } else {
            &hunk.left.text
        });
        format_struct_literal_fields(&merged_fields, indent)?
    };

    let confidence = compute_mixed_confidence(false, true, base_fields.is_some());
    Ok(Some(AstMergeResult {
        content,
        confidence,
        description: "Merged struct literal fields".to_string(),
    }))
}

fn format_struct_literal_fields(fields: &[FieldValue], indent: &str) -> Result<String, AstError> {
    if fields.is_empty() {
        return Ok(String::new());
    }

    let wrapped_tokens = quote::quote! {
        fn __weavr_dummy__() {
            let _ = __WeavrDummy__ {
                #(#fields,)*
            };
        }
    };
    let reparsed = syn::parse_file(&wrapped_tokens.to_string()).map_err(|e| {
        AstError::Internal(format!("failed to re-parse struct literal fields: {e}"))
    })?;
    let formatted = prettyplease::unparse(&reparsed);
    let raw_lines: Vec<&str> = formatted.lines().collect();

    if raw_lines.len() < 4 {
        return Err(AstError::Internal(
            "unexpected prettyplease output for struct literal fields".to_string(),
        ));
    }

    let inner = &raw_lines[2..raw_lines.len() - 2];
    Ok(reindent_lines(inner, 8, indent))
}

// ---------------------------------------------------------------------------
// 5. Enum variants fragment (`Vec<syn::Variant>`)
// ---------------------------------------------------------------------------

fn parse_enum_variants(text: &str) -> Option<Vec<Variant>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    let wrapped = format!("enum __WeavrDummy__ {{\n{trimmed}\n}}");
    let item = syn::parse_str::<ItemEnum>(&wrapped).ok()?;
    let variants: Vec<Variant> = item.variants.into_iter().collect();
    if variants.iter().any(|v| v.discriminant.is_some()) {
        return None;
    }
    Some(variants)
}

fn try_merge_enum_variants(hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
    if has_unclosed_paren_or_bracket(&hunk.context)
        || has_closing_paren_or_bracket_after(&hunk.context)
        || context_has_repr(&hunk.context)
    {
        return Ok(None);
    }
    if matches!(
        enclosing_block_kind(&hunk.context),
        Some(EnclosingBlock::Struct | EnclosingBlock::Match)
    ) {
        return Ok(None);
    }

    let Some(left_variants) = parse_enum_variants(&hunk.left.text) else {
        return Ok(None);
    };
    let Some(right_variants) = parse_enum_variants(&hunk.right.text) else {
        return Ok(None);
    };
    if left_variants.is_empty() && right_variants.is_empty() {
        return Ok(None);
    }

    // Disambiguation guard for unit-only variants (which look syntactically like
    // bare identifiers such as `foo,`): require either enclosing `enum` context
    // or (when no context was supplied) PascalCase identifiers with comma delimiters.
    let all_unit = left_variants
        .iter()
        .chain(right_variants.iter())
        .all(|v| matches!(v.fields, Fields::Unit));
    if all_unit {
        if hunk.context.before.is_empty() {
            let all_pascal = left_variants.iter().chain(right_variants.iter()).all(|v| {
                v.ident
                    .to_string()
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_uppercase())
            });
            let has_comma = hunk.left.text.contains(',') || hunk.right.text.contains(',');
            if !all_pascal || !has_comma {
                return Ok(None);
            }
        } else if enclosing_block_kind(&hunk.context) != Some(EnclosingBlock::Enum) {
            return Ok(None);
        }
    }

    let base_variants = match &hunk.base {
        Some(b) => {
            let Some(parsed) = parse_enum_variants(&b.text) else {
                return Ok(None);
            };
            Some(parsed)
        }
        None => None,
    };

    let variant_key = |v: &Variant| Some(v.ident.to_string());

    let Some(merged_variants) = merge_keyed_members(
        base_variants.as_deref(),
        &left_variants,
        &right_variants,
        variant_key,
    ) else {
        return Ok(None);
    };

    if slices_tokens_equal(&merged_variants, &left_variants)
        && slices_tokens_equal(&merged_variants, &right_variants)
    {
        return Ok(None);
    }

    let is_disjoint_verbatim =
        is_empty_base(hunk) && are_keys_disjoint(&left_variants, &right_variants, variant_key);

    let content = if is_disjoint_verbatim {
        concat_verbatim_fragments(&hunk.left.text, &hunk.right.text, false)
    } else {
        let indent = detect_indent(if hunk.left.text.trim().is_empty() {
            &hunk.right.text
        } else {
            &hunk.left.text
        });
        format_enum_variants(&merged_variants, indent)?
    };

    let confidence = compute_mixed_confidence(false, true, base_variants.is_some());
    Ok(Some(AstMergeResult {
        content,
        confidence,
        description: "Merged enum variants".to_string(),
    }))
}

fn format_enum_variants(variants: &[Variant], indent: &str) -> Result<String, AstError> {
    if variants.is_empty() {
        return Ok(String::new());
    }

    let wrapped_tokens = quote::quote! {
        enum __WeavrDummy__ {
            #(#variants,)*
        }
    };
    let reparsed = syn::parse_file(&wrapped_tokens.to_string())
        .map_err(|e| AstError::Internal(format!("failed to re-parse enum variants: {e}")))?;
    let formatted = prettyplease::unparse(&reparsed);
    let raw_lines: Vec<&str> = formatted.lines().collect();

    if raw_lines.len() < 2 {
        return Err(AstError::Internal(
            "unexpected prettyplease output for enum variants".to_string(),
        ));
    }

    let inner = &raw_lines[1..raw_lines.len() - 1];
    Ok(reindent_lines(inner, 4, indent))
}

// ---------------------------------------------------------------------------
// 6. Compound boundary split (non-recursive, depth-1)
// ---------------------------------------------------------------------------

/// Splits a compound hunk across a unique identical block-closing boundary
/// (e.g., `}\npub fn default_config() -> ServiceConfig {`) and resolves each
/// half independently via single-construct fragment merging.
///
/// Succeeds *only* when both halves resolve deterministically; if either half
/// is ambiguous or contains arbitrary statements, returns `Ok(None)`.
fn try_merge_compound_boundary(hunk: &ConflictHunk) -> Result<Option<AstMergeResult>, AstError> {
    let left_lines: Vec<&str> = hunk.left.text.lines().collect();
    let right_lines: Vec<&str> = hunk.right.text.lines().collect();
    if left_lines.len() < 3 || right_lines.len() < 3 {
        return Ok(None);
    }

    let base_lines: Option<Vec<&str>> = hunk.base.as_ref().map(|b| b.text.lines().collect());

    // Find a unique contiguous run of identical lines starting at a block-closing `}`
    // that splits both left and right into non-empty before/after regions.
    let Some(split) =
        find_unique_closing_boundary(&left_lines, &right_lines, base_lines.as_deref())
    else {
        return Ok(None);
    };

    let boundary_lines: Vec<String> = left_lines[split.left_start..split.left_end]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let boundary_text = boundary_lines.join("\n");

    let before_hunk = build_sub_hunk(
        hunk,
        left_lines[..split.left_start].join("\n"),
        right_lines[..split.right_start].join("\n"),
        split
            .base_range
            .map(|(bs, _)| base_lines.as_ref().unwrap()[..bs].join("\n")),
        HunkContext {
            before: hunk.context.before.clone(),
            after: boundary_lines.clone(),
            start_line_left: hunk.context.start_line_left,
            start_line_right: hunk.context.start_line_right,
        },
    );

    let after_hunk = build_sub_hunk(
        hunk,
        left_lines[split.left_end..].join("\n"),
        right_lines[split.right_end..].join("\n"),
        split
            .base_range
            .map(|(_, be)| base_lines.as_ref().unwrap()[be..].join("\n")),
        HunkContext {
            before: boundary_lines,
            after: hunk.context.after.clone(),
            start_line_left: hunk.context.start_line_left + split.left_end,
            start_line_right: hunk.context.start_line_right + split.right_end,
        },
    );

    let Some(before_res) = try_merge_single_fragment(&before_hunk)? else {
        return Ok(None);
    };
    let Some(after_res) = try_merge_single_fragment(&after_hunk)? else {
        return Ok(None);
    };

    let content = format!(
        "{}\n{boundary_text}\n{}",
        before_res.content, after_res.content
    );
    let confidence = before_res.confidence.min(after_res.confidence);
    let description = format!("{}; {}", before_res.description, after_res.description);

    Ok(Some(AstMergeResult {
        content,
        confidence,
        description,
    }))
}

struct BoundarySplit {
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
    base_range: Option<(usize, usize)>,
}

fn find_unique_closing_boundary(
    left: &[&str],
    right: &[&str],
    base: Option<&[&str]>,
) -> Option<BoundarySplit> {
    // Candidate starting indices in `left`: interior lines whose trimmed text starts with `}`
    // (closing a declaration block).
    let mut best: Option<BoundarySplit> = None;

    for l_start in 1..left.len() - 1 {
        let trimmed = left[l_start].trim();
        if !trimmed.starts_with('}') {
            continue;
        }

        // Try each matching `}` line in `right` and check uniqueness on the full
        // maximal contiguous identical boundary slice (not just the single `}` line).
        for r_start in 1..right.len() - 1 {
            if right[r_start] != left[l_start] {
                continue;
            }

            let mut len = 1;
            while l_start + len < left.len() - 1
                && r_start + len < right.len() - 1
                && left[l_start + len] == right[r_start + len]
            {
                len += 1;
            }

            let boundary = &left[l_start..l_start + len];
            // Ensure this exact boundary slice appears uniquely in both left and right
            if count_subslice(left, boundary) != 1 || count_subslice(right, boundary) != 1 {
                continue;
            }

            let base_range = if let Some(b) = base {
                let b_positions = find_subslice_positions(b, boundary);
                if b_positions.len() != 1 {
                    continue;
                }
                let bs = b_positions[0];
                Some((bs, bs + len))
            } else {
                None
            };

            if best.is_some() {
                // Multiple distinct closing boundaries — bail out rather than guessing
                return None;
            }
            best = Some(BoundarySplit {
                left_start: l_start,
                left_end: l_start + len,
                right_start: r_start,
                right_end: r_start + len,
                base_range,
            });
        }
    }

    best
}

fn count_subslice(haystack: &[&str], needle: &[&str]) -> usize {
    find_subslice_positions(haystack, needle).len()
}

fn find_subslice_positions(haystack: &[&str], needle: &[&str]) -> Vec<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return Vec::new();
    }
    haystack
        .windows(needle.len())
        .enumerate()
        .filter_map(|(i, w)| (w == needle).then_some(i))
        .collect()
}

fn build_sub_hunk(
    parent: &ConflictHunk,
    left: String,
    right: String,
    base: Option<String>,
    context: HunkContext,
) -> ConflictHunk {
    ConflictHunk::new(
        parent.id,
        HunkContent { text: left },
        HunkContent { text: right },
        base.map(|text| HunkContent { text }),
        context,
        HunkState::Unresolved,
    )
}

fn are_keys_disjoint<K, V>(left: &[V], right: &[V], key_fn: impl Fn(&V) -> Option<K>) -> bool
where
    K: Eq + std::hash::Hash,
{
    let mut left_keys = HashSet::with_capacity(left.len());
    for item in left {
        let Some(k) = key_fn(item) else {
            return false;
        };
        if !left_keys.insert(k) {
            return false;
        }
    }
    let mut right_keys = HashSet::with_capacity(right.len());
    for item in right {
        let Some(k) = key_fn(item) else {
            return false;
        };
        if left_keys.contains(&k) || !right_keys.insert(k) {
            return false;
        }
    }
    true
}
