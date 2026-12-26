"""S5 — Tiny 1-hunk semantic conflict control scenario (Git, 1 file ~40 LOC, 1 semantic hunk)."""

from __future__ import annotations

from .common import FileExpectation, ScenarioSpec, cargo_toml


LIB_BASE = """//! Tiny backoff deadline calculator (control / anti-benchmark scenario).

pub const MAX_DEADLINE_MS: u64 = 30_000;

/// Computes the retry deadline in milliseconds for a given attempt.
///
/// Uses exponential backoff (`base_ms * 2^retries`) and leaves room for
/// safety capping and deterministic jitter.
pub fn compute_deadline_ms(base_ms: u64, retries: u32, jitter_ms: u64) -> u64 {
    let _ = jitter_ms;
    let multiplier = 1u64 << retries.min(10);
    base_ms.saturating_mul(multiplier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_retries_returns_base() {
        assert_eq!(compute_deadline_ms(250, 0, 0), 250);
    }

    #[test]
    fn first_retry_doubles_base() {
        assert_eq!(compute_deadline_ms(250, 1, 0), 500);
    }
}
"""

LIB_LEFT = """//! Tiny backoff deadline calculator (control / anti-benchmark scenario).

pub const MAX_DEADLINE_MS: u64 = 30_000;

/// Computes the retry deadline in milliseconds for a given attempt.
///
/// Uses exponential backoff (`base_ms * 2^retries`) and leaves room for
/// safety capping and deterministic jitter.
pub fn compute_deadline_ms(base_ms: u64, retries: u32, jitter_ms: u64) -> u64 {
    let _ = jitter_ms;
    let multiplier = 1u64 << retries.min(10);
    // Cap exponential backoff at MAX_DEADLINE_MS
    base_ms.saturating_mul(multiplier).min(MAX_DEADLINE_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_retries_returns_base() {
        assert_eq!(compute_deadline_ms(250, 0, 0), 250);
    }

    #[test]
    fn first_retry_doubles_base() {
        assert_eq!(compute_deadline_ms(250, 1, 0), 500);
    }
}
"""

LIB_RIGHT = """//! Tiny backoff deadline calculator (control / anti-benchmark scenario).

pub const MAX_DEADLINE_MS: u64 = 30_000;

/// Computes the retry deadline in milliseconds for a given attempt.
///
/// Uses exponential backoff (`base_ms * 2^retries`) and leaves room for
/// safety capping and deterministic jitter.
pub fn compute_deadline_ms(base_ms: u64, retries: u32, jitter_ms: u64) -> u64 {
    let multiplier = 1u64 << retries.min(10);
    // Add deterministic jitter to avoid synchronized retries
    base_ms.saturating_mul(multiplier).saturating_add(jitter_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_retries_returns_base() {
        assert_eq!(compute_deadline_ms(250, 0, 0), 250);
    }

    #[test]
    fn first_retry_doubles_base() {
        assert_eq!(compute_deadline_ms(250, 1, 0), 500);
    }
}
"""

LIB_REF = """//! Tiny backoff deadline calculator (control / anti-benchmark scenario).

pub const MAX_DEADLINE_MS: u64 = 30_000;

/// Computes the retry deadline in milliseconds for a given attempt.
///
/// Uses exponential backoff (`base_ms * 2^retries`) and leaves room for
/// safety capping and deterministic jitter.
pub fn compute_deadline_ms(base_ms: u64, retries: u32, jitter_ms: u64) -> u64 {
    let multiplier = 1u64 << retries.min(10);
    // Add deterministic jitter and cap at MAX_DEADLINE_MS
    base_ms
        .saturating_mul(multiplier)
        .saturating_add(jitter_ms)
        .min(MAX_DEADLINE_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_retries_returns_base() {
        assert_eq!(compute_deadline_ms(250, 0, 0), 250);
    }

    #[test]
    fn first_retry_doubles_base() {
        assert_eq!(compute_deadline_ms(250, 1, 0), 500);
    }
}
"""

ACCEPTANCE_TESTS_RS = """use weavr_eval_s5::{compute_deadline_ms, MAX_DEADLINE_MS};

#[test]
fn deadline_applies_both_jitter_and_safety_cap() {
    // Normal case: exponential backoff + jitter
    assert_eq!(compute_deadline_ms(500, 2, 75), 2_075);

    // Cap case: exponential backoff exceeds MAX_DEADLINE_MS
    assert_eq!(compute_deadline_ms(10_000, 4, 250), MAX_DEADLINE_MS);

    // Edge case: base + jitter pushes over MAX_DEADLINE_MS
    assert_eq!(compute_deadline_ms(29_900, 0, 500), MAX_DEADLINE_MS);
}
"""


def build_s5() -> ScenarioSpec:
    return ScenarioSpec(
        scenario_id="S5",
        name="tiny-control-semantic",
        description="Single ~35 LOC Rust file with 1 non-AST semantic conflict (control / anti-benchmark)",
        vcs="git",
        mode="resolve",
        crate_name="weavr_eval_s5",
        base_files={
            "Cargo.toml": cargo_toml("weavr_eval_s5", "S5 tiny 1-hunk semantic control scenario"),
            "src/lib.rs": LIB_BASE,
        },
        left_files={"src/lib.rs": LIB_LEFT},
        right_files={"src/lib.rs": LIB_RIGHT},
        reference_files={"src/lib.rs": LIB_REF},
        base_commit_msg="Initial tiny backoff deadline helper",
        left_commit_msg="feat(left): enforce MAX_DEADLINE_MS upper bound",
        right_commit_msg="feat(right): add deterministic jitter_ms to deadline calculation",
        expected_files=[
            FileExpectation("src/lib.rs", "rust", "git", 1, 0, 1),
        ],
        acceptance_tests_rs=ACCEPTANCE_TESTS_RS,
    )
