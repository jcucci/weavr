"""S1 — Pure AST-resolvable scenario (Git, 3 Rust files ~500 LOC each, 9 AST hunks)."""

from __future__ import annotations

from .common import FileExpectation, ScenarioSpec, cargo_toml


def _make_domain_padding(module_prefix: str, count: int) -> str:
    """Generates clean, realistic, warning-free Rust helper functions to reach ~500 LOC/file."""
    blocks: list[str] = []
    for idx in range(1, count + 1):
        blocks.append(
            f"/// Computes deterministic checksum bucket #{idx} for `{module_prefix}` diagnostics.\n"
            f"pub fn {module_prefix}_bucket_{idx:02d}(input: u64, salt: u64) -> u64 {{\n"
            f"    let mixed = input.wrapping_mul({idx * 31 + 17}u64).wrapping_add(salt ^ {idx * 7}u64);\n"
            f"    let folded = (mixed >> 13) ^ (mixed << 5);\n"
            f"    let bounded = folded % {(idx * 97 + 101)}u64;\n"
            f"    bounded.wrapping_add({idx}u64)\n"
            f"}}\n"
        )
    return "\n".join(blocks)


def _build_catalog() -> tuple[str, str, str, str]:
    header_base = """//! Product catalog indexing and SKU query utilities.

use std::collections::BTreeMap;
"""
    header_left = """//! Product catalog indexing and SKU query utilities.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
"""
    header_right = """//! Product catalog indexing and SKU query utilities.

use std::collections::BTreeMap;
use std::collections::HashMap;
"""
    header_ref = """//! Product catalog indexing and SKU query utilities.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
"""

    middle_1 = """
/// Represents a single catalog record tracked by SKU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogItem {
    pub sku: String,
    pub category: String,
    pub price_cents: u64,
    pub active: bool,
}

/// Deterministic in-memory product catalog.
#[derive(Debug, Default, Clone)]
pub struct Catalog {
    items: BTreeMap<String, CatalogItem>,
}

impl Catalog {
    pub fn new() -> Self {
        Self {
            items: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, item: CatalogItem) {
        self.items.insert(item.sku.clone(), item);
    }

    pub fn get(&self, sku: &str) -> Option<&CatalogItem> {
        self.items.get(sku)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn total_value_cents(&self) -> u64 {
        self.items
            .values()
            .filter(|item| item.active)
            .map(|item| item.price_cents)
            .sum()
    }
}

""" + _make_domain_padding("catalog_alpha", 25) + """
// --- Extension helper anchor ---
"""

    fn_base = """pub fn baseline_sku_key(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}
"""
    fn_left = """pub fn baseline_sku_key(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

pub fn collect_unique_categories(items: &[CatalogItem]) -> BTreeSet<String> {
    items.iter().map(|item| item.category.clone()).collect()
}
pub const CATEGORY_INDEX_LABEL: &str = "categories";
"""
    fn_right = """pub fn baseline_sku_key(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

pub fn price_index_by_sku(items: &[CatalogItem]) -> HashMap<String, u64> {
    items
        .iter()
        .map(|item| (item.sku.clone(), item.price_cents))
        .collect()
}
pub const PRICE_INDEX_LABEL: &str = "prices";
"""
    fn_ref = """pub fn baseline_sku_key(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

pub fn collect_unique_categories(items: &[CatalogItem]) -> BTreeSet<String> {
    items.iter().map(|item| item.category.clone()).collect()
}
pub const CATEGORY_INDEX_LABEL: &str = "categories";

pub fn price_index_by_sku(items: &[CatalogItem]) -> HashMap<String, u64> {
    items
        .iter()
        .map(|item| (item.sku.clone(), item.price_cents))
        .collect()
}
pub const PRICE_INDEX_LABEL: &str = "prices";
"""

    middle_2 = "\n" + _make_domain_padding("catalog_beta", 25) + """
// --- Catalog impl extension anchor ---
"""

    impl_base = """pub fn catalog_extension_ready() -> bool {
    true
}
"""
    impl_left = """pub fn catalog_extension_ready() -> bool {
    true
}

pub const CATALOG_ACTIVE_OPS: u32 = 1;
impl Catalog {
    pub fn active_count(&self) -> usize {
        self.items.values().filter(|item| item.active).count()
    }
}
pub type ActiveCatalogCount = usize;
"""
    impl_right = """pub fn catalog_extension_ready() -> bool {
    true
}

pub const CATALOG_ARCHIVE_OPS: u32 = 1;
impl Catalog {
    pub fn archive_by_prefix(&mut self, prefix: &str) -> usize {
        let mut archived = 0;
        for (sku, item) in &mut self.items {
            if sku.starts_with(prefix) && item.active {
                item.active = false;
                archived += 1;
            }
        }
        archived
    }
}
pub type ArchivedCatalogCount = usize;
"""
    impl_ref = """pub fn catalog_extension_ready() -> bool {
    true
}

pub const CATALOG_ACTIVE_OPS: u32 = 1;
pub const CATALOG_ARCHIVE_OPS: u32 = 1;
impl Catalog {
    pub fn active_count(&self) -> usize {
        self.items.values().filter(|item| item.active).count()
    }

    pub fn archive_by_prefix(&mut self, prefix: &str) -> usize {
        let mut archived = 0;
        for (sku, item) in &mut self.items {
            if sku.starts_with(prefix) && item.active {
                item.active = false;
                archived += 1;
            }
        }
        archived
    }
}
pub type ActiveCatalogCount = usize;
pub type ArchivedCatalogCount = usize;
"""

    footer = """
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_catalog_operations() {
        let mut cat = Catalog::new();
        cat.insert(CatalogItem {
            sku: baseline_sku_key(" sku-1 "),
            category: "books".to_string(),
            price_cents: 1500,
            active: true,
        });
        assert_eq!(cat.len(), 1);
        assert_eq!(cat.total_value_cents(), 1500);
        assert!(catalog_extension_ready());
    }
}
"""
    return (
        header_base + middle_1 + fn_base + middle_2 + impl_base + footer,
        header_left + middle_1 + fn_left + middle_2 + impl_left + footer,
        header_right + middle_1 + fn_right + middle_2 + impl_right + footer,
        header_ref + middle_1 + fn_ref + middle_2 + impl_ref + footer,
    )


def _build_metrics() -> tuple[str, str, str, str]:
    header_base = """//! Deterministic telemetry and latency/throughput aggregation.

use std::cmp::Ordering;
"""
    header_left = """//! Deterministic telemetry and latency/throughput aggregation.

use std::cmp::Ordering;
use std::collections::VecDeque;
"""
    header_right = """//! Deterministic telemetry and latency/throughput aggregation.

use std::cmp::Ordering;
use std::num::NonZeroUsize;
"""
    header_ref = """//! Deterministic telemetry and latency/throughput aggregation.

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
"""

    middle_1 = """
/// Single timing sample in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub micros: u64,
    pub ok: bool,
}

pub fn sort_micros(samples: &[Sample]) -> Vec<u64> {
    let mut vals: Vec<u64> = samples.iter().map(|s| s.micros).collect();
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    vals
}

""" + _make_domain_padding("metrics_alpha", 25) + """
// --- Metrics types & constants anchor ---
"""

    types_base = """pub const BASE_WINDOW_MS: u64 = 1_000;
"""
    types_left = """pub const BASE_WINDOW_MS: u64 = 1_000;
pub const DEFAULT_BUCKET_MS: u64 = 250;

#[derive(Debug, Clone)]
pub struct LatencyWindow {
    samples: VecDeque<u64>,
    capacity: usize,
}

impl LatencyWindow {
    pub fn new(capacity: usize) -> Self {
        Self {
            samples: VecDeque::with_capacity(capacity),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&mut self, micros: u64) {
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(micros);
    }

    pub fn max_micros(&self) -> Option<u64> {
        self.samples.iter().copied().max()
    }
}
pub type LatencySampleMicros = u64;
"""
    types_right = """pub const BASE_WINDOW_MS: u64 = 1_000;
pub const MAX_SAMPLES: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThroughputCounter {
    events: u64,
    window_secs: NonZeroUsize,
}

impl ThroughputCounter {
    pub fn new(window_secs: NonZeroUsize) -> Self {
        Self {
            events: 0,
            window_secs,
        }
    }

    pub fn record(&mut self, count: u64) {
        self.events = self.events.saturating_add(count);
    }

    pub fn per_second(&self) -> u64 {
        self.events / (self.window_secs.get() as u64)
    }
}
pub type ThroughputRate = u64;
"""
    types_ref = """pub const BASE_WINDOW_MS: u64 = 1_000;
pub const DEFAULT_BUCKET_MS: u64 = 250;
pub const MAX_SAMPLES: usize = 4_096;

#[derive(Debug, Clone)]
pub struct LatencyWindow {
    samples: VecDeque<u64>,
    capacity: usize,
}

impl LatencyWindow {
    pub fn new(capacity: usize) -> Self {
        Self {
            samples: VecDeque::with_capacity(capacity),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&mut self, micros: u64) {
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(micros);
    }

    pub fn max_micros(&self) -> Option<u64> {
        self.samples.iter().copied().max()
    }
}
pub type LatencySampleMicros = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThroughputCounter {
    events: u64,
    window_secs: NonZeroUsize,
}

impl ThroughputCounter {
    pub fn new(window_secs: NonZeroUsize) -> Self {
        Self {
            events: 0,
            window_secs,
        }
    }

    pub fn record(&mut self, count: u64) {
        self.events = self.events.saturating_add(count);
    }

    pub fn per_second(&self) -> u64 {
        self.events / (self.window_secs.get() as u64)
    }
}
pub type ThroughputRate = u64;
"""

    middle_2 = "\n" + _make_domain_padding("metrics_beta", 25) + """
// --- Metrics aggregator functions anchor ---
"""

    agg_base = """pub fn success_count(samples: &[Sample]) -> usize {
    samples.iter().filter(|s| s.ok).count()
}
"""
    agg_left = """pub fn success_count(samples: &[Sample]) -> usize {
    samples.iter().filter(|s| s.ok).count()
}

pub fn p95_estimate(samples: &[Sample]) -> Option<u64> {
    let sorted = sort_micros(samples);
    if sorted.is_empty() {
        return None;
    }
    let idx = ((sorted.len() - 1) * 95) / 100;
    Some(sorted[idx])
}
pub const P95_PERCENTILE: usize = 95;
"""
    agg_right = """pub fn success_count(samples: &[Sample]) -> usize {
    samples.iter().filter(|s| s.ok).count()
}

pub fn moving_average(values: &[u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let sum: u64 = values.iter().copied().sum();
    Some(sum / (values.len() as u64))
}
pub const MOVING_AVG_MIN_LEN: usize = 1;
"""
    agg_ref = """pub fn success_count(samples: &[Sample]) -> usize {
    samples.iter().filter(|s| s.ok).count()
}

pub fn p95_estimate(samples: &[Sample]) -> Option<u64> {
    let sorted = sort_micros(samples);
    if sorted.is_empty() {
        return None;
    }
    let idx = ((sorted.len() - 1) * 95) / 100;
    Some(sorted[idx])
}
pub const P95_PERCENTILE: usize = 95;

pub fn moving_average(values: &[u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let sum: u64 = values.iter().copied().sum();
    Some(sum / (values.len() as u64))
}
pub const MOVING_AVG_MIN_LEN: usize = 1;
"""

    footer = """
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_metrics() {
        let samples = vec![
            Sample { micros: 120, ok: true },
            Sample { micros: 45, ok: false },
            Sample { micros: 80, ok: true },
        ];
        assert_eq!(sort_micros(&samples), vec![45, 80, 120]);
        assert_eq!(success_count(&samples), 2);
    }
}
"""
    return (
        header_base + middle_1 + types_base + middle_2 + agg_base + footer,
        header_left + middle_1 + types_left + middle_2 + agg_left + footer,
        header_right + middle_1 + types_right + middle_2 + agg_right + footer,
        header_ref + middle_1 + types_ref + middle_2 + agg_ref + footer,
    )


def _build_router() -> tuple[str, str, str, str]:
    header_base = """//! Deterministic URL route matching and path normalization.

use std::fmt;
"""
    header_left = """//! Deterministic URL route matching and path normalization.

use std::collections::BTreeMap;
use std::fmt;
"""
    header_right = """//! Deterministic URL route matching and path normalization.

use std::collections::HashSet;
use std::fmt;
"""
    header_ref = """//! Deterministic URL route matching and path normalization.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::fmt;
"""

    middle_1 = """
/// Registered route target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub path: String,
    pub handler: String,
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} -> {}", self.path, self.handler)
    }
}

/// Simple route registry.
#[derive(Debug, Default, Clone)]
pub struct Router {
    routes: Vec<Route>,
}

impl Router {
    pub fn new() -> Self {
        Self { routes: Vec::new() }
    }

    pub fn add(&mut self, path: impl Into<String>, handler: impl Into<String>) {
        self.routes.push(Route {
            path: path.into(),
            handler: handler.into(),
        });
    }

    pub fn find_exact(&self, path: &str) -> Option<&str> {
        self.routes
            .iter()
            .find(|r| r.path == path)
            .map(|r| r.handler.as_str())
    }
}

""" + _make_domain_padding("router_alpha", 25) + """
// --- Route parsing helpers anchor ---
"""

    fn_base = """pub fn is_root_path(path: &str) -> bool {
    path == "/"
}
"""
    fn_left = """pub fn is_root_path(path: &str) -> bool {
    path == "/"
}

pub fn normalize_route(path: &str) -> String {
    let trimmed = path.trim().trim_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        format!("/{trimmed}")
    }
}

pub fn route_table_map(routes: &[Route]) -> BTreeMap<String, String> {
    routes
        .iter()
        .map(|r| (normalize_route(&r.path), r.handler.clone()))
        .collect()
}
pub const ROUTE_MAP_PREFIX: &str = "/";
"""
    fn_right = """pub fn is_root_path(path: &str) -> bool {
    path == "/"
}

pub fn split_segments(path: &str) -> Vec<&str> {
    path.split('/').filter(|s| !s.is_empty()).collect()
}

pub fn distinct_handlers(routes: &[Route]) -> HashSet<String> {
    routes.iter().map(|r| r.handler.clone()).collect()
}
pub const ROUTE_SEGMENT_SEP: char = '/';
"""
    fn_ref = """pub fn is_root_path(path: &str) -> bool {
    path == "/"
}

pub fn normalize_route(path: &str) -> String {
    let trimmed = path.trim().trim_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        format!("/{trimmed}")
    }
}

pub fn route_table_map(routes: &[Route]) -> BTreeMap<String, String> {
    routes
        .iter()
        .map(|r| (normalize_route(&r.path), r.handler.clone()))
        .collect()
}
pub const ROUTE_MAP_PREFIX: &str = "/";

pub fn split_segments(path: &str) -> Vec<&str> {
    path.split('/').filter(|s| !s.is_empty()).collect()
}

pub fn distinct_handlers(routes: &[Route]) -> HashSet<String> {
    routes.iter().map(|r| r.handler.clone()).collect()
}
pub const ROUTE_SEGMENT_SEP: char = '/';
"""

    middle_2 = "\n" + _make_domain_padding("router_beta", 25) + """
// --- Router impl extension anchor ---
"""

    impl_base = """pub fn router_extension_ready() -> bool {
    true
}
"""
    impl_left = """pub fn router_extension_ready() -> bool {
    true
}

pub const ROUTER_PREFIX_MODE: &str = "longest";
impl Router {
    pub fn match_prefix(&self, path: &str) -> Option<&str> {
        self.routes
            .iter()
            .filter(|r| path.starts_with(&r.path))
            .max_by_key(|r| r.path.len())
            .map(|r| r.handler.as_str())
    }
}
pub type PrefixHandler<'a> = &'a str;
"""
    impl_right = """pub fn router_extension_ready() -> bool {
    true
}

pub const ROUTER_STATS_ENABLED: bool = true;
impl Router {
    pub fn registered_count(&self) -> usize {
        self.routes.len()
    }
}
pub type RouteCount = usize;
"""
    impl_ref = """pub fn router_extension_ready() -> bool {
    true
}

pub const ROUTER_PREFIX_MODE: &str = "longest";
pub const ROUTER_STATS_ENABLED: bool = true;
impl Router {
    pub fn match_prefix(&self, path: &str) -> Option<&str> {
        self.routes
            .iter()
            .filter(|r| path.starts_with(&r.path))
            .max_by_key(|r| r.path.len())
            .map(|r| r.handler.as_str())
    }

    pub fn registered_count(&self) -> usize {
        self.routes.len()
    }
}
pub type PrefixHandler<'a> = &'a str;
pub type RouteCount = usize;
"""

    footer = """
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_router() {
        let mut r = Router::new();
        r.add("/health", "health_check");
        assert_eq!(r.find_exact("/health"), Some("health_check"));
        assert!(router_extension_ready());
    }
}
"""
    return (
        header_base + middle_1 + fn_base + middle_2 + impl_base + footer,
        header_left + middle_1 + fn_left + middle_2 + impl_left + footer,
        header_right + middle_1 + fn_right + middle_2 + impl_right + footer,
        header_ref + middle_1 + fn_ref + middle_2 + impl_ref + footer,
    )


ACCEPTANCE_TESTS_RS = """use std::num::NonZeroUsize;
use weavr_eval_s1::catalog::{
    collect_unique_categories, price_index_by_sku, Catalog, CatalogItem,
};
use weavr_eval_s1::metrics::{
    moving_average, p95_estimate, LatencyWindow, Sample, ThroughputCounter, DEFAULT_BUCKET_MS,
    MAX_SAMPLES,
};
use weavr_eval_s1::router::{
    distinct_handlers, normalize_route, route_table_map, split_segments, Route, Router,
};

#[test]
fn catalog_preserves_both_branches() {
    let mut catalog = Catalog::new();
    let items = vec![
        CatalogItem {
            sku: "LEGACY-1".into(),
            category: "books".into(),
            price_cents: 1000,
            active: true,
        },
        CatalogItem {
            sku: "NEW-2".into(),
            category: "games".into(),
            price_cents: 2500,
            active: true,
        },
    ];
    for item in &items {
        catalog.insert(item.clone());
    }

    // Left branch semantics
    let cats = collect_unique_categories(&items);
    assert_eq!(cats.len(), 2);
    assert!(cats.contains("books"));
    assert_eq!(catalog.active_count(), 2);

    // Right branch semantics
    let prices = price_index_by_sku(&items);
    assert_eq!(prices.get("NEW-2"), Some(&2500));
    let archived = catalog.archive_by_prefix("LEGACY-");
    assert_eq!(archived, 1);
    assert_eq!(catalog.active_count(), 1);
}

#[test]
fn metrics_preserves_both_branches() {
    assert_eq!(DEFAULT_BUCKET_MS, 250);
    assert_eq!(MAX_SAMPLES, 4_096);

    // Left branch semantics
    let mut window = LatencyWindow::new(2);
    window.push(10);
    window.push(50);
    window.push(25);
    assert_eq!(window.max_micros(), Some(50));

    let samples = vec![
        Sample { micros: 10, ok: true },
        Sample { micros: 20, ok: true },
        Sample { micros: 100, ok: true },
    ];
    assert!(p95_estimate(&samples).is_some());

    // Right branch semantics
    let mut counter = ThroughputCounter::new(NonZeroUsize::new(5).unwrap());
    counter.record(50);
    assert_eq!(counter.per_second(), 10);
    assert_eq!(moving_average(&[10, 20, 30]), Some(20));
}

#[test]
fn router_preserves_both_branches() {
    let routes = vec![
        Route {
            path: "/api".into(),
            handler: "api_root".into(),
        },
        Route {
            path: "/api/v1".into(),
            handler: "api_v1".into(),
        },
    ];

    // Left branch semantics
    assert_eq!(normalize_route(" /api/v1/ "), "/api/v1");
    let map = route_table_map(&routes);
    assert_eq!(map.get("/api/v1").map(String::as_str), Some("api_v1"));

    // Right branch semantics
    assert_eq!(split_segments("/api/v1/users"), vec!["api", "v1", "users"]);
    let handlers = distinct_handlers(&routes);
    assert_eq!(handlers.len(), 2);

    let mut router = Router::new();
    router.add("/api", "api_root");
    router.add("/api/v1", "api_v1");
    assert_eq!(router.match_prefix("/api/v1/items"), Some("api_v1"));
    assert_eq!(router.registered_count(), 2);
}
"""


def build_s1() -> ScenarioSpec:
    cat_base, cat_left, cat_right, cat_ref = _build_catalog()
    met_base, met_left, met_right, met_ref = _build_metrics()
    rtr_base, rtr_left, rtr_right, rtr_ref = _build_router()

    lib_rs = "pub mod catalog;\npub mod metrics;\npub mod router;\n"

    return ScenarioSpec(
        scenario_id="S1",
        name="pure-ast-resolvable",
        description="3 Rust files (~500 LOC each) with 9 purely structural AST-resolvable conflicts",
        vcs="git",
        mode="resolve",
        crate_name="weavr_eval_s1",
        base_files={
            "Cargo.toml": cargo_toml("weavr_eval_s1", "S1 pure AST-resolvable eval scenario"),
            "src/lib.rs": lib_rs,
            "src/catalog.rs": cat_base,
            "src/metrics.rs": met_base,
            "src/router.rs": rtr_base,
        },
        left_files={
            "src/catalog.rs": cat_left,
            "src/metrics.rs": met_left,
            "src/router.rs": rtr_left,
        },
        right_files={
            "src/catalog.rs": cat_right,
            "src/metrics.rs": met_right,
            "src/router.rs": rtr_right,
        },
        reference_files={
            "src/catalog.rs": cat_ref,
            "src/metrics.rs": met_ref,
            "src/router.rs": rtr_ref,
        },
        base_commit_msg="Initial baseline catalog, metrics, and router crate",
        left_commit_msg="feat(left): add category sets, LatencyWindow/p95, and prefix routing",
        right_commit_msg="feat(right): add price index/archiving, ThroughputCounter/moving avg, and segment helpers",
        expected_files=[
            FileExpectation("src/catalog.rs", "rust", "git", 3, 3, 0),
            FileExpectation("src/metrics.rs", "rust", "git", 3, 3, 0),
            FileExpectation("src/router.rs", "rust", "git", 3, 3, 0),
        ],
        acceptance_tests_rs=ACCEPTANCE_TESTS_RS,
    )
