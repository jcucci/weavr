//! Rust enclosing scope extraction via `syn` and `proc-macro2` `span-locations`.

use proc_macro2::{LineColumn, Span};
use syn::spanned::Spanned;
use syn::{
    Block, Fields, ImplItem, Item, ItemFn, ItemImpl, ItemMod, ItemTrait, MacroDelimiter, Stmt,
    TraitItem, Visibility,
};

use super::{normalize_signature, EnclosingScope, ScopeFrame};

/// Precomputed byte offsets of every 1-indexed line in a source string.
struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    fn new(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (idx, b) in source.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(idx + 1);
            }
        }
        Self { line_starts }
    }

    /// Converts a `proc_macro2::LineColumn` (1-indexed line, 0-indexed char column)
    /// into a UTF-8 byte offset within `source`.
    fn byte_offset(&self, source: &str, lc: LineColumn) -> Option<usize> {
        if lc.line == 0 {
            return None;
        }
        let line_start = *self.line_starts.get(lc.line - 1)?;
        let line_end = self
            .line_starts
            .get(lc.line)
            .copied()
            .unwrap_or(source.len());
        let line_slice = &source[line_start..line_end];

        if lc.column == 0 {
            return Some(line_start);
        }

        let mut chars = line_slice.char_indices();
        for _ in 0..lc.column {
            chars.next()?;
        }
        match chars.next() {
            Some((rel_byte, _)) => Some(line_start + rel_byte),
            None => Some(line_end),
        }
    }

    /// Slices `source` between two `LineColumn` positions and normalizes whitespace.
    fn slice_normalized(&self, source: &str, start: LineColumn, end: LineColumn) -> String {
        let Some(start_byte) = self.byte_offset(source, start) else {
            return String::new();
        };
        let Some(end_byte) = self.byte_offset(source, end) else {
            return String::new();
        };
        source
            .get(start_byte..end_byte)
            .map_or_else(String::new, normalize_signature)
    }
}

/// Shared lookup context threaded through recursive Rust AST walkers.
struct WalkCtx<'a> {
    source: &'a str,
    index: &'a LineIndex,
    target_line: usize,
}

impl WalkCtx<'_> {
    fn try_push_frame(
        &self,
        frames: &mut Vec<ScopeFrame>,
        symbol: String,
        decl_start: LineColumn,
        header_end: LineColumn,
        end_line: usize,
    ) -> bool {
        if self.target_line < decl_start.line || self.target_line > end_line {
            return false;
        }
        let header = self
            .index
            .slice_normalized(self.source, decl_start, header_end);
        frames.push(ScopeFrame {
            symbol,
            header,
            start_line: decl_start.line,
            end_line,
        });
        true
    }
}

/// Parses `source` as a Rust file once and resolves enclosing scopes for all `lines`.
pub(super) fn find_scopes(source: &str, lines: &[usize]) -> Option<Vec<Option<EnclosingScope>>> {
    let file = syn::parse_file(source).ok()?;
    let index = LineIndex::new(source);

    let scopes = lines
        .iter()
        .map(|&target_line| {
            if target_line == 0 {
                return None;
            }
            let ctx = WalkCtx {
                source,
                index: &index,
                target_line,
            };
            let mut frames = Vec::new();
            walk_items(&file.items, &ctx, &mut frames);
            ScopeFrame::into_enclosing_scope(&frames)
        })
        .collect();

    Some(scopes)
}

/// Returns the start span of a visibility modifier if explicit, otherwise `fallback`.
fn vis_or(vis: &Visibility, fallback: Span) -> Span {
    if matches!(vis, Visibility::Inherited) {
        fallback
    } else {
        vis.span()
    }
}

fn walk_items(items: &[Item], ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) {
    for item in items {
        if visit_item(item, ctx, frames) {
            return;
        }
    }
}

fn walk_block(block: &Block, ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) {
    for stmt in &block.stmts {
        if let Stmt::Item(item) = stmt {
            if visit_item(item, ctx, frames) {
                return;
            }
        }
    }
}

fn visit_item(item: &Item, ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) -> bool {
    match item {
        Item::Fn(f) => visit_fn_item(f, ctx, frames),
        Item::Impl(i) => visit_impl_item(i, ctx, frames),
        Item::Trait(t) => visit_trait_item(t, ctx, frames),
        Item::Mod(m) => visit_mod_item(m, ctx, frames),
        Item::Struct(_) | Item::Enum(_) | Item::Union(_) => visit_type_def_item(item, ctx, frames),
        Item::Const(_) | Item::Static(_) | Item::Type(_) | Item::Macro(_) => {
            visit_value_or_macro_item(item, ctx, frames)
        }
        _ => false,
    }
}

fn visit_fn_item(f: &ItemFn, ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) -> bool {
    let decl_start = vis_or(&f.vis, f.sig.span()).start();
    let header_end = f.block.brace_token.span.open().start();
    let end_line = f.block.brace_token.span.close().end().line;
    if !ctx.try_push_frame(
        frames,
        f.sig.ident.to_string(),
        decl_start,
        header_end,
        end_line,
    ) {
        return false;
    }
    walk_block(&f.block, ctx, frames);
    true
}

fn visit_impl_item(i: &ItemImpl, ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) -> bool {
    let decl_start = i
        .modifiers
        .defaultness
        .map(|d| d.span)
        .or_else(|| i.unsafety.map(|u| u.span))
        .unwrap_or(i.impl_token.span)
        .start();
    let end_line = i.brace_token.span.close().end().line;
    if ctx.target_line < decl_start.line || ctx.target_line > end_line {
        return false;
    }
    let self_ty =
        ctx.index
            .slice_normalized(ctx.source, i.self_ty.span().start(), i.self_ty.span().end());
    let symbol = if let Some((ref path, _)) = i.trait_ {
        let trait_path =
            ctx.index
                .slice_normalized(ctx.source, path.span().start(), path.span().end());
        format!("impl {trait_path} for {self_ty}")
    } else {
        format!("impl {self_ty}")
    };
    ctx.try_push_frame(
        frames,
        symbol,
        decl_start,
        i.brace_token.span.open().start(),
        end_line,
    );
    walk_impl_items(&i.items, ctx, frames);
    true
}

fn visit_trait_item(t: &ItemTrait, ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) -> bool {
    let kw_span = t
        .unsafety
        .map(|u| u.span)
        .or_else(|| t.modifiers.auto_token.map(|a| a.span))
        .unwrap_or(t.trait_token.span);
    let decl_start = vis_or(&t.vis, kw_span).start();
    let end_line = t.brace_token.span.close().end().line;
    if !ctx.try_push_frame(
        frames,
        format!("trait {}", t.ident),
        decl_start,
        t.brace_token.span.open().start(),
        end_line,
    ) {
        return false;
    }
    walk_trait_items(&t.items, ctx, frames);
    true
}

fn visit_mod_item(m: &ItemMod, ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) -> bool {
    let Some((brace, ref inner_items)) = m.content else {
        return false;
    };
    let kw_span = m.unsafety.map_or(m.mod_token.span, |u| u.span);
    let decl_start = vis_or(&m.vis, kw_span).start();
    let end_line = brace.span.close().end().line;
    if !ctx.try_push_frame(
        frames,
        format!("mod {}", m.ident),
        decl_start,
        brace.span.open().start(),
        end_line,
    ) {
        return false;
    }
    walk_items(inner_items, ctx, frames);
    true
}

fn visit_type_def_item(item: &Item, ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) -> bool {
    let (symbol, decl_start, header_end, end_line) = match item {
        Item::Struct(s) => {
            let header_end = match &s.fields {
                Fields::Named(n) => n.brace_token.span.open().start(),
                Fields::Unnamed(_) | Fields::Unit => s
                    .semi_token
                    .map_or_else(|| s.span().end(), |t| t.span.start()),
            };
            (
                s.ident.to_string(),
                vis_or(&s.vis, s.struct_token.span).start(),
                header_end,
                s.span().end().line,
            )
        }
        Item::Enum(e) => (
            e.ident.to_string(),
            vis_or(&e.vis, e.enum_token.span).start(),
            e.brace_token.span.open().start(),
            e.brace_token.span.close().end().line,
        ),
        Item::Union(u) => (
            u.ident.to_string(),
            vis_or(&u.vis, u.union_token.span).start(),
            u.fields.brace_token.span.open().start(),
            u.fields.brace_token.span.close().end().line,
        ),
        _ => return false,
    };
    ctx.try_push_frame(frames, symbol, decl_start, header_end, end_line)
}

fn visit_value_or_macro_item(item: &Item, ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) -> bool {
    let (symbol, decl_start, header_end, end_line) = match item {
        Item::Const(c) => (
            c.ident.to_string(),
            vis_or(&c.vis, c.const_token.span).start(),
            c.eq_token.span.start(),
            c.semi_token.span.end().line,
        ),
        Item::Static(s) => (
            s.ident.to_string(),
            vis_or(&s.vis, s.static_token.span).start(),
            s.eq_token.span.start(),
            s.semi_token.span.end().line,
        ),
        Item::Type(t) => (
            t.ident.to_string(),
            vis_or(&t.vis, t.type_token.span).start(),
            t.eq_token.span.start(),
            t.semi_token.span.end().line,
        ),
        Item::Macro(m) => {
            let Some(ref ident) = m.ident else {
                return false;
            };
            let delim_open = match m.mac.delimiter {
                MacroDelimiter::Paren(p) => p.span.open().start(),
                MacroDelimiter::Brace(b) => b.span.open().start(),
                MacroDelimiter::Bracket(b) => b.span.open().start(),
            };
            (
                ident.to_string(),
                m.mac.path.span().start(),
                delim_open,
                m.span().end().line,
            )
        }
        _ => return false,
    };
    ctx.try_push_frame(frames, symbol, decl_start, header_end, end_line)
}

fn push_impl_assoc_frame(
    ctx: &WalkCtx<'_>,
    frames: &mut Vec<ScopeFrame>,
    vis: &Visibility,
    kw_span: Span,
    symbol: String,
    eq_span: Span,
    semi_span: Span,
) -> bool {
    ctx.try_push_frame(
        frames,
        symbol,
        vis_or(vis, kw_span).start(),
        eq_span.start(),
        semi_span.end().line,
    )
}

fn walk_impl_items(items: &[ImplItem], ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) {
    for item in items {
        let matched = match item {
            ImplItem::Fn(m) => {
                let kw_span = m
                    .modifiers
                    .defaultness
                    .map_or_else(|| m.sig.span(), |d| d.span);
                let decl_start = vis_or(&m.vis, kw_span).start();
                let pushed = ctx.try_push_frame(
                    frames,
                    m.sig.ident.to_string(),
                    decl_start,
                    m.block.brace_token.span.open().start(),
                    m.block.brace_token.span.close().end().line,
                );
                if pushed {
                    walk_block(&m.block, ctx, frames);
                }
                pushed
            }
            ImplItem::Const(c) => push_impl_assoc_frame(
                ctx,
                frames,
                &c.vis,
                c.modifiers
                    .defaultness
                    .map_or(c.const_token.span, |d| d.span),
                c.ident.to_string(),
                c.eq_token.span,
                c.semi_token.span,
            ),
            ImplItem::Type(t) => push_impl_assoc_frame(
                ctx,
                frames,
                &t.vis,
                t.modifiers
                    .defaultness
                    .map_or(t.type_token.span, |d| d.span),
                t.ident.to_string(),
                t.eq_token.span,
                t.semi_token.span,
            ),
            _ => false,
        };
        if matched {
            return;
        }
    }
}

fn push_trait_assoc_frame(
    ctx: &WalkCtx<'_>,
    frames: &mut Vec<ScopeFrame>,
    symbol: String,
    kw_span: Span,
    default_eq_span: Option<Span>,
    semi_span: Span,
) -> bool {
    let header_end = default_eq_span.unwrap_or(semi_span).start();
    ctx.try_push_frame(
        frames,
        symbol,
        kw_span.start(),
        header_end,
        semi_span.end().line,
    )
}

fn walk_trait_items(items: &[TraitItem], ctx: &WalkCtx<'_>, frames: &mut Vec<ScopeFrame>) {
    for item in items {
        let matched = match item {
            TraitItem::Fn(m) => {
                let header_end = m.default.as_ref().map_or_else(
                    || {
                        m.semi_token
                            .map_or_else(|| m.span().end(), |s| s.span.start())
                    },
                    |b| b.brace_token.span.open().start(),
                );
                let pushed = ctx.try_push_frame(
                    frames,
                    m.sig.ident.to_string(),
                    m.sig.span().start(),
                    header_end,
                    m.span().end().line,
                );
                if pushed {
                    if let Some(ref block) = m.default {
                        walk_block(block, ctx, frames);
                    }
                }
                pushed
            }
            TraitItem::Const(c) => push_trait_assoc_frame(
                ctx,
                frames,
                c.ident.to_string(),
                c.const_token.span,
                c.default.as_ref().map(|(eq, _)| eq.span),
                c.semi_token.span,
            ),
            TraitItem::Type(t) => push_trait_assoc_frame(
                ctx,
                frames,
                t.ident.to_string(),
                t.type_token.span,
                t.default.as_ref().map(|(eq, _)| eq.span),
                t.semi_token.span,
            ),
            _ => false,
        };
        if matched {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use weavr_core::{Language, MergeSession};

    use crate::scope::{find_enclosing_scope, resolve_hunk_scopes};

    fn assert_rust_scope(
        src: &str,
        line: usize,
        symbol: &str,
        signature: &str,
        start_line: usize,
        end_line: usize,
    ) {
        let scope = find_enclosing_scope(src, Language::Rust, line)
            .unwrap_or_else(|| panic!("expected scope at line {line}"));
        assert_eq!(scope.symbol, symbol);
        assert_eq!(scope.signature, signature);
        assert_eq!(scope.start_line, start_line);
        assert_eq!(scope.end_line, end_line);
    }

    fn assert_single_conflict_scope(
        content: &str,
        filename: &str,
        symbol: &str,
        signature: &str,
        start_line: usize,
        end_line: usize,
    ) {
        let session = MergeSession::from_conflicted(content, PathBuf::from(filename)).unwrap();
        let scopes = resolve_hunk_scopes(&session, Language::Rust);
        let scope = scopes[0]
            .as_ref()
            .unwrap_or_else(|| panic!("expected scope for {filename}"));
        assert_eq!(scope.symbol, symbol);
        assert_eq!(scope.signature, signature);
        assert_eq!(scope.start_line, start_line);
        assert_eq!(scope.end_line, end_line);
    }

    #[test]
    fn top_level_function_and_imports() {
        let src = "\
use std::fmt;

/// Doc comment.
pub fn calculate_fee(amount_cents: i64, expedited: bool) -> i64 {
    let base = amount_cents / 100;
    if expedited { base + 500 } else { base }
}
";
        assert!(find_enclosing_scope(src, Language::Rust, 1).is_none());
        assert_rust_scope(
            src,
            6,
            "calculate_fee",
            "pub fn calculate_fee(amount_cents: i64, expedited: bool) -> i64",
            4,
            7,
        );
    }

    #[test]
    fn nested_impl_method_and_trait_impl() {
        let src = "\
impl MergeSession {
    pub fn apply_partial(&mut self) -> Result<PartialApplyResult, ApplyError> {
        let x = 1;
        Ok(x)
    }
}

impl fmt::Display for AccountTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, \"ok\")
    }
}
";
        assert_rust_scope(
            src,
            3,
            "impl MergeSession > apply_partial",
            "impl MergeSession > pub fn apply_partial(&mut self) -> Result<PartialApplyResult, ApplyError>",
            2,
            5,
        );
        assert_rust_scope(
            src,
            10,
            "impl fmt::Display for AccountTier > fmt",
            "impl fmt::Display for AccountTier > fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result",
            9,
            11,
        );
    }

    #[test]
    fn struct_and_nested_mod_scopes() {
        let src = "\
#[derive(Debug)]
pub struct ReconcileSummary {
    pub net_cents: i64,
    pub entry_count: usize,
}

#[cfg(test)]
mod tests {
    fn helper() {
        let a = 1;
    }
}
";
        assert_rust_scope(
            src,
            3,
            "ReconcileSummary",
            "pub struct ReconcileSummary",
            2,
            5,
        );
        assert_rust_scope(
            src,
            10,
            "mod tests > helper",
            "mod tests > fn helper()",
            9,
            11,
        );
    }

    #[test]
    fn conflicted_file_with_multiple_hunks_aligns_line_numbers() {
        let content = "\
<<<<<<< HEAD
use std::collections::BTreeSet;
=======
use std::collections::HashMap;
>>>>>>> branch

pub fn calculate_fee(amount_cents: i64, expedited: bool) -> i64 {
    let base = amount_cents / 100;
<<<<<<< HEAD
    base * 80 / 100
=======
    if expedited { base + 500 } else { base }
>>>>>>> branch
}

pub struct ReconcileSummary {
    pub net_cents: i64,
<<<<<<< HEAD
    pub unique_accounts: BTreeSet<String>,
=======
    pub totals_by_account: HashMap<String, i64>,
>>>>>>> branch
}
";
        let session = MergeSession::from_conflicted(content, PathBuf::from("ledger.rs")).unwrap();
        let scopes = resolve_hunk_scopes(&session, Language::Rust);
        assert_eq!(scopes.len(), 3);
        assert!(scopes[0].is_none(), "top-level import hunk has no scope");

        let fee = scopes[1].as_ref().expect("calculate_fee scope");
        assert_eq!(fee.symbol, "calculate_fee");
        assert_eq!(
            fee.signature,
            "pub fn calculate_fee(amount_cents: i64, expedited: bool) -> i64"
        );
        assert!(fee.start_line <= session.hunks()[1].context.start_line_left);
        assert!(session.hunks()[1].context.start_line_left <= fee.end_line);

        let summary = scopes[2].as_ref().expect("ReconcileSummary scope");
        assert_eq!(summary.symbol, "ReconcileSummary");
        assert_eq!(summary.signature, "pub struct ReconcileSummary");
        assert!(summary.start_line <= session.hunks()[2].context.start_line_left);
        assert!(session.hunks()[2].context.start_line_left <= summary.end_line);
    }

    #[test]
    fn unparsable_rust_gracefully_returns_none() {
        let content = "\
<<<<<<< HEAD
fn broken( { { {
=======
fn also_broken( { { {
>>>>>>> branch
";
        let session = MergeSession::from_conflicted(content, PathBuf::from("bad.rs")).unwrap();
        let scopes = resolve_hunk_scopes(&session, Language::Rust);
        assert_eq!(scopes, vec![None]);
    }

    #[test]
    fn falls_back_to_right_side_when_left_is_unparsable() {
        let content = "\
pub fn recover(x: i32) -> i32 {
<<<<<<< HEAD
    let broken = (x + ;
=======
    x + 1
>>>>>>> branch
}
";
        assert_single_conflict_scope(
            content,
            "recover.rs",
            "recover",
            "pub fn recover(x: i32) -> i32",
            1,
            7,
        );
    }

    #[test]
    fn empty_left_side_and_jj_snapshot_align_line_numbers() {
        let content = "\
pub struct Engine;

impl Engine {
    pub fn run(&self) -> usize {
<<<<<<< Conflict 1 of 1
+++++++ Side #1
------- Base
+++++++ Side #2
        42
>>>>>>> Conflict 1 of 1
    }
}
";
        assert_single_conflict_scope(
            content,
            "engine.rs",
            "impl Engine > run",
            "impl Engine > pub fn run(&self) -> usize",
            4,
            11,
        );
    }
}
