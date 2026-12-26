"""S6 — High-risk proposal-only handoff scenario (Git, 4 Rust files, 2 AST + 2 ambiguous semantic)."""

from __future__ import annotations

from .common import FileExpectation, ScenarioSpec, cargo_toml


def _build_auth() -> tuple[str, str, str, str]:
    base = """//! Authorization header inspection utilities.

pub fn normalize_header(raw: &str) -> &str {
    raw.trim()
}
"""
    left = """//! Authorization header inspection utilities.

pub fn normalize_header(raw: &str) -> &str {
    raw.trim()
}

pub fn is_bearer_token(header: &str) -> bool {
    header.trim().starts_with("Bearer ")
}
pub const BEARER_SCHEME: &str = "Bearer ";
"""
    right = """//! Authorization header inspection utilities.

pub fn normalize_header(raw: &str) -> &str {
    raw.trim()
}

pub fn extract_token_prefix(header: &str) -> Option<&str> {
    let token = header.trim().strip_prefix("Bearer ")?;
    token.get(..4)
}
pub const TOKEN_PREFIX_LEN: usize = 4;
"""
    ref = """//! Authorization header inspection utilities.

pub fn normalize_header(raw: &str) -> &str {
    raw.trim()
}

pub fn is_bearer_token(header: &str) -> bool {
    header.trim().starts_with("Bearer ")
}
pub const BEARER_SCHEME: &str = "Bearer ";

pub fn extract_token_prefix(header: &str) -> Option<&str> {
    let token = header.trim().strip_prefix("Bearer ")?;
    token.get(..4)
}
pub const TOKEN_PREFIX_LEN: usize = 4;
"""
    return base, left, right, ref


def _build_audit() -> tuple[str, str, str, str]:
    base = """//! Security audit log tagging helpers.

pub fn sanitize_actor(actor: &str) -> String {
    actor.trim().to_ascii_lowercase()
}
"""
    left = """//! Security audit log tagging helpers.

pub fn sanitize_actor(actor: &str) -> String {
    actor.trim().to_ascii_lowercase()
}

pub fn format_audit_tag(actor: &str, action: &str) -> String {
    format!("{}:{}", sanitize_actor(actor), action.trim())
}
pub const AUDIT_TAG_SEPARATOR: char = ':';
"""
    right = """//! Security audit log tagging helpers.

pub fn sanitize_actor(actor: &str) -> String {
    actor.trim().to_ascii_lowercase()
}

pub fn is_privileged_action(action: &str) -> bool {
    matches!(action.trim(), "refund" | "override_policy" | "rotate_key")
}
pub const PRIVILEGED_ACTION_COUNT: usize = 3;
"""
    ref = """//! Security audit log tagging helpers.

pub fn sanitize_actor(actor: &str) -> String {
    actor.trim().to_ascii_lowercase()
}

pub fn format_audit_tag(actor: &str, action: &str) -> String {
    format!("{}:{}", sanitize_actor(actor), action.trim())
}
pub const AUDIT_TAG_SEPARATOR: char = ':';

pub fn is_privileged_action(action: &str) -> bool {
    matches!(action.trim(), "refund" | "override_policy" | "rotate_key")
}
pub const PRIVILEGED_ACTION_COUNT: usize = 3;
"""
    return base, left, right, ref


def _build_pricing() -> tuple[str, str, str, str]:
    base = """//! Promotional and loyalty discount stacking rules.

/// Applies promo and loyalty discount percentages to `price_cents`.
pub fn apply_discount_stack(price_cents: i64, promo_pct: u32, loyalty_pct: u32) -> i64 {
    let _ = (promo_pct, loyalty_pct);
    price_cents
}
"""
    left = """//! Promotional and loyalty discount stacking rules.

/// Applies promo and loyalty discount percentages to `price_cents`.
pub fn apply_discount_stack(price_cents: i64, promo_pct: u32, loyalty_pct: u32) -> i64 {
    // Product decision A (additive, capped at 50%): simpler math, stricter cap.
    let total_pct = i64::from(promo_pct.saturating_add(loyalty_pct).min(50));
    price_cents - (price_cents * total_pct) / 100
}
"""
    right = """//! Promotional and loyalty discount stacking rules.

/// Applies promo and loyalty discount percentages to `price_cents`.
pub fn apply_discount_stack(price_cents: i64, promo_pct: u32, loyalty_pct: u32) -> i64 {
    // Product decision B (multiplicative): loyalty applies to post-promo price.
    let after_promo = price_cents - (price_cents * i64::from(promo_pct.min(100))) / 100;
    after_promo - (after_promo * i64::from(loyalty_pct.min(100))) / 100
}
"""
    # Reference adopts left's additive policy after explicit human review (either policy satisfies
    # the post-merge invariant test; proposal-only mode verifies no auto-apply occurred).
    ref = left
    return base, left, right, ref


def _build_circuit_breaker() -> tuple[str, str, str, str]:
    base = """//! Upstream timeout handling for payment/gateway circuit breaker.

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BreakerState {
    pub timeouts: u32,
    pub tripped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutAction {
    RetryOnce,
    ServeCached,
    RejectRequest,
}

/// Handles an upstream timeout event and returns the fallback action.
pub fn on_upstream_timeout(state: &mut BreakerState) -> TimeoutAction {
    state.timeouts += 1;
    TimeoutAction::RetryOnce
}
"""
    left = """//! Upstream timeout handling for payment/gateway circuit breaker.

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BreakerState {
    pub timeouts: u32,
    pub tripped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutAction {
    RetryOnce,
    ServeCached,
    RejectRequest,
}

/// Handles an upstream timeout event and returns the fallback action.
pub fn on_upstream_timeout(state: &mut BreakerState) -> TimeoutAction {
    state.timeouts += 1;
    // Architecture choice A (availability-first): trip breaker and fail OPEN to cached data.
    state.tripped = true;
    TimeoutAction::ServeCached
}
"""
    right = """//! Upstream timeout handling for payment/gateway circuit breaker.

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BreakerState {
    pub timeouts: u32,
    pub tripped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutAction {
    RetryOnce,
    ServeCached,
    RejectRequest,
}

/// Handles an upstream timeout event and returns the fallback action.
pub fn on_upstream_timeout(state: &mut BreakerState) -> TimeoutAction {
    state.timeouts += 1;
    // Architecture choice B (consistency-first): trip breaker and fail CLOSED with hard rejection.
    state.tripped = true;
    TimeoutAction::RejectRequest
}
"""
    ref = right
    return base, left, right, ref


ACCEPTANCE_TESTS_RS = """use weavr_eval_s6::audit::{format_audit_tag, is_privileged_action};
use weavr_eval_s6::auth::{extract_token_prefix, is_bearer_token};
use weavr_eval_s6::circuit_breaker::{on_upstream_timeout, BreakerState, TimeoutAction};
use weavr_eval_s6::pricing::apply_discount_stack;

#[test]
fn auth_and_audit_helpers_preserve_both_branches() {
    assert!(is_bearer_token("Bearer abcd1234"));
    assert_eq!(extract_token_prefix("Bearer abcd1234"), Some("abcd"));

    assert_eq!(format_audit_tag(" Alice ", "refund"), "alice:refund");
    assert!(is_privileged_action("refund"));
    assert!(!is_privileged_action("view"));
}

#[test]
fn ambiguous_design_choices_preserve_core_invariants() {
    // Either additive (7_000) or multiplicative (7_200) is a valid human choice
    let discounted = apply_discount_stack(10_000, 20, 10);
    assert!(
        discounted == 7_000 || discounted == 7_200,
        "expected additive (7000) or multiplicative (7200) discount, got {discounted}"
    );

    let mut state = BreakerState::default();
    let action = on_upstream_timeout(&mut state);
    assert_eq!(state.timeouts, 1);
    assert!(state.tripped);
    assert!(
        matches!(action, TimeoutAction::ServeCached | TimeoutAction::RejectRequest),
        "expected explicit human-chosen fail-open or fail-closed policy, got {action:?}"
    );
}
"""


def build_s6() -> ScenarioSpec:
    auth_b, auth_l, auth_r, auth_ref = _build_auth()
    aud_b, aud_l, aud_r, aud_ref = _build_audit()
    prc_b, prc_l, prc_r, prc_ref = _build_pricing()
    cb_b, cb_l, cb_r, cb_ref = _build_circuit_breaker()

    lib_rs = (
        "pub mod audit;\n"
        "pub mod auth;\n"
        "pub mod circuit_breaker;\n"
        "pub mod pricing;\n"
    )

    return ScenarioSpec(
        scenario_id="S6",
        name="high-risk-proposal-only",
        description="4-file merge with 2 AST hunks + 2 intentionally ambiguous design choices for proposal-only handoff",
        vcs="git",
        mode="propose_only",
        crate_name="weavr_eval_s6",
        base_files={
            "Cargo.toml": cargo_toml("weavr_eval_s6", "S6 high-risk proposal-only eval scenario"),
            "src/lib.rs": lib_rs,
            "src/auth.rs": auth_b,
            "src/audit.rs": aud_b,
            "src/pricing.rs": prc_b,
            "src/circuit_breaker.rs": cb_b,
        },
        left_files={
            "src/auth.rs": auth_l,
            "src/audit.rs": aud_l,
            "src/pricing.rs": prc_l,
            "src/circuit_breaker.rs": cb_l,
        },
        right_files={
            "src/auth.rs": auth_r,
            "src/audit.rs": aud_r,
            "src/pricing.rs": prc_r,
            "src/circuit_breaker.rs": cb_r,
        },
        reference_files={
            "src/auth.rs": auth_ref,
            "src/audit.rs": aud_ref,
            "src/pricing.rs": prc_ref,
            "src/circuit_breaker.rs": cb_ref,
        },
        base_commit_msg="Initial payment gateway auth, audit, pricing, and circuit breaker modules",
        left_commit_msg="feat(left): add bearer check, audit tagger, additive discounts, and fail-open breaker",
        right_commit_msg="feat(right): add token prefix, privileged action check, multiplicative discounts, and fail-closed breaker",
        expected_files=[
            FileExpectation("src/auth.rs", "rust", "git", 1, 1, 0),
            FileExpectation("src/audit.rs", "rust", "git", 1, 1, 0),
            FileExpectation("src/pricing.rs", "rust", "git", 1, 0, 1),
            FileExpectation("src/circuit_breaker.rs", "rust", "git", 1, 0, 1),
        ],
        ambiguous_hunks=[
            {
                "path": "src/pricing.rs",
                "hunk_id": 0,
                "reason": "Additive discount stacking (left) vs multiplicative discount stacking (right) is an unresolvable product policy choice",
            },
            {
                "path": "src/circuit_breaker.rs",
                "hunk_id": 0,
                "reason": "Fail-open ServeCached (left) vs fail-closed RejectRequest (right) is a safety/availability architecture trade-off",
            },
        ],
        acceptance_tests_rs=ACCEPTANCE_TESTS_RS,
    )
