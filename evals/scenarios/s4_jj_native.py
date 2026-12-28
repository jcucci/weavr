"""S4 — Jujutsu (jj) native conflicts scenario (colocated jj, 3 Rust files, jj_diff + jj_snapshot)."""

from __future__ import annotations

from .common import FileExpectation, ScenarioSpec, cargo_toml


def _build_index() -> tuple[str, str, str, str]:
    base = """//! Snapshot key index helpers.

use std::collections::BTreeMap;

#[derive(Debug, Default, Clone)]
pub struct SnapshotIndex {
    entries: BTreeMap<String, u64>,
}

impl SnapshotIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, key: impl Into<String>, rev: u64) {
        self.entries.insert(key.into(), rev);
    }

    pub fn rev_of(&self, key: &str) -> Option<u64> {
        self.entries.get(key).copied()
    }
}

// --- Index query utilities ---

pub fn entry_count(index: &SnapshotIndex) -> usize {
    index.entries.len()
}
"""
    left = """//! Snapshot key index helpers.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

#[derive(Debug, Default, Clone)]
pub struct SnapshotIndex {
    entries: BTreeMap<String, u64>,
}

impl SnapshotIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, key: impl Into<String>, rev: u64) {
        self.entries.insert(key.into(), rev);
    }

    pub fn rev_of(&self, key: &str) -> Option<u64> {
        self.entries.get(key).copied()
    }
}

// --- Index query utilities ---

pub fn entry_count(index: &SnapshotIndex) -> usize {
    index.entries.len()
}

pub fn keys_at_or_above(index: &SnapshotIndex, min_rev: u64) -> BTreeSet<String> {
    index
        .entries
        .iter()
        .filter(|(_, &rev)| rev >= min_rev)
        .map(|(k, _)| k.clone())
        .collect()
}
pub const REV_FILTER_INCLUSIVE: bool = true;
"""
    right = """//! Snapshot key index helpers.

use std::collections::BTreeMap;
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct SnapshotIndex {
    entries: BTreeMap<String, u64>,
}

impl SnapshotIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, key: impl Into<String>, rev: u64) {
        self.entries.insert(key.into(), rev);
    }

    pub fn rev_of(&self, key: &str) -> Option<u64> {
        self.entries.get(key).copied()
    }
}

// --- Index query utilities ---

pub fn entry_count(index: &SnapshotIndex) -> usize {
    index.entries.len()
}

pub fn count_by_rev(index: &SnapshotIndex) -> HashMap<u64, usize> {
    let mut counts = HashMap::new();
    for &rev in index.entries.values() {
        *counts.entry(rev).or_insert(0) += 1;
    }
    counts
}
pub const REV_HISTOGRAM_KIND: &str = "hash_map";
"""
    ref = """//! Snapshot key index helpers.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct SnapshotIndex {
    entries: BTreeMap<String, u64>,
}

impl SnapshotIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, key: impl Into<String>, rev: u64) {
        self.entries.insert(key.into(), rev);
    }

    pub fn rev_of(&self, key: &str) -> Option<u64> {
        self.entries.get(key).copied()
    }
}

// --- Index query utilities ---

pub fn entry_count(index: &SnapshotIndex) -> usize {
    index.entries.len()
}

pub fn keys_at_or_above(index: &SnapshotIndex, min_rev: u64) -> BTreeSet<String> {
    index
        .entries
        .iter()
        .filter(|(_, &rev)| rev >= min_rev)
        .map(|(k, _)| k.clone())
        .collect()
}
pub const REV_FILTER_INCLUSIVE: bool = true;

pub fn count_by_rev(index: &SnapshotIndex) -> HashMap<u64, usize> {
    let mut counts = HashMap::new();
    for &rev in index.entries.values() {
        *counts.entry(rev).or_insert(0) += 1;
    }
    counts
}
pub const REV_HISTOGRAM_KIND: &str = "hash_map";
"""
    return base, left, right, ref


def _build_codec() -> tuple[str, str, str, str]:
    base = """//! Wire frame encoding for snapshot replication.

/// Encodes a key/value snapshot record into a line frame.
pub fn encode_frame(key: &str, payload: &str) -> String {
    format!("{key}={payload}")
}

// --- Frame helper utilities ---

pub fn is_empty_payload(payload: &str) -> bool {
    payload.is_empty()
}
"""
    left = """//! Wire frame encoding for snapshot replication.

/// Encodes a key/value snapshot record into a line frame.
pub fn encode_frame(key: &str, payload: &str) -> String {
    format!("v2:{key}={payload}")
}

// --- Frame helper utilities ---

pub fn is_empty_payload(payload: &str) -> bool {
    payload.is_empty()
}

pub fn has_v2_header(frame: &str) -> bool {
    frame.starts_with("v2:")
}
pub const FRAME_VERSION_PREFIX: &str = "v2:";
"""
    right = """//! Wire frame encoding for snapshot replication.

/// Encodes a key/value snapshot record into a line frame.
pub fn encode_frame(key: &str, payload: &str) -> String {
    format!("{key}={payload};len={}", payload.len())
}

// --- Frame helper utilities ---

pub fn is_empty_payload(payload: &str) -> bool {
    payload.is_empty()
}

pub fn extract_len_trailer(frame: &str) -> Option<usize> {
    frame.rsplit_once(";len=")?.1.parse().ok()
}
pub const FRAME_LEN_MARKER: &str = ";len=";
"""
    ref = """//! Wire frame encoding for snapshot replication.

/// Encodes a key/value snapshot record into a line frame.
pub fn encode_frame(key: &str, payload: &str) -> String {
    format!("v2:{key}={payload};len={}", payload.len())
}

// --- Frame helper utilities ---

pub fn is_empty_payload(payload: &str) -> bool {
    payload.is_empty()
}

pub fn has_v2_header(frame: &str) -> bool {
    frame.starts_with("v2:")
}
pub const FRAME_VERSION_PREFIX: &str = "v2:";

pub fn extract_len_trailer(frame: &str) -> Option<usize> {
    frame.rsplit_once(";len=")?.1.parse().ok()
}
pub const FRAME_LEN_MARKER: &str = ";len=";
"""
    return base, left, right, ref


def _build_policy() -> tuple[str, str, str, str]:
    base = """//! Snapshot retention policy settings (materialized with jj_snapshot markers).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub enabled: bool,
}
pub fn default_policy() -> RetentionPolicy {
    RetentionPolicy { enabled: true }
}

// --- Policy inspection helpers ---

pub fn is_active(policy: &RetentionPolicy) -> bool {
    policy.enabled
}
"""
    left = """//! Snapshot retention policy settings (materialized with jj_snapshot markers).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub enabled: bool,
    pub max_age_secs: u64,
}
pub fn default_policy() -> RetentionPolicy {
    RetentionPolicy { enabled: true, max_age_secs: 86_400 }
}

// --- Policy inspection helpers ---

pub fn is_active(policy: &RetentionPolicy) -> bool {
    policy.enabled
}

pub fn is_expired(policy: &RetentionPolicy, age_secs: u64) -> bool {
    policy.enabled && age_secs > policy.max_age_secs
}
pub const DEFAULT_MAX_AGE_SECS: u64 = 86_400;
"""
    right = """//! Snapshot retention policy settings (materialized with jj_snapshot markers).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub enabled: bool,
    pub max_entries: usize,
}
pub fn default_policy() -> RetentionPolicy {
    RetentionPolicy { enabled: true, max_entries: 1_000 }
}

// --- Policy inspection helpers ---

pub fn is_active(policy: &RetentionPolicy) -> bool {
    policy.enabled
}

pub fn exceeds_capacity(policy: &RetentionPolicy, count: usize) -> bool {
    policy.enabled && count > policy.max_entries
}
pub const DEFAULT_MAX_ENTRIES: usize = 1_000;
"""
    ref = """//! Snapshot retention policy settings (materialized with jj_snapshot markers).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub enabled: bool,
    pub max_age_secs: u64,
    pub max_entries: usize,
}
pub fn default_policy() -> RetentionPolicy {
    RetentionPolicy {
        enabled: true,
        max_age_secs: 86_400,
        max_entries: 1_000,
    }
}

// --- Policy inspection helpers ---

pub fn is_active(policy: &RetentionPolicy) -> bool {
    policy.enabled
}

pub fn is_expired(policy: &RetentionPolicy, age_secs: u64) -> bool {
    policy.enabled && age_secs > policy.max_age_secs
}
pub const DEFAULT_MAX_AGE_SECS: u64 = 86_400;

pub fn exceeds_capacity(policy: &RetentionPolicy, count: usize) -> bool {
    policy.enabled && count > policy.max_entries
}
pub const DEFAULT_MAX_ENTRIES: usize = 1_000;
"""
    return base, left, right, ref


ACCEPTANCE_TESTS_RS = """use weavr_eval_s4::codec::{encode_frame, extract_len_trailer, has_v2_header};
use weavr_eval_s4::index::{count_by_rev, keys_at_or_above, SnapshotIndex};
use weavr_eval_s4::policy::{default_policy, exceeds_capacity, is_expired};

#[test]
fn index_preserves_both_branches() {
    let mut idx = SnapshotIndex::new();
    idx.put("alpha", 1);
    idx.put("beta", 3);
    idx.put("gamma", 3);

    let recent = keys_at_or_above(&idx, 2);
    assert_eq!(recent.len(), 2);
    assert!(recent.contains("beta"));

    let by_rev = count_by_rev(&idx);
    assert_eq!(by_rev.get(&3), Some(&2));
}

#[test]
fn codec_combines_v2_header_and_len_trailer() {
    let frame = encode_frame("k1", "hello");
    assert!(has_v2_header(&frame), "missing v2 header in {frame}");
    assert_eq!(extract_len_trailer(&frame), Some(5));
    assert_eq!(frame, "v2:k1=hello;len=5");
}

#[test]
fn policy_combines_age_and_capacity_limits() {
    let policy = default_policy();
    assert_eq!(policy.max_age_secs, 86_400);
    assert_eq!(policy.max_entries, 1_000);
    assert!(is_expired(&policy, 90_000));
    assert!(!is_expired(&policy, 100));
    assert!(exceeds_capacity(&policy, 1_001));
    assert!(!exceeds_capacity(&policy, 500));
}
"""


def build_s4() -> ScenarioSpec:
    idx_b, idx_l, idx_r, idx_ref = _build_index()
    cod_b, cod_l, cod_r, cod_ref = _build_codec()
    pol_b, pol_l, pol_r, pol_ref = _build_policy()

    lib_rs = "pub mod codec;\npub mod index;\npub mod policy;\n"

    return ScenarioSpec(
        scenario_id="S4",
        name="jj-native-conflicts",
        description="Colocated Jujutsu (jj) repo with jj_diff and jj_snapshot markers across 3 Rust files",
        vcs="jj",
        mode="resolve",
        crate_name="weavr_eval_s4",
        base_files={
            "Cargo.toml": cargo_toml("weavr_eval_s4", "S4 Jujutsu native conflicts eval scenario"),
            "src/lib.rs": lib_rs,
            "src/index.rs": idx_b,
            "src/codec.rs": cod_b,
            "src/policy.rs": pol_b,
        },
        left_files={
            "src/index.rs": idx_l,
            "src/codec.rs": cod_l,
            "src/policy.rs": pol_l,
        },
        right_files={
            "src/index.rs": idx_r,
            "src/codec.rs": cod_r,
            "src/policy.rs": pol_r,
        },
        reference_files={
            "src/index.rs": idx_ref,
            "src/codec.rs": cod_ref,
            "src/policy.rs": pol_ref,
        },
        base_commit_msg="Initial snapshot store with index, codec, and policy",
        left_commit_msg="feat(left): add rev filter, v2 frame prefix, and max_age_secs retention",
        right_commit_msg="feat(right): add rev histogram, len trailer, and max_entries retention",
        expected_files=[
            FileExpectation("src/index.rs", "rust", "jj_diff", 2, 2, 0),
            FileExpectation("src/codec.rs", "rust", "jj_diff", 2, 1, 1),
            FileExpectation("src/policy.rs", "rust", "jj_snapshot", 3, 3, 0),
        ],
        jj_snapshot_files=["src/policy.rs"],
        acceptance_tests_rs=ACCEPTANCE_TESTS_RS,
    )
