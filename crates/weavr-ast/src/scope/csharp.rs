//! C# enclosing scope extraction via `tree-sitter-c-sharp`.

use tree_sitter::{Node, Parser};

use super::ts_common::{
    find_child_containing_line, find_child_kind, header_before_body, node_contains_line,
    node_line_span, node_text, root_mostly_errors, start_skipping_kind,
};
use super::{normalize_signature, EnclosingScope, ScopeFrame};

fn create_parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_c_sharp::LANGUAGE.into())
        .expect("failed to set C# language for tree-sitter");
    parser
}

/// Parses `source` as C# once and resolves enclosing scopes for all `lines`.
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
            walk_node(root, source, target_line, &mut frames);
            // Handle sibling file-scoped namespace declarations (`namespace Foo.Bar;`)
            // when tree-sitter places subsequent types as siblings in `compilation_unit`.
            if !frames.is_empty() {
                if let Some(ns_frame) =
                    find_sibling_file_scoped_namespace(&root, source, target_line)
                {
                    if frames.first().is_none_or(|f| f.header != ns_frame.header) {
                        frames.insert(0, ns_frame);
                    }
                }
            }
            ScopeFrame::into_enclosing_scope(&frames)
        })
        .collect();

    Some(scopes)
}

fn find_sibling_file_scoped_namespace(
    root: &Node<'_>,
    source: &str,
    target_line: usize,
) -> Option<ScopeFrame> {
    for i in 0..root.child_count() {
        let Some(child) = root.child(i) else {
            continue;
        };
        if child.kind() == "file_scoped_namespace_declaration" {
            let (start_line, end_line) = node_line_span(&child);
            if target_line >= start_line {
                let name = declaration_name(&child, source)?;
                return Some(ScopeFrame {
                    symbol: name.clone(),
                    header: format!("namespace {name}"),
                    start_line,
                    end_line,
                });
            }
        }
    }
    None
}

fn walk_node(node: Node<'_>, source: &str, target_line: usize, frames: &mut Vec<ScopeFrame>) {
    if node.is_error() || !node_contains_line(&node, target_line) {
        return;
    }

    if node.kind() == "file_scoped_namespace_declaration" {
        walk_file_scoped_namespace(node, source, target_line, frames);
        return;
    }

    if let Some(frame) = extract_frame(&node, source, target_line) {
        frames.push(frame);
    }

    if let Some(child) = find_child_containing_line(&node, target_line) {
        walk_node(child, source, target_line, frames);
    }
}

fn walk_file_scoped_namespace(
    node: Node<'_>,
    source: &str,
    target_line: usize,
    frames: &mut Vec<ScopeFrame>,
) {
    // Only emit if the target line is actually inside a child declaration
    // (so top-level `using` directives or blank lines do not emit a bare namespace).
    let mut inner = Vec::new();
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            if node_contains_line(&child, target_line) {
                walk_node(child, source, target_line, &mut inner);
            }
        }
    }
    if !inner.is_empty() {
        if let Some(name) = declaration_name(&node, source) {
            let (start_line, end_line) = node_line_span(&node);
            frames.push(ScopeFrame {
                symbol: name.clone(),
                header: format!("namespace {name}"),
                start_line,
                end_line,
            });
        }
        frames.extend(inner);
    }
}

fn extract_frame(node: &Node<'_>, source: &str, target_line: usize) -> Option<ScopeFrame> {
    let (decl_start_byte, start_line) = start_skipping_kind(node, "attribute_list");
    let end_line = node_line_span(node).1.max(start_line);
    if target_line < start_line {
        return None;
    }

    match node.kind() {
        "namespace_declaration"
        | "class_declaration"
        | "struct_declaration"
        | "interface_declaration"
        | "record_declaration"
        | "record_struct_declaration"
        | "enum_declaration" => {
            let name = declaration_name(node, source)?;
            let header = header_before_body(
                source,
                decl_start_byte,
                node,
                node.child_by_field_name("body"),
            );
            Some(ScopeFrame {
                symbol: name,
                header,
                start_line,
                end_line,
            })
        }
        _ => extract_member_frame(node, source, decl_start_byte, start_line, end_line),
    }
}

fn extract_member_frame(
    node: &Node<'_>,
    source: &str,
    decl_start_byte: usize,
    start_line: usize,
    end_line: usize,
) -> Option<ScopeFrame> {
    let (symbol, body) = match node.kind() {
        "operator_declaration" => {
            let symbol = node
                .child_by_field_name("operator")
                .map(|op| normalize_signature(node_text(&op, source)))
                .filter(|s| !s.is_empty())
                .map_or_else(|| "operator".to_string(), |op| format!("operator {op}"));
            let body = node
                .child_by_field_name("body")
                .or_else(|| find_child_kind(node, "arrow_expression_clause"));
            (symbol, body)
        }
        "method_declaration"
        | "constructor_declaration"
        | "destructor_declaration"
        | "local_function_statement" => {
            let symbol = declaration_name(node, source)?;
            let body = node
                .child_by_field_name("body")
                .or_else(|| find_child_kind(node, "arrow_expression_clause"));
            (symbol, body)
        }
        "property_declaration" | "indexer_declaration" | "event_declaration" => {
            let symbol = declaration_name(node, source).unwrap_or_else(|| {
                if node.kind() == "indexer_declaration" {
                    "this[]".to_string()
                } else {
                    String::new()
                }
            });
            if symbol.is_empty() {
                return None;
            }
            let body = node
                .child_by_field_name("accessors")
                .or_else(|| find_child_kind(node, "accessor_list"))
                .or_else(|| find_child_kind(node, "arrow_expression_clause"));
            (symbol, body)
        }
        _ => return None,
    };

    let header = header_before_body(source, decl_start_byte, node, body);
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
            if matches!(child.kind(), "identifier" | "qualified_name") {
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

    fn assert_cs_scope(
        src: &str,
        line: usize,
        symbol: &str,
        signature: &str,
        start_line: usize,
        end_line: usize,
    ) {
        let scope = find_enclosing_scope(src, Language::CSharp, line)
            .unwrap_or_else(|| panic!("expected scope at line {line}"));
        assert_eq!(scope.symbol, symbol);
        assert_eq!(scope.signature, signature);
        assert_eq!(scope.start_line, start_line);
        assert_eq!(scope.end_line, end_line);
    }

    #[test]
    fn block_namespace_class_and_method() {
        let src = "\
using System;

namespace Weavr.Billing
{
    public class FeeCalculator
    {
        public decimal CalculateFee(decimal amount, bool expedited)
        {
            var fee = amount * 0.02m;
            return expedited ? fee + 5m : fee;
        }
    }
}
";
        assert!(find_enclosing_scope(src, Language::CSharp, 1).is_none());
        assert_cs_scope(
            src,
            9,
            "Weavr.Billing > FeeCalculator > CalculateFee",
            "namespace Weavr.Billing > public class FeeCalculator > public decimal CalculateFee(decimal amount, bool expedited)",
            7,
            11,
        );
    }

    #[test]
    fn file_scoped_namespace_and_record() {
        let src = "\
using System;

namespace Weavr.Billing;

public class LedgerService
{
    public int Reconcile(int count)
    {
        return count;
    }
}

public record Summary(long NetCents)
{
    public bool IsPositive()
    {
        return NetCents > 0;
    }
}
";
        assert!(find_enclosing_scope(src, Language::CSharp, 1).is_none());
        assert_cs_scope(
            src,
            9,
            "Weavr.Billing > LedgerService > Reconcile",
            "namespace Weavr.Billing > public class LedgerService > public int Reconcile(int count)",
            7,
            10,
        );
        assert_cs_scope(
            src,
            17,
            "Weavr.Billing > Summary > IsPositive",
            "namespace Weavr.Billing > public record Summary(long NetCents) > public bool IsPositive()",
            15,
            18,
        );
    }

    #[test]
    fn skips_attributes_handles_operators_and_same_name_namespace_class() {
        let src = "\
namespace Billing;

[Serializable]
public class Billing
{
    [HttpPost(\"/api/v1/calculate\")]
    [Authorize(Roles = \"Admin\")]
    public decimal Calculate(decimal amount)
    {
        return amount * 0.02m;
    }

    public static Billing operator +(Billing a, Billing b)
    {
        return a;
    }
}
";
        let method = find_enclosing_scope(src, Language::CSharp, 10).expect("inside Calculate");
        assert_eq!(method.symbol, "Billing > Billing > Calculate");
        assert_eq!(
            method.signature,
            "namespace Billing > public class Billing > public decimal Calculate(decimal amount)"
        );
        assert_eq!(method.start_line, 8);
        assert_eq!(method.end_line, 11);

        let op = find_enclosing_scope(src, Language::CSharp, 15).expect("inside operator +");
        assert_eq!(op.symbol, "Billing > Billing > operator +");
        assert_eq!(
            op.signature,
            "namespace Billing > public class Billing > public static Billing operator +(Billing a, Billing b)"
        );
        assert_eq!(op.start_line, 13);
        assert_eq!(op.end_line, 16);
    }
}
