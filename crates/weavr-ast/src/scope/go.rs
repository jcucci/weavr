//! Go enclosing scope extraction via `tree-sitter-go`.

use tree_sitter::{Node, Parser};

use super::ts_common::{
    find_child_containing_line, find_child_kind, header_before_body, node_contains_line,
    node_line_span, node_text, root_mostly_errors,
};
use super::{normalize_signature, EnclosingScope, ScopeFrame};

fn create_parser() -> Parser {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_go::LANGUAGE.into())
        .expect("failed to set Go language for tree-sitter");
    parser
}

/// Parses `source` as Go once and resolves enclosing scopes for all `lines`.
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
            ScopeFrame::into_enclosing_scope(&frames)
        })
        .collect();

    Some(scopes)
}

fn walk_node(node: Node<'_>, source: &str, target_line: usize, frames: &mut Vec<ScopeFrame>) {
    if node.is_error() || !node_contains_line(&node, target_line) {
        return;
    }

    match node.kind() {
        "function_declaration" => {
            if let Some(name) = field_text(&node, "name", source) {
                let header = header_before_body(
                    source,
                    node.start_byte(),
                    &node,
                    node.child_by_field_name("body"),
                );
                let (start_line, end_line) = node_line_span(&node);
                frames.push(ScopeFrame {
                    symbol: name,
                    header,
                    start_line,
                    end_line,
                });
            }
        }
        "method_declaration" => {
            if let Some(name) = field_text(&node, "name", source) {
                let receiver = extract_receiver_type(&node, source);
                let symbol = if receiver.is_empty() {
                    name
                } else {
                    format!("({receiver}) > {name}")
                };
                let header = header_before_body(
                    source,
                    node.start_byte(),
                    &node,
                    node.child_by_field_name("body"),
                );
                let (start_line, end_line) = node_line_span(&node);
                frames.push(ScopeFrame {
                    symbol,
                    header,
                    start_line,
                    end_line,
                });
            }
        }
        "type_spec" => {
            if let Some(name) = field_text(&node, "name", source) {
                let header = build_type_spec_header(&node, source);
                let (start_line, end_line) = node_line_span(&node);
                frames.push(ScopeFrame {
                    symbol: name,
                    header,
                    start_line,
                    end_line,
                });
            }
        }
        _ => {}
    }

    if let Some(child) = find_child_containing_line(&node, target_line) {
        walk_node(child, source, target_line, frames);
    }
}

fn field_text(node: &Node<'_>, field: &str, source: &str) -> Option<String> {
    let child = node.child_by_field_name(field)?;
    let text = normalize_signature(node_text(&child, source));
    (!text.is_empty()).then_some(text)
}

/// Extracts the receiver type text (e.g., `*Server` or `Server`) from a Go `method_declaration`.
fn extract_receiver_type(node: &Node<'_>, source: &str) -> String {
    let Some(receiver) = node.child_by_field_name("receiver") else {
        return String::new();
    };
    for i in 0..receiver.child_count() {
        let Some(child) = receiver.child(i) else {
            continue;
        };
        if child.kind() == "parameter_declaration" {
            if let Some(ty) = child.child_by_field_name("type") {
                return normalize_signature(node_text(&ty, source));
            }
        }
    }
    String::new()
}

/// Builds a compact Go type declaration header (e.g., `type ReconcileSummary struct`).
fn build_type_spec_header(type_spec: &Node<'_>, source: &str) -> String {
    if let Some(ty) = type_spec.child_by_field_name("type") {
        let body_start = match ty.kind() {
            "struct_type" => find_child_kind(&ty, "field_declaration_list").map(|n| n.start_byte()),
            "interface_type" => find_child_kind(&ty, "{").map(|n| n.start_byte()),
            _ => None,
        };
        if let Some(end_byte) = body_start {
            if end_byte >= type_spec.start_byte() && end_byte <= source.len() {
                let inner = normalize_signature(&source[type_spec.start_byte()..end_byte]);
                return format!("type {inner}");
            }
        }
    }
    let full = normalize_signature(node_text(type_spec, source));
    format!("type {full}")
}

#[cfg(test)]
mod tests {
    use weavr_core::Language;

    use crate::scope::find_enclosing_scope;

    #[test]
    fn top_level_func_method_and_struct() {
        let src = "\
package billing

import \"fmt\"

type ReconcileSummary struct {
	NetCents   int64
	EntryCount int
}

func CalculateFee(amountCents int64, expedited bool) int64 {
	base := amountCents / 100
	if expedited {
		return base + 500
	}
	return base
}

func (s *Server) HandleRequest(id string) error {
	fmt.Println(id)
	return nil
}
";
        assert!(find_enclosing_scope(src, Language::Go, 3).is_none());

        let st = find_enclosing_scope(src, Language::Go, 6).expect("inside ReconcileSummary");
        assert_eq!(st.symbol, "ReconcileSummary");
        assert_eq!(st.signature, "type ReconcileSummary struct");
        assert_eq!(st.start_line, 5);
        assert_eq!(st.end_line, 8);

        let func = find_enclosing_scope(src, Language::Go, 12).expect("inside CalculateFee");
        assert_eq!(func.symbol, "CalculateFee");
        assert_eq!(
            func.signature,
            "func CalculateFee(amountCents int64, expedited bool) int64"
        );
        assert_eq!(func.start_line, 10);
        assert_eq!(func.end_line, 16);

        let method = find_enclosing_scope(src, Language::Go, 19).expect("inside HandleRequest");
        assert_eq!(method.symbol, "(*Server) > HandleRequest");
        assert_eq!(
            method.signature,
            "func (s *Server) HandleRequest(id string) error"
        );
        assert_eq!(method.start_line, 18);
        assert_eq!(method.end_line, 21);
    }
}
