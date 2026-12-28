//! TypeScript / TSX enclosing scope extraction via `tree-sitter-typescript`.

use tree_sitter::{Node, Parser};

use super::ts_common::{
    find_child_containing_line, header_before_body, node_contains_line, node_line_span, node_text,
    root_mostly_errors, start_skipping_kind,
};
use super::{normalize_signature, EnclosingScope, ScopeFrame};

fn create_parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
        .expect("failed to set TypeScript/TSX language for tree-sitter");
    parser
}

/// Parses `source` as TypeScript/TSX once and resolves enclosing scopes for all `lines`.
pub(super) fn find_scopes(source: &str, lines: &[usize]) -> Option<Vec<Option<EnclosingScope>>> {
    let mut parser = create_parser();
    let tree = parser.parse(source, None)?;
    let root = tree.root_node();

    if root_mostly_errors(&root) {
        return None;
    }

    let scopes = lines
        .iter()
        .map(|&target_line| {
            if target_line == 0 {
                return None;
            }
            let mut frames = Vec::new();
            walk_node(root, source, target_line, None, &mut frames);
            ScopeFrame::into_enclosing_scope(&frames)
        })
        .collect();

    Some(scopes)
}

fn walk_node(
    node: Node<'_>,
    source: &str,
    target_line: usize,
    export_start: Option<usize>,
    frames: &mut Vec<ScopeFrame>,
) {
    if node.is_error() || !node_contains_line(&node, target_line) {
        return;
    }

    match node.kind() {
        "export_statement" => {
            walk_export_statement(node, source, target_line, frames);
            return;
        }
        "lexical_declaration" | "variable_declaration" => {
            if walk_variable_fn_declaration(node, source, target_line, export_start, frames) {
                return;
            }
        }
        "public_field_definition" | "field_definition" => {
            if walk_class_field_fn(node, source, target_line, frames) {
                return;
            }
        }
        _ => {
            if let Some(frame) = extract_frame(&node, source, export_start, target_line) {
                frames.push(frame);
            }
        }
    }

    if let Some(child) = find_child_containing_line(&node, target_line) {
        walk_node(child, source, target_line, None, frames);
    }
}

fn walk_export_statement(
    node: Node<'_>,
    source: &str,
    target_line: usize,
    frames: &mut Vec<ScopeFrame>,
) {
    let (start_byte, _) = start_skipping_kind(&node, "decorator");
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            if child.kind() != "decorator" && node_contains_line(&child, target_line) {
                walk_node(child, source, target_line, Some(start_byte), frames);
                return;
            }
        }
    }
}

fn extract_frame(
    node: &Node<'_>,
    source: &str,
    export_start: Option<usize>,
    target_line: usize,
) -> Option<ScopeFrame> {
    let (decl_start_byte, decl_start_line) = start_skipping_kind(node, "decorator");
    if target_line < decl_start_line {
        return None;
    }
    let start_byte = export_start.unwrap_or(decl_start_byte);
    match node.kind() {
        "function_declaration"
        | "generator_function_declaration"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration" => build_named_frame(
            node,
            source,
            start_byte,
            decl_start_line,
            node.child_by_field_name("body"),
            None,
        ),
        "method_definition" => build_named_frame(
            node,
            source,
            decl_start_byte,
            decl_start_line,
            node.child_by_field_name("body"),
            None,
        ),
        "module" | "internal_module" => build_named_frame(
            node,
            source,
            start_byte,
            decl_start_line,
            node.child_by_field_name("body"),
            Some("namespace "),
        ),
        "type_alias_declaration" => {
            let name = declaration_name(node, source)?;
            let value_node = node.child_by_field_name("value");
            let header = header_before_body(source, start_byte, node, value_node)
                .trim_end_matches('=')
                .trim_end()
                .to_string();
            let end_line = node_line_span(node).1.max(decl_start_line);
            Some(ScopeFrame {
                symbol: name,
                header,
                start_line: decl_start_line,
                end_line,
            })
        }
        _ => None,
    }
}

/// Handles class field arrow/function properties such as
/// `public handleClick = (e: Event): void => { ... }`.
fn walk_class_field_fn(
    node: Node<'_>,
    source: &str,
    target_line: usize,
    frames: &mut Vec<ScopeFrame>,
) -> bool {
    let Some(value) = node.child_by_field_name("value") else {
        return false;
    };
    if !matches!(value.kind(), "arrow_function" | "function_expression")
        || !node_contains_line(&value, target_line)
    {
        return false;
    }
    let (decl_start_byte, decl_start_line) = start_skipping_kind(&node, "decorator");
    if target_line < decl_start_line {
        return false;
    }
    let Some(name) = declaration_name(&node, source) else {
        return false;
    };
    let body = value.child_by_field_name("body");
    let header = header_before_body(source, decl_start_byte, &value, body);
    let end_line = node_line_span(&node).1.max(decl_start_line);
    frames.push(ScopeFrame {
        symbol: name,
        header,
        start_line: decl_start_line,
        end_line,
    });
    if let Some(b) = body {
        walk_node(b, source, target_line, None, frames);
    }
    true
}

/// Handles `export const foo = (a: number): number => { ... }` and function expressions.
fn walk_variable_fn_declaration(
    node: Node<'_>,
    source: &str,
    target_line: usize,
    export_start: Option<usize>,
    frames: &mut Vec<ScopeFrame>,
) -> bool {
    let decl_start = export_start.unwrap_or_else(|| node.start_byte());
    for i in 0..node.child_count() {
        let Some(child) = node.child(i) else {
            continue;
        };
        if child.kind() != "variable_declarator" || !node_contains_line(&child, target_line) {
            continue;
        }
        let Some(value) = child.child_by_field_name("value") else {
            continue;
        };
        if !matches!(value.kind(), "arrow_function" | "function_expression")
            || !node_contains_line(&value, target_line)
        {
            continue;
        }
        if let Some(name) = declaration_name(&child, source) {
            let body = value.child_by_field_name("body");
            let header = header_before_body(source, decl_start, &value, body);
            let (start_line, end_line) = node_line_span(&node);
            frames.push(ScopeFrame {
                symbol: name,
                header,
                start_line,
                end_line,
            });
            if let Some(b) = body {
                walk_node(b, source, target_line, None, frames);
            }
            return true;
        }
    }
    false
}

fn build_named_frame(
    node: &Node<'_>,
    source: &str,
    header_start_byte: usize,
    start_line: usize,
    body: Option<Node<'_>>,
    symbol_prefix: Option<&str>,
) -> Option<ScopeFrame> {
    let raw_name = declaration_name(node, source)?;
    let symbol = match symbol_prefix {
        Some(prefix) => format!("{prefix}{raw_name}"),
        None => raw_name,
    };
    let header = header_before_body(source, header_start_byte, node, body);
    let end_line = node_line_span(node).1.max(start_line);
    Some(ScopeFrame {
        symbol,
        header,
        start_line,
        end_line,
    })
}

fn declaration_name(node: &Node<'_>, source: &str) -> Option<String> {
    if let Some(name_node) = node.child_by_field_name("name") {
        let text = normalize_signature(node_text(&name_node, source));
        if !text.is_empty() {
            return Some(text);
        }
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            if matches!(
                child.kind(),
                "identifier" | "type_identifier" | "property_identifier"
            ) {
                let text = normalize_signature(node_text(&child, source));
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use weavr_core::Language;

    use crate::scope::find_enclosing_scope;

    #[test]
    fn top_level_function_and_arrow_function() {
        let src = "\
import { foo } from './foo';

export function calculateFee(amount: number, expedited: boolean): number {
  const base = amount * 0.02;
  return expedited ? base + 5 : base;
}

export const formatLabel = (name: string): string => {
  return name.trim();
};
";
        assert!(find_enclosing_scope(src, Language::TypeScript, 1).is_none());

        let fn_scope =
            find_enclosing_scope(src, Language::TypeScript, 4).expect("inside calculateFee");
        assert_eq!(fn_scope.symbol, "calculateFee");
        assert_eq!(
            fn_scope.signature,
            "export function calculateFee(amount: number, expedited: boolean): number"
        );
        assert_eq!(fn_scope.start_line, 3);
        assert_eq!(fn_scope.end_line, 6);

        let arrow = find_enclosing_scope(src, Language::TypeScript, 9).expect("inside formatLabel");
        assert_eq!(arrow.symbol, "formatLabel");
        assert_eq!(
            arrow.signature,
            "export const formatLabel = (name: string): string =>"
        );
        assert_eq!(arrow.start_line, 8);
        assert_eq!(arrow.end_line, 10);
    }

    #[test]
    fn nested_class_method_and_interface() {
        let src = "\
export interface ReconcileSummary {
  netCents: number;
  entryCount: number;
}

export class LedgerService {
  public async reconcile(entries: string[]): Promise<ReconcileSummary> {
    return { netCents: 0, entryCount: entries.length };
  }
}
";
        let iface =
            find_enclosing_scope(src, Language::TypeScript, 2).expect("inside ReconcileSummary");
        assert_eq!(iface.symbol, "ReconcileSummary");
        assert_eq!(iface.signature, "export interface ReconcileSummary");
        assert_eq!(iface.start_line, 1);
        assert_eq!(iface.end_line, 4);

        let method = find_enclosing_scope(src, Language::TypeScript, 8).expect("inside reconcile");
        assert_eq!(method.symbol, "LedgerService > reconcile");
        assert_eq!(
            method.signature,
            "export class LedgerService > public async reconcile(entries: string[]): Promise<ReconcileSummary>"
        );
        assert_eq!(method.start_line, 7);
        assert_eq!(method.end_line, 9);
    }

    #[test]
    fn class_field_arrow_function_decorators_and_partial_error_fallback() {
        let src = "\
@Injectable()
export class Handler {
  public handleClick = (id: string): void => {
    console.log(id);
  };
}
";
        let scope = find_enclosing_scope(src, Language::TypeScript, 4).expect("inside handleClick");
        assert_eq!(scope.symbol, "Handler > handleClick");
        assert_eq!(
            scope.signature,
            "export class Handler > public handleClick = (id: string): void =>"
        );
        assert_eq!(scope.start_line, 3);
        assert_eq!(scope.end_line, 5);

        // Localized syntax error on left in one of two functions falls back to right per hunk
        let conflicted = "\
export function healthy(): number {
  return 1;
}

export function broken(x: number): number {
<<<<<<< HEAD
  return (x + ;
=======
  return x + 1;
>>>>>>> branch
}
";
        let session =
            weavr_core::MergeSession::from_conflicted(conflicted, std::path::PathBuf::from("a.ts"))
                .unwrap();
        let scopes = crate::scope::resolve_hunk_scopes(&session, Language::TypeScript);
        let recovered = scopes[0]
            .as_ref()
            .expect("should recover scope from right side on localized left syntax error");
        assert_eq!(recovered.symbol, "broken");
        assert_eq!(
            recovered.signature,
            "export function broken(x: number): number"
        );
    }
}
