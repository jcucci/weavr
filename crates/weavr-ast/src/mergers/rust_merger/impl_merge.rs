//! Intra-item merging for matching Rust declarations (`impl`, `struct`, `enum`).
//!
//! When two conflict sides define the same declaration identity with differing
//! bodies, this module merges their members (impl methods/consts/types, named
//! struct fields, or enum variants) if all differences are disjoint or
//! resolvable via 3-way merge.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use quote::ToTokens;
use syn::{Field, Fields, Item, Variant};

use super::identity::ImplItemIdentity;
use super::tokens::{render_tokens, tokens_equal};

/// Attempts to merge two items that share the same identity but differ in content.
///
/// Supports `impl` blocks, named-field `struct` declarations, and `enum`
/// declarations (without `#[repr(...)]` or explicit discriminants). Returns
/// `None` for other item types or when any member conflict is detected.
pub(super) fn try_merge_matching_items(
    base: Option<&Item>,
    left: &Item,
    right: &Item,
) -> Option<(Item, String)> {
    match (left, right) {
        (Item::Impl(left_impl), Item::Impl(right_impl)) => {
            let base_impl = match base {
                Some(Item::Impl(b)) => Some(b),
                Some(_) => return None,
                None => None,
            };
            let merged = merge_impl_blocks(base_impl, left_impl, right_impl)?;
            let desc = format!("Merged impl {}", impl_description(left_impl));
            Some((merged, desc))
        }
        (Item::Struct(left_struct), Item::Struct(right_struct)) => {
            let base_struct = match base {
                Some(Item::Struct(b)) => Some(b),
                Some(_) => return None,
                None => None,
            };
            let merged = merge_structs(base_struct, left_struct, right_struct)?;
            let desc = format!("Merged struct {} fields", left_struct.ident);
            Some((merged, desc))
        }
        (Item::Enum(left_enum), Item::Enum(right_enum)) => {
            let base_enum = match base {
                Some(Item::Enum(b)) => Some(b),
                Some(_) => return None,
                None => None,
            };
            let merged = merge_enums(base_enum, left_enum, right_enum)?;
            let desc = format!("Merged enum {} variants", left_enum.ident);
            Some((merged, desc))
        }
        _ => None,
    }
}

/// Generic 2-way / 3-way ordered member merge by key.
///
/// Bails out (`None`) if any single side has duplicate keys, or if both sides
/// define/modify the same key differently, or if one side modifies a key that
/// the other side deleted.
pub(super) fn merge_keyed_members<K, V>(
    base: Option<&[V]>,
    left: &[V],
    right: &[V],
    key_fn: impl Fn(&V) -> Option<K>,
) -> Option<Vec<V>>
where
    K: Eq + Hash + Clone,
    V: ToTokens + Clone,
{
    let left_map = build_unique_map(left, &key_fn)?;
    let right_map = build_unique_map(right, &key_fn)?;

    if let Some(base_items) = base {
        let base_map = build_unique_map(base_items, &key_fn)?;
        let mut merged = Vec::new();
        let mut seen = HashSet::new();

        // Preserve base order first, then left additions, then right additions.
        let ordered_keys = base_items
            .iter()
            .chain(left.iter())
            .chain(right.iter())
            .filter_map(&key_fn);

        for key in ordered_keys {
            if !seen.insert(key.clone()) {
                continue;
            }
            match (base_map.get(&key), left_map.get(&key), right_map.get(&key)) {
                (Some(b), Some(l), Some(r)) => {
                    let l_changed = !tokens_equal(*b, *l);
                    let r_changed = !tokens_equal(*b, *r);
                    match (l_changed, r_changed) {
                        (false, false) => merged.push((*b).clone()),
                        (true, false) => merged.push((*l).clone()),
                        (false, true) => merged.push((*r).clone()),
                        (true, true) => {
                            if tokens_equal(*l, *r) {
                                merged.push((*l).clone());
                            } else {
                                return None;
                            }
                        }
                    }
                }
                (Some(b), Some(l), None) => {
                    if !tokens_equal(*b, *l) {
                        return None; // Left modified, right deleted
                    }
                }
                (Some(b), None, Some(r)) => {
                    if !tokens_equal(*b, *r) {
                        return None; // Right modified, left deleted
                    }
                }
                (Some(_) | None, None, None) => {}
                (None, Some(l), Some(r)) => {
                    if tokens_equal(*l, *r) {
                        merged.push((*l).clone());
                    } else {
                        return None;
                    }
                }
                (None, Some(l), None) => merged.push((*l).clone()),
                (None, None, Some(r)) => merged.push((*r).clone()),
            }
        }

        Some(merged)
    } else {
        let mut merged = Vec::new();
        let mut seen = HashSet::new();

        for item in left {
            let key = key_fn(item)?;
            seen.insert(key.clone());
            if let Some(right_item) = right_map.get(&key) {
                if tokens_equal(item, *right_item) {
                    merged.push(item.clone());
                } else {
                    return None;
                }
            } else {
                merged.push(item.clone());
            }
        }

        for item in right {
            let key = key_fn(item)?;
            if !seen.contains(&key) {
                merged.push(item.clone());
            }
        }

        Some(merged)
    }
}

fn build_unique_map<'a, K, V>(
    items: &'a [V],
    key_fn: &impl Fn(&V) -> Option<K>,
) -> Option<HashMap<K, &'a V>>
where
    K: Eq + Hash,
{
    let mut map = HashMap::with_capacity(items.len());
    for item in items {
        let key = key_fn(item)?;
        if map.insert(key, item).is_some() {
            return None;
        }
    }
    Some(map)
}

/// Checks whether two `syn::Generics` match, including their `where` clauses
/// (`syn::Generics`'s `ToTokens` omits `where_clause`).
fn generics_equal(a: &syn::Generics, b: &syn::Generics) -> bool {
    tokens_equal(a, b)
        && match (&a.where_clause, &b.where_clause) {
            (Some(wa), Some(wb)) => tokens_equal(wa, wb),
            (None, None) => true,
            _ => false,
        }
}

/// Checks whether two impl headers (everything except `items`) match.
fn impl_headers_equal(a: &syn::ItemImpl, b: &syn::ItemImpl) -> bool {
    let mut a_hdr = a.clone();
    a_hdr.items.clear();
    let mut b_hdr = b.clone();
    b_hdr.items.clear();
    tokens_equal(&a_hdr, &b_hdr)
}

/// Merges two impl blocks that target the same type (and trait).
fn merge_impl_blocks(
    base: Option<&syn::ItemImpl>,
    left: &syn::ItemImpl,
    right: &syn::ItemImpl,
) -> Option<Item> {
    if !impl_headers_equal(left, right) {
        return None;
    }
    if let Some(b) = base {
        if !impl_headers_equal(b, left) {
            return None;
        }
    }

    let base_items = base.map(|b| b.items.as_slice());
    let merged_items = merge_keyed_members(base_items, &left.items, &right.items, |item| {
        Some(ImplItemIdentity::from_impl_item(item))
    })?;

    let mut merged = left.clone();
    merged.items = merged_items;
    Some(Item::Impl(merged))
}

/// Checks whether two struct headers (attributes, visibility, name, generics) match.
fn struct_headers_equal(a: &syn::ItemStruct, b: &syn::ItemStruct) -> bool {
    a.attrs.len() == b.attrs.len()
        && a.attrs
            .iter()
            .zip(&b.attrs)
            .all(|(x, y)| tokens_equal(x, y))
        && tokens_equal(&a.vis, &b.vis)
        && a.ident == b.ident
        && generics_equal(&a.generics, &b.generics)
}

/// Merges two named-field `struct` items with identical headers.
fn merge_structs(
    base: Option<&syn::ItemStruct>,
    left: &syn::ItemStruct,
    right: &syn::ItemStruct,
) -> Option<Item> {
    if !struct_headers_equal(left, right) {
        return None;
    }
    if let Some(b) = base {
        if !struct_headers_equal(b, left) {
            return None;
        }
    }

    let (Fields::Named(left_named), Fields::Named(right_named)) = (&left.fields, &right.fields)
    else {
        // Tuple and unit structs are order-sensitive or have no named fields.
        return None;
    };

    let base_fields: Option<Vec<Field>> = match base {
        Some(b) => match &b.fields {
            Fields::Named(bn) => Some(bn.named.iter().cloned().collect()),
            _ => return None,
        },
        None => None,
    };

    let left_fields: Vec<Field> = left_named.named.iter().cloned().collect();
    let right_fields: Vec<Field> = right_named.named.iter().cloned().collect();

    let merged_fields = merge_keyed_members(
        base_fields.as_deref(),
        &left_fields,
        &right_fields,
        |f: &Field| f.ident.as_ref().map(ToString::to_string),
    )?;

    let mut merged = left.clone();
    if let Fields::Named(ref mut named) = merged.fields {
        named.named = merged_fields.into_iter().collect();
    }
    Some(Item::Struct(merged))
}

/// Returns whether an attribute list contains `#[repr(...)]`.
pub(super) fn has_repr_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("repr"))
}

/// Checks whether two enum headers (attributes, visibility, name, generics) match.
fn enum_headers_equal(a: &syn::ItemEnum, b: &syn::ItemEnum) -> bool {
    a.attrs.len() == b.attrs.len()
        && a.attrs
            .iter()
            .zip(&b.attrs)
            .all(|(x, y)| tokens_equal(x, y))
        && tokens_equal(&a.vis, &b.vis)
        && a.ident == b.ident
        && generics_equal(&a.generics, &b.generics)
}

/// Merges two `enum` items with identical headers and no ABI-sensitive repr or discriminants.
fn merge_enums(
    base: Option<&syn::ItemEnum>,
    left: &syn::ItemEnum,
    right: &syn::ItemEnum,
) -> Option<Item> {
    if !enum_headers_equal(left, right) {
        return None;
    }
    if let Some(b) = base {
        if !enum_headers_equal(b, left) {
            return None;
        }
    }

    if has_repr_attr(&left.attrs)
        || has_repr_attr(&right.attrs)
        || base.is_some_and(|b| has_repr_attr(&b.attrs))
    {
        return None;
    }

    let has_discriminant = |e: &syn::ItemEnum| e.variants.iter().any(|v| v.discriminant.is_some());
    if has_discriminant(left) || has_discriminant(right) || base.is_some_and(has_discriminant) {
        return None;
    }

    let base_variants: Option<Vec<Variant>> = base.map(|b| b.variants.iter().cloned().collect());
    let left_variants: Vec<Variant> = left.variants.iter().cloned().collect();
    let right_variants: Vec<Variant> = right.variants.iter().cloned().collect();

    let merged_variants = merge_keyed_members(
        base_variants.as_deref(),
        &left_variants,
        &right_variants,
        |v: &Variant| Some(v.ident.to_string()),
    )?;

    let mut merged = left.clone();
    merged.variants = merged_variants.into_iter().collect();
    Some(Item::Enum(merged))
}

/// Returns the rendered token string for an impl block, for description purposes.
pub(super) fn impl_description(item: &syn::ItemImpl) -> String {
    if let Some((ref path, _)) = item.trait_ {
        format!(
            "{} for {}",
            render_tokens(path),
            render_tokens(&item.self_ty)
        )
    } else {
        render_tokens(&item.self_ty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_item(code: &str) -> Item {
        let file = syn::parse_file(code).unwrap();
        file.items.into_iter().next().unwrap()
    }

    #[test]
    fn merge_disjoint_methods() {
        let left = parse_item("impl Foo { fn alpha(&self) -> i32 { 1 } }");
        let right = parse_item("impl Foo { fn beta(&self) -> i32 { 2 } }");
        let (merged, desc) =
            try_merge_matching_items(None, &left, &right).expect("disjoint methods should merge");
        let rendered = render_tokens(&merged);
        assert!(rendered.contains("alpha"));
        assert!(rendered.contains("beta"));
        assert!(desc.contains("Foo"));
    }

    #[test]
    fn merge_identical_methods_dedup() {
        let left = parse_item("impl Foo { fn alpha(&self) -> i32 { 1 } }");
        let right = parse_item("impl Foo { fn alpha(&self) -> i32 { 1 } }");
        let (merged, _) =
            try_merge_matching_items(None, &left, &right).expect("identical methods should dedup");
        let rendered = render_tokens(&merged);
        assert_eq!(rendered.matches("alpha").count(), 1);
    }

    #[test]
    fn conflicting_methods_returns_none() {
        let left = parse_item("impl Foo { fn alpha(&self) -> i32 { 1 } }");
        let right = parse_item("impl Foo { fn alpha(&self) -> i32 { 999 } }");
        assert!(try_merge_matching_items(None, &left, &right).is_none());
    }

    #[test]
    fn three_way_impl_deletion_respected() {
        let base = parse_item("impl Foo { fn a(&self) {} fn b(&self) {} }");
        let left = parse_item("impl Foo { fn a(&self) {} }");
        let right = parse_item("impl Foo { fn a(&self) {} fn b(&self) {} fn c(&self) {} }");
        let (merged, _) = try_merge_matching_items(Some(&base), &left, &right)
            .expect("3-way impl merge should succeed");
        let rendered = render_tokens(&merged);
        assert!(rendered.contains("fn a"));
        assert!(!rendered.contains("fn b"));
        assert!(rendered.contains("fn c"));
    }

    #[test]
    fn merge_disjoint_struct_fields() {
        let left = parse_item("pub struct Cfg { pub a: u32, pub b: u64 }");
        let right = parse_item("pub struct Cfg { pub a: u32, pub c: String }");
        let (merged, desc) = try_merge_matching_items(None, &left, &right)
            .expect("disjoint struct fields should merge");
        let rendered = render_tokens(&merged);
        assert!(rendered.contains("pub a"));
        assert!(rendered.contains("pub b"));
        assert!(rendered.contains("pub c"));
        assert!(desc.contains("struct Cfg"));
    }

    #[test]
    fn conflicting_struct_field_type_returns_none() {
        let left = parse_item("pub struct Cfg { pub a: u32 }");
        let right = parse_item("pub struct Cfg { pub a: u64 }");
        assert!(try_merge_matching_items(None, &left, &right).is_none());
    }

    #[test]
    fn tuple_struct_returns_none() {
        let left = parse_item("pub struct Pair(pub u32);");
        let right = parse_item("pub struct Pair(pub u32, pub u64);");
        assert!(try_merge_matching_items(None, &left, &right).is_none());
    }

    #[test]
    fn merge_disjoint_enum_variants() {
        let left = parse_item("pub enum Err { A, B(String) }");
        let right = parse_item("pub enum Err { A, C { code: u16 } }");
        let (merged, desc) = try_merge_matching_items(None, &left, &right)
            .expect("disjoint enum variants should merge");
        let rendered = render_tokens(&merged);
        assert!(rendered.contains('A'));
        assert!(rendered.contains('B'));
        assert!(rendered.contains('C'));
        assert!(desc.contains("enum Err"));
    }

    #[test]
    fn repr_enum_returns_none() {
        let left = parse_item("#[repr(u8)] pub enum Err { A, B }");
        let right = parse_item("#[repr(u8)] pub enum Err { A, C }");
        assert!(try_merge_matching_items(None, &left, &right).is_none());
    }

    #[test]
    fn explicit_discriminant_enum_returns_none() {
        let left = parse_item("pub enum Err { A = 1, B = 2 }");
        let right = parse_item("pub enum Err { A = 1, C = 3 }");
        assert!(try_merge_matching_items(None, &left, &right).is_none());
    }

    #[test]
    fn non_mergeable_items_return_none() {
        let left = parse_item("fn foo() {}");
        let right = parse_item("fn foo() { bar(); }");
        assert!(try_merge_matching_items(None, &left, &right).is_none());
    }
}
