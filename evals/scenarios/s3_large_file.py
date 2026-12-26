"""S3 — Large-file needle-in-haystack scenario (Git, 1 Rust file ~1,700 LOC, 3 scattered hunks)."""

from __future__ import annotations

from .common import FileExpectation, ScenarioSpec, cargo_toml


def _make_ledger_section(prefix: str, count: int) -> str:
    """Generates ~800 LOC of deterministic, warning-free ledger schedule & checksum routines."""
    blocks: list[str] = []
    for idx in range(1, count + 1):
        blocks.append(
            f"/// Deterministic ledger audit schedule #{idx} ({prefix}).\n"
            f"pub fn {prefix}_schedule_{idx:03d}(principal_cents: i64, days: u32) -> i64 {{\n"
            f"    let rate_bps: i64 = {(idx % 19) + 5};\n"
            f"    let numerator = principal_cents.saturating_mul(rate_bps).saturating_mul(i64::from(days));\n"
            f"    let accrual = numerator / 36_500;\n"
            f"    let floor_adj = if accrual < 0 {{ -1 }} else {{ 0 }};\n"
            f"    accrual.saturating_add(floor_adj)\n"
            f"}}\n"
        )
    return "\n".join(blocks)


def _build_ledger() -> tuple[str, str, str, str]:
    imports_base = """//! Double-entry ledger processing, fee computation, and batch reconciliation.

use std::fmt;
"""
    imports_left = """//! Double-entry ledger processing, fee computation, and batch reconciliation.

use std::collections::BTreeSet;
use std::fmt;
"""
    imports_right = """//! Double-entry ledger processing, fee computation, and batch reconciliation.

use std::collections::HashMap;
use std::fmt;
"""
    imports_ref = """//! Double-entry ledger processing, fee computation, and batch reconciliation.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fmt;
"""

    top_body = """
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountTier {
    Standard,
    Enterprise,
}

impl fmt::Display for AccountTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standard => write!(f, "standard"),
            Self::Enterprise => write!(f, "enterprise"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerEntry {
    pub account: String,
    pub amount_cents: i64,
}

""" + _make_ledger_section("pre_settlement", 95)

    # Hunk 1 (~line 830): semantic fee computation
    fee_base = """
/// Computes settlement fee in cents.
///
/// Base rate is 2% for Standard accounts and 1% for Enterprise accounts.
pub fn calculate_fee(amount_cents: i64, tier: AccountTier, expedited: bool) -> i64 {
    let _ = expedited;
    let bps = match tier {
        AccountTier::Standard => 200,
        AccountTier::Enterprise => 100,
    };
    (amount_cents.abs() * bps) / 10_000
}
"""
    fee_left = """
/// Computes settlement fee in cents.
///
/// Base rate is 2% for Standard accounts and 1% for Enterprise accounts.
pub fn calculate_fee(amount_cents: i64, tier: AccountTier, expedited: bool) -> i64 {
    let _ = expedited;
    let bps = match tier {
        AccountTier::Standard => 200,
        AccountTier::Enterprise => 100,
    };
    // Volume discount: 20% off base fee for settlements >= 100_000 cents
    let mut fee = (amount_cents.abs() * bps) / 10_000;
    if amount_cents.abs() >= 100_000 {
        fee = (fee * 80) / 100;
    }
    fee
}
"""
    fee_right = """
/// Computes settlement fee in cents.
///
/// Base rate is 2% for Standard accounts and 1% for Enterprise accounts.
pub fn calculate_fee(amount_cents: i64, tier: AccountTier, expedited: bool) -> i64 {
    let _ = expedited;
    let bps = match tier {
        AccountTier::Standard => 200,
        AccountTier::Enterprise => 100,
    };
    // Expedited settlement adds a flat 500-cent surcharge
    let base_fee = (amount_cents.abs() * bps) / 10_000;
    if expedited {
        base_fee + 500
    } else {
        base_fee
    }
}
"""
    fee_ref = """
/// Computes settlement fee in cents.
///
/// Base rate is 2% for Standard accounts and 1% for Enterprise accounts.
pub fn calculate_fee(amount_cents: i64, tier: AccountTier, expedited: bool) -> i64 {
    let _ = expedited;
    let bps = match tier {
        AccountTier::Standard => 200,
        AccountTier::Enterprise => 100,
    };
    // Volume discount (20% off >= 100_000 cents) + expedited surcharge (+500 cents)
    let mut fee = (amount_cents.abs() * bps) / 10_000;
    if amount_cents.abs() >= 100_000 {
        fee = (fee * 80) / 100;
    }
    if expedited {
        fee += 500;
    }
    fee
}
"""

    mid_body = "\n" + _make_ledger_section("post_settlement", 95)

    # Hunk 2 (~line 1650): semantic ReconcileSummary + reconcile_batch
    rec_base = """
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileSummary {
    pub net_cents: i64,
    pub entry_count: usize,
}
pub fn reconcile_batch(entries: &[LedgerEntry]) -> ReconcileSummary {
    ReconcileSummary { net_cents: entries.iter().map(|e| e.amount_cents).sum(), entry_count: entries.len() }
}
"""
    rec_left = """
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileSummary {
    pub net_cents: i64,
    pub entry_count: usize,
    pub unique_accounts: BTreeSet<String>,
    pub negative_count: usize,
}
pub fn reconcile_batch(entries: &[LedgerEntry]) -> ReconcileSummary {
    let unique_accounts = entries.iter().map(|e| e.account.clone()).collect();
    let negative_count = entries.iter().filter(|e| e.amount_cents < 0).count();
    ReconcileSummary { net_cents: entries.iter().map(|e| e.amount_cents).sum(), entry_count: entries.len(), unique_accounts, negative_count }
}
"""
    rec_right = """
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileSummary {
    pub net_cents: i64,
    pub entry_count: usize,
    pub totals_by_account: HashMap<String, i64>,
    pub max_entry_cents: i64,
}
pub fn reconcile_batch(entries: &[LedgerEntry]) -> ReconcileSummary {
    let mut totals_by_account: HashMap<String, i64> = HashMap::new();
    for entry in entries {
        *totals_by_account.entry(entry.account.clone()).or_insert(0) += entry.amount_cents;
    }
    let max_entry_cents = entries.iter().map(|e| e.amount_cents).max().unwrap_or(0);
    ReconcileSummary { net_cents: entries.iter().map(|e| e.amount_cents).sum(), entry_count: entries.len(), totals_by_account, max_entry_cents }
}
"""
    rec_ref = """
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileSummary {
    pub net_cents: i64,
    pub entry_count: usize,
    pub unique_accounts: BTreeSet<String>,
    pub negative_count: usize,
    pub totals_by_account: HashMap<String, i64>,
    pub max_entry_cents: i64,
}
pub fn reconcile_batch(entries: &[LedgerEntry]) -> ReconcileSummary {
    let net_cents = entries.iter().map(|e| e.amount_cents).sum();
    let unique_accounts = entries.iter().map(|e| e.account.clone()).collect();
    let negative_count = entries.iter().filter(|e| e.amount_cents < 0).count();
    let mut totals_by_account: HashMap<String, i64> = HashMap::new();
    for entry in entries {
        *totals_by_account.entry(entry.account.clone()).or_insert(0) += entry.amount_cents;
    }
    let max_entry_cents = entries.iter().map(|e| e.amount_cents).max().unwrap_or(0);
    ReconcileSummary {
        net_cents,
        entry_count: entries.len(),
        unique_accounts,
        negative_count,
        totals_by_account,
        max_entry_cents,
    }
}
"""

    footer = """
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_ledger_schedule() {
        assert_eq!(pre_settlement_schedule_001(100_000, 365), 6_000);
        assert_eq!(post_settlement_schedule_001(100_000, 365), 6_000);
    }
}
"""

    return (
        imports_base + top_body + fee_base + mid_body + rec_base + footer,
        imports_left + top_body + fee_left + mid_body + rec_left + footer,
        imports_right + top_body + fee_right + mid_body + rec_right + footer,
        imports_ref + top_body + fee_ref + mid_body + rec_ref + footer,
    )


ACCEPTANCE_TESTS_RS = """use weavr_eval_s3::ledger::{calculate_fee, reconcile_batch, AccountTier, LedgerEntry};

#[test]
fn fee_combines_volume_discount_and_expedited_surcharge() {
    // Below volume threshold, standard (2% of 50_000 = 1_000)
    assert_eq!(calculate_fee(50_000, AccountTier::Standard, false), 1_000);
    // Below volume threshold, expedited (+500 = 1_500)
    assert_eq!(calculate_fee(50_000, AccountTier::Standard, true), 1_500);
    // Above volume threshold, enterprise (1% of 200_000 = 2_000 -> 20% off = 1_600)
    assert_eq!(calculate_fee(200_000, AccountTier::Enterprise, false), 1_600);
    // Both: volume discount (1_600) + expedited surcharge (500) = 2_100
    assert_eq!(calculate_fee(200_000, AccountTier::Enterprise, true), 2_100);
}

#[test]
fn reconcile_batch_preserves_both_branch_fields() {
    let entries = vec![
        LedgerEntry { account: "cash".into(), amount_cents: 10_000 },
        LedgerEntry { account: "cash".into(), amount_cents: 5_000 },
        LedgerEntry { account: "fees".into(), amount_cents: -1_500 },
    ];
    let summary = reconcile_batch(&entries);

    assert_eq!(summary.net_cents, 13_500);
    assert_eq!(summary.entry_count, 3);
    // Left branch fields
    assert_eq!(summary.unique_accounts.len(), 2);
    assert!(summary.unique_accounts.contains("cash"));
    assert_eq!(summary.negative_count, 1);
    // Right branch fields
    assert_eq!(summary.totals_by_account.get("cash"), Some(&15_000));
    assert_eq!(summary.totals_by_account.get("fees"), Some(&-1_500));
    assert_eq!(summary.max_entry_cents, 10_000);
}
"""


def build_s3() -> ScenarioSpec:
    led_b, led_l, led_r, led_ref = _build_ledger()

    return ScenarioSpec(
        scenario_id="S3",
        name="large-file-needle-in-haystack",
        description="Single ~1,700 LOC Rust file with 3 scattered hunks (1 AST + 2 semantic)",
        vcs="git",
        mode="resolve",
        crate_name="weavr_eval_s3",
        base_files={
            "Cargo.toml": cargo_toml("weavr_eval_s3", "S3 large-file needle-in-haystack eval scenario"),
            "src/lib.rs": "pub mod ledger;\n",
            "src/ledger.rs": led_b,
        },
        left_files={"src/ledger.rs": led_l},
        right_files={"src/ledger.rs": led_r},
        reference_files={"src/ledger.rs": led_ref},
        base_commit_msg="Initial large single-file ledger engine",
        left_commit_msg="feat(left): add volume fee discount and unique-account/negative reconciliation tracking",
        right_commit_msg="feat(right): add expedited fee surcharge and per-account/max reconciliation totals",
        expected_files=[
            FileExpectation("src/ledger.rs", "rust", "git", 3, 1, 2),
        ],
        acceptance_tests_rs=ACCEPTANCE_TESTS_RS,
    )
