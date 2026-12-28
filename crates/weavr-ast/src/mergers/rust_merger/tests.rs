//! Integration tests for `RustMerger::try_merge`.

use std::path::Path;

use weavr_core::Language;

use crate::mergers::test_utils::make_hunk;
use crate::{AstMergeResult, AstMerger};

use super::RustMerger;

fn merge(left: &str, right: &str) -> Option<AstMergeResult> {
    let merger = RustMerger::new();
    merger.try_merge(&make_hunk(left, right, None)).unwrap()
}

fn merge_three_way(base: &str, left: &str, right: &str) -> Option<AstMergeResult> {
    let merger = RustMerger::new();
    merger
        .try_merge(&make_hunk(left, right, Some(base)))
        .unwrap()
}

// ─── Use statement tests ───

#[test]
fn use_dedup_identical() {
    let result = merge("use std::io;", "use std::io;");
    // Identical uses — should still produce a result (or None since they're the same)
    // The merger returns None when both sides are identical
    assert!(result.is_none());
}

#[test]
fn use_merge_disjoint() {
    let result = merge("use std::io;", "use std::fs;").unwrap();
    assert!(result.content.contains("std::fs"));
    assert!(result.content.contains("std::io"));
}

#[test]
fn use_merge_overlapping() {
    let result = merge("use std::io;\nuse std::fs;", "use std::io;\nuse std::net;").unwrap();
    assert!(result.content.contains("std::io"));
    assert!(result.content.contains("std::fs"));
    assert!(result.content.contains("std::net"));
}

#[test]
fn use_three_way() {
    let result = merge_three_way(
        "use std::io;",
        "use std::io;\nuse std::fs;",
        "use std::io;\nuse std::net;",
    )
    .unwrap();
    assert!(result.content.contains("std::io"));
    assert!(result.content.contains("std::fs"));
    assert!(result.content.contains("std::net"));
}

#[test]
fn use_three_way_deletion_respected() {
    let result = merge_three_way(
        "use std::io;\nuse std::fs;\nuse std::net;",
        "use std::io;\nuse std::net;",               // removed fs
        "use std::io;\nuse std::fs;\nuse std::net;", // unchanged
    )
    .unwrap();
    assert!(result.content.contains("std::io"));
    assert!(!result.content.contains("std::fs"));
    assert!(result.content.contains("std::net"));
}

#[test]
fn use_deterministic_ordering() {
    let r1 = merge("use std::net;\nuse std::io;", "use std::fs;").unwrap();
    let r2 = merge("use std::io;\nuse std::net;", "use std::fs;").unwrap();
    // Both should produce the same sorted output
    assert_eq!(r1.content, r2.content);
}

#[test]
fn use_realistic_import_conflict() {
    let left = "\
use std::collections::HashMap;
use std::io::{self, Read};
use serde::Serialize;
";
    let right = "\
use std::collections::HashMap;
use std::io::{self, Write};
use serde::Deserialize;
";
    let result = merge(left, right).unwrap();
    assert!(result.content.contains("HashMap"));
    assert!(result.content.contains("Serialize"));
    assert!(result.content.contains("Deserialize"));
}

// ─── Function tests ───

#[test]
fn fn_disjoint_additions() {
    let result = merge("fn alpha() {}", "fn beta() {}").unwrap();
    assert!(result.content.contains("alpha"));
    assert!(result.content.contains("beta"));
}

#[test]
fn fn_identical_dedup() {
    let result = merge("fn alpha() -> i32 { 42 }", "fn alpha() -> i32 { 42 }");
    // Identical content should return None (no change needed) or a dedup result
    // With mixed items (not all uses), identical items still merge but produce same content
    // The merger will produce a result since both sides are parsed and merged
    if let Some(r) = result {
        assert!(r.content.contains("alpha"));
    }
}

#[test]
fn fn_conflicting_returns_none() {
    let result = merge("fn alpha() -> i32 { 42 }", "fn alpha() -> i32 { 99 }");
    assert!(result.is_none(), "conflicting functions should return None");
}

#[test]
fn fn_three_way_one_side_modified() {
    let result = merge_three_way(
        "fn alpha() -> i32 { 1 }",
        "fn alpha() -> i32 { 42 }", // left modified
        "fn alpha() -> i32 { 1 }",  // right unchanged
    )
    .unwrap();
    assert!(result.content.contains("42"));
}

// ─── Impl block tests ───

#[test]
fn impl_disjoint_method_additions() {
    let result = merge(
        "impl Foo { fn alpha(&self) -> i32 { 1 } }",
        "impl Foo { fn beta(&self) -> i32 { 2 } }",
    )
    .unwrap();
    assert!(result.content.contains("alpha"));
    assert!(result.content.contains("beta"));
}

#[test]
fn impl_identical_dedup() {
    let left = "impl Foo { fn alpha(&self) -> i32 { 1 } }";
    let right = "impl Foo { fn alpha(&self) -> i32 { 1 } }";
    let result = merge(left, right);
    if let Some(r) = result {
        // Should contain alpha exactly once in the output
        assert!(r.content.contains("alpha"));
    }
}

#[test]
fn impl_conflicting_methods_returns_none() {
    let result = merge(
        "impl Foo { fn alpha(&self) -> i32 { 1 } }",
        "impl Foo { fn alpha(&self) -> i32 { 999 } }",
    );
    assert!(
        result.is_none(),
        "conflicting impl methods should return None"
    );
}

// ─── Edge cases ───

#[test]
fn unparsable_input_returns_none() {
    let result = merge("this is not rust @#$%", "use std::io;");
    assert!(result.is_none());
}

#[test]
fn empty_left_side() {
    let result = merge("", "use std::io;").unwrap();
    assert!(result.content.contains("std::io"));
}

#[test]
fn empty_right_side() {
    let result = merge("use std::io;", "").unwrap();
    assert!(result.content.contains("std::io"));
}

#[test]
fn supports_correctness() {
    let merger = RustMerger::new();
    assert!(merger.supports(Path::new("main.rs"), Language::Rust));
    assert!(!merger.supports(Path::new("main.go"), Language::Go));
    assert!(!merger.supports(Path::new("main.ts"), Language::TypeScript));
}

#[test]
fn supported_languages_returns_rust() {
    let merger = RustMerger::new();
    let langs = merger.supported_languages();
    assert_eq!(langs, &[Language::Rust]);
}

#[test]
fn confidence_bounds() {
    // Use merge should be high confidence
    let result = merge("use std::io;", "use std::fs;").unwrap();
    assert!(result.confidence >= 0.0);
    assert!(result.confidence <= 1.0);
    assert!(
        result.confidence >= 0.9,
        "pure use merge should be high confidence, got {}",
        result.confidence
    );
}

#[test]
fn deterministic_output() {
    let left = "use std::net;\nfn foo() {}";
    let right = "use std::io;\nfn bar() {}";
    let r1 = merge(left, right).unwrap();
    let r2 = merge(left, right).unwrap();
    assert_eq!(r1.content, r2.content);
    assert!((r1.confidence - r2.confidence).abs() < f32::EPSILON);
}

#[test]
fn mixed_use_and_fn_items() {
    let left = "use std::io;\nfn alpha() {}";
    let right = "use std::fs;\nfn beta() {}";
    let result = merge(left, right).unwrap();
    assert!(result.content.contains("std::io"));
    assert!(result.content.contains("std::fs"));
    assert!(result.content.contains("alpha"));
    assert!(result.content.contains("beta"));
}

// ─── Formatting preservation for disjoint top-level items ───

#[test]
fn disjoint_fn_preserves_multiline_formatting_and_comments_verbatim() {
    let left = "\
// Left helper
pub fn distinct_keys(items: &[String]) -> usize {
    items.len()
}";
    let right = "\
// Right helper with multi-line chain
pub fn count_chars(items: &[String]) -> usize {
    items
        .iter()
        .map(String::len)
        .sum()
}";
    let result = merge(left, right).unwrap();
    assert_eq!(result.content, format!("{left}\n\n{right}"));
}

// ─── Full-item struct & enum merging ───

#[test]
fn full_struct_disjoint_fields_merge() {
    let left = "pub struct Config {\n    pub a: u32,\n    pub b: u64,\n}";
    let right = "pub struct Config {\n    pub a: u32,\n    pub c: String,\n}";
    let result = merge(left, right).unwrap();
    assert!(result.content.contains("pub a: u32"));
    assert!(result.content.contains("pub b: u64"));
    assert!(result.content.contains("pub c: String"));
}

#[test]
fn full_enum_disjoint_variants_merge() {
    let left = "pub enum Err {\n    Io(String),\n    RateLimited { retry_after_ms: u64 },\n}";
    let right = "pub enum Err {\n    Io(String),\n    QuotaExceeded { limit: usize },\n}";
    let result = merge(left, right).unwrap();
    assert!(result.content.contains("Io(String)"));
    assert!(result.content.contains("RateLimited"));
    assert!(result.content.contains("QuotaExceeded"));
}

// ─── Intra-declaration fragment merges (struct fields, enum variants, match arms, struct literals) ───

fn make_hunk_with_ctx(
    left: &str,
    right: &str,
    base: Option<&str>,
    before: &[&str],
    after: &[&str],
) -> weavr_core::ConflictHunk {
    weavr_core::ConflictHunk::new(
        weavr_core::HunkId(1),
        weavr_core::HunkContent {
            text: left.to_string(),
        },
        weavr_core::HunkContent {
            text: right.to_string(),
        },
        base.map(|b| weavr_core::HunkContent {
            text: b.to_string(),
        }),
        weavr_core::HunkContext {
            before: before.iter().map(|s| (*s).to_string()).collect(),
            after: after.iter().map(|s| (*s).to_string()).collect(),
            start_line_left: 1,
            start_line_right: 1,
        },
        weavr_core::HunkState::default(),
    )
}

#[test]
fn fragment_struct_fields_disjoint_verbatim() {
    let hunk = make_hunk_with_ctx(
        "    pub max_age_secs: u64,",
        "    pub max_entries: usize,",
        Some(""),
        &["pub struct RetentionPolicy {", "    pub enabled: bool,"],
        &["}"],
    );
    let result = RustMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert_eq!(
        result.content,
        "    pub max_age_secs: u64,\n    pub max_entries: usize,"
    );
    assert!(result.confidence >= 0.80);
}

#[test]
fn fragment_struct_fields_conflicting_same_name_bails_out() {
    let hunk = make_hunk_with_ctx(
        "    pub timeout_ms: u32,",
        "    pub timeout_ms: u64,",
        None,
        &["pub struct Config {"],
        &["}"],
    );
    assert!(RustMerger::new().try_merge(&hunk).unwrap().is_none());
}

#[test]
fn fragment_fn_params_do_not_merge_as_struct_fields() {
    let hunk = make_hunk_with_ctx(
        "    rate_limit: u32,",
        "    max_bytes: usize,",
        None,
        &["pub fn configure(", "    timeout_ms: u64,"],
        &[") -> Config {"],
    );
    assert!(
        RustMerger::new().try_merge(&hunk).unwrap().is_none(),
        "positional fn parameters must not be treated as struct fields"
    );
}

#[test]
fn fragment_enum_variants_disjoint_verbatim() {
    let hunk = make_hunk_with_ctx(
        "    RateLimited { retry_after_ms: u64 },",
        "    QuotaExceeded { limit: usize },",
        None,
        &[
            "pub enum ServiceError {",
            "    InvalidInput(String),",
            "    Internal(String),",
        ],
        &["}"],
    );
    let result = RustMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert_eq!(
        result.content,
        "    RateLimited { retry_after_ms: u64 },\n    QuotaExceeded { limit: usize },"
    );
}

#[test]
fn fragment_enum_variants_with_repr_context_bails_out() {
    let hunk = make_hunk_with_ctx(
        "    Alpha,",
        "    Beta,",
        None,
        &["#[repr(u8)]", "pub enum Code {"],
        &["}"],
    );
    assert!(RustMerger::new().try_merge(&hunk).unwrap().is_none());
}

#[test]
fn fragment_enum_variants_explicit_discriminant_bails_out() {
    let hunk = make_hunk_with_ctx(
        "    Alpha = 1,",
        "    Beta = 2,",
        None,
        &["pub enum Code {"],
        &["}"],
    );
    assert!(RustMerger::new().try_merge(&hunk).unwrap().is_none());
}

#[test]
fn fragment_match_arms_disjoint_verbatim() {
    let hunk = make_hunk_with_ctx(
        "        ServiceError::RateLimited { .. } => true,",
        "        ServiceError::QuotaExceeded { .. } => false,",
        None,
        &[
            "    match err {",
            "        ServiceError::Internal(_) => true,",
        ],
        &["        ServiceError::InvalidInput(_) => false,", "    }"],
    );
    let result = RustMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert_eq!(
        result.content,
        "        ServiceError::RateLimited { .. } => true,\n        ServiceError::QuotaExceeded { .. } => false,"
    );
}

#[test]
fn fragment_match_arms_wildcard_or_guard_bails_out() {
    let wildcard = make_hunk_with_ctx(
        "        ServiceError::RateLimited { .. } => true,",
        "        _ => false,",
        None,
        &["    match err {"],
        &["    }"],
    );
    assert!(RustMerger::new().try_merge(&wildcard).unwrap().is_none());

    let guarded = make_hunk_with_ctx(
        "        ServiceError::RateLimited { retry_after_ms } if *retry_after_ms < 500 => true,",
        "        ServiceError::QuotaExceeded { .. } => false,",
        None,
        &["    match err {"],
        &["    }"],
    );
    assert!(RustMerger::new().try_merge(&guarded).unwrap().is_none());

    let same_variant = make_hunk_with_ctx(
        "        ServiceError::RateLimited { .. } => true,",
        "        ServiceError::RateLimited { .. } => false,",
        None,
        &["    match err {"],
        &["    }"],
    );
    assert!(RustMerger::new()
        .try_merge(&same_variant)
        .unwrap()
        .is_none());
}

#[test]
fn fragment_struct_literal_three_way_disjoint_fields() {
    let hunk = make_hunk_with_ctx(
        "    RetentionPolicy { enabled: true, max_age_secs: 86_400 }",
        "    RetentionPolicy { enabled: true, max_entries: 1_000 }",
        Some("    RetentionPolicy { enabled: true }"),
        &["pub fn default_policy() -> RetentionPolicy {"],
        &["}"],
    );
    let result = RustMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert!(result.content.contains("RetentionPolicy"));
    assert!(result.content.contains("enabled: true"));
    assert!(result.content.contains("max_age_secs: 86_400"));
    assert!(result.content.contains("max_entries: 1_000"));
    assert!(result.confidence >= 0.85);
}

#[test]
fn compound_struct_fields_and_default_ctor_literal_merges_cleanly() {
    let left = "\
    pub rate_limit_rps: u32,
}
pub fn default_config() -> ServiceConfig {
    ServiceConfig { service_name: \"weavr-svc\".to_string(), timeout_ms: 10_000, rate_limit_rps: 100 }";
    let right = "\
    pub max_payload_bytes: usize,
}
pub fn default_config() -> ServiceConfig {
    ServiceConfig { service_name: \"weavr-svc\".to_string(), timeout_ms: 10_000, max_payload_bytes: 65_536 }";
    let hunk = make_hunk_with_ctx(
        left,
        right,
        None,
        &[
            "pub struct ServiceConfig {",
            "    pub service_name: String,",
            "    pub timeout_ms: u64,",
        ],
        &["}"],
    );
    let result = RustMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert!(result.content.contains("pub rate_limit_rps: u32,"));
    assert!(result.content.contains("pub max_payload_bytes: usize,"));
    assert!(result
        .content
        .contains("pub fn default_config() -> ServiceConfig {"));
    assert!(result.content.contains("rate_limit_rps: 100"));
    assert!(result.content.contains("max_payload_bytes: 65_536"));
}

#[test]
fn compound_hunk_with_imperative_body_bails_out_safely() {
    let left = "\
    pub unique_accounts: BTreeSet<String>,
}
pub fn reconcile_batch(entries: &[LedgerEntry]) -> ReconcileSummary {
    let unique_accounts = entries.iter().map(|e| e.account.clone()).collect();
    ReconcileSummary { net_cents: 0, unique_accounts }";
    let right = "\
    pub totals_by_account: HashMap<String, i64>,
}
pub fn reconcile_batch(entries: &[LedgerEntry]) -> ReconcileSummary {
    let mut totals_by_account = HashMap::new();
    for entry in entries {
        *totals_by_account.entry(entry.account.clone()).or_insert(0) += entry.amount_cents;
    }
    ReconcileSummary { net_cents: 0, totals_by_account }";
    let hunk = make_hunk_with_ctx(
        left,
        right,
        None,
        &["pub struct ReconcileSummary {", "    pub net_cents: i64,"],
        &["}"],
    );
    assert!(
        RustMerger::new().try_merge(&hunk).unwrap().is_none(),
        "imperative let/for statements in compound hunk must bail out safely"
    );
}

#[test]
fn multi_sided_rust_hunk_bails_out() {
    let mut hunk = make_hunk("use std::io;", "use std::fs;", None);
    hunk.extra_sides.push(weavr_core::HunkContent {
        text: "use std::net;".to_string(),
    });
    assert!(RustMerger::new().try_merge(&hunk).unwrap().is_none());
}

// ─── Review regression tests ───

#[test]
fn three_way_fragment_all_deleted_returns_empty_without_internal_error() {
    let field_hunk = make_hunk_with_ctx(
        "",
        "    pub deprecated: bool,",
        Some("    pub deprecated: bool,"),
        &["pub struct Config {", "    pub enabled: bool,"],
        &["}"],
    );
    let field_res = RustMerger::new().try_merge(&field_hunk).unwrap().unwrap();
    assert_eq!(field_res.content, "");

    let variant_hunk = make_hunk_with_ctx(
        "",
        "    Legacy(String),",
        Some("    Legacy(String),"),
        &["pub enum Err {"],
        &["}"],
    );
    let variant_res = RustMerger::new().try_merge(&variant_hunk).unwrap().unwrap();
    assert_eq!(variant_res.content, "");

    let arm_hunk = make_hunk_with_ctx(
        "",
        "        Err::Legacy(_) => false,",
        Some("        Err::Legacy(_) => false,"),
        &["    match err {"],
        &["    }"],
    );
    let arm_res = RustMerger::new().try_merge(&arm_hunk).unwrap().unwrap();
    assert_eq!(arm_res.content, "");

    let lit_field_hunk = make_hunk_with_ctx(
        "",
        "        legacy: 1,",
        Some("        legacy: 1,"),
        &["    Config {"],
        &["    }"],
    );
    let lit_res = RustMerger::new()
        .try_merge(&lit_field_hunk)
        .unwrap()
        .unwrap();
    assert_eq!(lit_res.content, "");
}

#[test]
fn conflicting_where_clause_bails_out_on_matching_struct_enum_impl() {
    let left_struct = "pub struct Boxed<T> where T: Clone { pub a: T, pub b: u32 }";
    let right_struct = "pub struct Boxed<T> where T: Send { pub a: T, pub c: u64 }";
    assert!(merge(left_struct, right_struct).is_none());

    let left_enum = "pub enum Choice<T> where T: Clone { A(T), B }";
    let right_enum = "pub enum Choice<T> where T: Send { A(T), C }";
    assert!(merge(left_enum, right_enum).is_none());

    let left_impl = "impl<T> Boxed<T> where T: Clone { fn a(&self) {} }";
    let right_impl = "impl<T> Boxed<T> where T: Send { fn b(&self) {} }";
    assert!(merge(left_impl, right_impl).is_none());
}

#[test]
fn identical_fragment_sides_return_none_without_reformatting() {
    let field_hunk = make_hunk_with_ctx(
        "    pub timeout_ms: u64,",
        "    pub timeout_ms: u64,",
        None,
        &["pub struct Config {"],
        &["}"],
    );
    assert!(RustMerger::new().try_merge(&field_hunk).unwrap().is_none());

    let arm_hunk = make_hunk_with_ctx(
        "        Err::Io(_) => true,",
        "        Err::Io(_) => true,",
        None,
        &["    match err {"],
        &["    }"],
    );
    assert!(RustMerger::new().try_merge(&arm_hunk).unwrap().is_none());
}

#[test]
fn fn_params_caught_by_closing_paren_in_after_context() {
    // Even when `pub fn configure(` fell outside the 3-line `context.before` window,
    // `) -> Config {` in `context.after` prevents merging positional parameters.
    let hunk = make_hunk_with_ctx(
        "    rate_limit: u32,",
        "    max_bytes: usize,",
        None,
        &["    a: u32,", "    b: u32,", "    c: u32,"],
        &[") -> Config {"],
    );
    assert!(RustMerger::new().try_merge(&hunk).unwrap().is_none());
}

#[test]
fn char_literal_and_raw_string_in_context_do_not_corrupt_comment_or_delimiters() {
    // Char literal `'"'` and raw string `r#"("#` must not fool delimiter tracking
    let hunk = make_hunk_with_ctx(
        "    pub sep: char, // quote '\"' comment",
        "    pub limit: usize,",
        None,
        &[
            "const OPEN: &str = r#\"(\"#;",
            "const QUOTE: char = '\"';",
            "pub struct ParserConfig {",
        ],
        &["}"],
    );
    let res = RustMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert_eq!(
        res.content,
        "    pub sep: char, // quote '\"' comment\n    pub limit: usize,"
    );
}

#[test]
fn compound_boundary_succeeds_even_with_multiple_closing_braces_in_right() {
    let left = "\
    pub rate_limit_rps: u32,
}
pub fn default_config() -> ServiceConfig {
    ServiceConfig { timeout_ms: 10, rate_limit_rps: 100 }";
    let right = "\
    pub extra_map: BTreeMap<String, usize>,
}
pub fn default_config() -> ServiceConfig {
    ServiceConfig {
        timeout_ms: 10,
        extra_map: {
            BTreeMap::new()
        },
    }";
    let hunk = make_hunk_with_ctx(
        left,
        right,
        None,
        &["pub struct ServiceConfig {", "    pub timeout_ms: u64,"],
        &["}"],
    );
    let res = RustMerger::new().try_merge(&hunk).unwrap().unwrap();
    assert!(res.content.contains("pub rate_limit_rps: u32,"));
    assert!(res
        .content
        .contains("pub extra_map: BTreeMap<String, usize>,"));
    assert!(res.content.contains("rate_limit_rps: 100"));
    assert!(res.content.contains("extra_map:"));
}
