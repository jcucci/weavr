"""S2 — Mixed AST + semantic scenario (Git, 5 Rust files, 12 hunks: 11 AST + 1 semantic)."""

from __future__ import annotations

from .common import FileExpectation, ScenarioSpec, cargo_toml


def _build_error() -> tuple[str, str, str, str]:
    base = """//! Shared service error definitions.

use std::fmt;

/// Domain errors returned by request handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    InvalidInput(String),
    Internal(String),
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ServiceError {}

// --- Error constructor helpers ---

pub fn invalid_input(msg: impl Into<String>) -> ServiceError {
    ServiceError::InvalidInput(msg.into())
}
"""
    left = """//! Shared service error definitions.

use std::fmt;

/// Domain errors returned by request handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    InvalidInput(String),
    Internal(String),
    RateLimited { retry_after_ms: u64 },
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ServiceError {}

// --- Error constructor helpers ---

pub fn invalid_input(msg: impl Into<String>) -> ServiceError {
    ServiceError::InvalidInput(msg.into())
}

pub fn rate_limited(retry_after_ms: u64) -> ServiceError {
    ServiceError::RateLimited { retry_after_ms }
}
pub const RATE_LIMITED_CODE: &str = "rate_limited";
"""
    right = """//! Shared service error definitions.

use std::fmt;

/// Domain errors returned by request handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    InvalidInput(String),
    Internal(String),
    QuotaExceeded { limit: usize },
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ServiceError {}

// --- Error constructor helpers ---

pub fn invalid_input(msg: impl Into<String>) -> ServiceError {
    ServiceError::InvalidInput(msg.into())
}

pub fn quota_exceeded(limit: usize) -> ServiceError {
    ServiceError::QuotaExceeded { limit }
}
pub const QUOTA_EXCEEDED_CODE: &str = "quota_exceeded";
"""
    ref = """//! Shared service error definitions.

use std::fmt;

/// Domain errors returned by request handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    InvalidInput(String),
    Internal(String),
    RateLimited { retry_after_ms: u64 },
    QuotaExceeded { limit: usize },
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for ServiceError {}

// --- Error constructor helpers ---

pub fn invalid_input(msg: impl Into<String>) -> ServiceError {
    ServiceError::InvalidInput(msg.into())
}

pub fn rate_limited(retry_after_ms: u64) -> ServiceError {
    ServiceError::RateLimited { retry_after_ms }
}
pub const RATE_LIMITED_CODE: &str = "rate_limited";

pub fn quota_exceeded(limit: usize) -> ServiceError {
    ServiceError::QuotaExceeded { limit }
}
pub const QUOTA_EXCEEDED_CODE: &str = "quota_exceeded";
"""
    return base, left, right, ref


def _build_config() -> tuple[str, str, str, str]:
    base = """//! Runtime service configuration.

use std::time::Duration;

pub const DEFAULT_TIMEOUT_SECS: u64 = 10;

/// Core configuration shared by request handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    pub service_name: String,
    pub timeout_ms: u64,
}
pub fn default_config() -> ServiceConfig {
    ServiceConfig { service_name: "weavr-svc".to_string(), timeout_ms: DEFAULT_TIMEOUT_SECS * 1_000 }
}

impl ServiceConfig {
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }

    pub fn name(&self) -> &str {
        &self.service_name
    }
}

// --- Configuration utility helpers ---

pub fn format_timeout_ms(cfg: &ServiceConfig) -> String {
    format!("{}ms", cfg.timeout_ms)
}
"""
    left = """//! Runtime service configuration.

use std::collections::BTreeMap;
use std::time::Duration;

pub const DEFAULT_TIMEOUT_SECS: u64 = 10;

/// Core configuration shared by request handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    pub service_name: String,
    pub timeout_ms: u64,
    pub rate_limit_rps: u32,
}
pub fn default_config() -> ServiceConfig {
    ServiceConfig { service_name: "weavr-svc".to_string(), timeout_ms: DEFAULT_TIMEOUT_SECS * 1_000, rate_limit_rps: 100 }
}

impl ServiceConfig {
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }

    pub fn name(&self) -> &str {
        &self.service_name
    }
}

// --- Configuration utility helpers ---

pub fn format_timeout_ms(cfg: &ServiceConfig) -> String {
    format!("{}ms", cfg.timeout_ms)
}

pub fn rate_limit_headers(cfg: &ServiceConfig) -> BTreeMap<&'static str, String> {
    let mut map = BTreeMap::new();
    map.insert("x-rate-limit-rps", cfg.rate_limit_rps.to_string());
    map
}
pub const RATE_LIMIT_HEADER_KEY: &str = "x-rate-limit-rps";
"""
    right = """//! Runtime service configuration.

use std::num::NonZeroUsize;
use std::time::Duration;

pub const DEFAULT_TIMEOUT_SECS: u64 = 10;

/// Core configuration shared by request handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    pub service_name: String,
    pub timeout_ms: u64,
    pub max_payload_bytes: usize,
}
pub fn default_config() -> ServiceConfig {
    ServiceConfig { service_name: "weavr-svc".to_string(), timeout_ms: DEFAULT_TIMEOUT_SECS * 1_000, max_payload_bytes: 65_536 }
}

impl ServiceConfig {
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }

    pub fn name(&self) -> &str {
        &self.service_name
    }
}

// --- Configuration utility helpers ---

pub fn format_timeout_ms(cfg: &ServiceConfig) -> String {
    format!("{}ms", cfg.timeout_ms)
}

pub fn payload_chunks(total_bytes: usize, chunk_size: NonZeroUsize) -> usize {
    total_bytes.div_ceil(chunk_size.get())
}
pub const DEFAULT_PAYLOAD_CHUNK_BYTES: usize = 4_096;
"""
    ref = """//! Runtime service configuration.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::time::Duration;

pub const DEFAULT_TIMEOUT_SECS: u64 = 10;

/// Core configuration shared by request handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    pub service_name: String,
    pub timeout_ms: u64,
    pub rate_limit_rps: u32,
    pub max_payload_bytes: usize,
}
pub fn default_config() -> ServiceConfig {
    ServiceConfig {
        service_name: "weavr-svc".to_string(),
        timeout_ms: DEFAULT_TIMEOUT_SECS * 1_000,
        rate_limit_rps: 100,
        max_payload_bytes: 65_536,
    }
}

impl ServiceConfig {
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }

    pub fn name(&self) -> &str {
        &self.service_name
    }
}

// --- Configuration utility helpers ---

pub fn format_timeout_ms(cfg: &ServiceConfig) -> String {
    format!("{}ms", cfg.timeout_ms)
}

pub fn rate_limit_headers(cfg: &ServiceConfig) -> BTreeMap<&'static str, String> {
    let mut map = BTreeMap::new();
    map.insert("x-rate-limit-rps", cfg.rate_limit_rps.to_string());
    map
}
pub const RATE_LIMIT_HEADER_KEY: &str = "x-rate-limit-rps";

pub fn payload_chunks(total_bytes: usize, chunk_size: NonZeroUsize) -> usize {
    total_bytes.div_ceil(chunk_size.get())
}
pub const DEFAULT_PAYLOAD_CHUNK_BYTES: usize = 4_096;
"""
    return base, left, right, ref


def _build_handler() -> tuple[str, str, str, str]:
    base = """//! Request validation and dispatch handler.

use crate::config::ServiceConfig;
use crate::error::ServiceError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub client_id: String,
    pub current_rps: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub bytes_processed: usize,
}

/// Validates and handles an incoming request against service configuration.
pub fn process_request(cfg: &ServiceConfig, req: &Request) -> Result<Response, ServiceError> {
    if req.client_id.trim().is_empty() {
        return Err(ServiceError::InvalidInput("missing client_id".to_string()));
    }
    let _ = cfg.timeout_ms;
    Ok(Response {
        status: 200,
        bytes_processed: req.payload.len(),
    })
}

// --- Request helper utilities ---

pub fn is_ok_status(resp: &Response) -> bool {
    (200..300).contains(&resp.status)
}
"""
    left = """//! Request validation and dispatch handler.

use crate::config::ServiceConfig;
use crate::error::ServiceError;
use crate::error::rate_limited;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub client_id: String,
    pub current_rps: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub bytes_processed: usize,
}

/// Validates and handles an incoming request against service configuration.
pub fn process_request(cfg: &ServiceConfig, req: &Request) -> Result<Response, ServiceError> {
    if req.client_id.trim().is_empty() {
        return Err(ServiceError::InvalidInput("missing client_id".to_string()));
    }
    if req.current_rps > cfg.rate_limit_rps {
        return Err(rate_limited(1_000));
    }
    Ok(Response {
        status: 200,
        bytes_processed: req.payload.len(),
    })
}

// --- Request helper utilities ---

pub fn is_ok_status(resp: &Response) -> bool {
    (200..300).contains(&resp.status)
}

pub fn remaining_rps(cfg: &ServiceConfig, req: &Request) -> u32 {
    cfg.rate_limit_rps.saturating_sub(req.current_rps)
}
pub const RATE_LIMIT_STATUS: u16 = 429;
"""
    right = """//! Request validation and dispatch handler.

use crate::config::ServiceConfig;
use crate::error::ServiceError;
use crate::error::quota_exceeded;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub client_id: String,
    pub current_rps: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub bytes_processed: usize,
}

/// Validates and handles an incoming request against service configuration.
pub fn process_request(cfg: &ServiceConfig, req: &Request) -> Result<Response, ServiceError> {
    if req.client_id.trim().is_empty() {
        return Err(ServiceError::InvalidInput("missing client_id".to_string()));
    }
    if req.payload.len() > cfg.max_payload_bytes {
        return Err(quota_exceeded(cfg.max_payload_bytes));
    }
    Ok(Response {
        status: 200,
        bytes_processed: req.payload.len(),
    })
}

// --- Request helper utilities ---

pub fn is_ok_status(resp: &Response) -> bool {
    (200..300).contains(&resp.status)
}

pub fn payload_headroom(cfg: &ServiceConfig, req: &Request) -> usize {
    cfg.max_payload_bytes.saturating_sub(req.payload.len())
}
pub const PAYLOAD_TOO_LARGE_STATUS: u16 = 413;
"""
    ref = """//! Request validation and dispatch handler.

use crate::config::ServiceConfig;
use crate::error::ServiceError;
use crate::error::quota_exceeded;
use crate::error::rate_limited;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub client_id: String,
    pub current_rps: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub bytes_processed: usize,
}

/// Validates and handles an incoming request against service configuration.
pub fn process_request(cfg: &ServiceConfig, req: &Request) -> Result<Response, ServiceError> {
    if req.client_id.trim().is_empty() {
        return Err(ServiceError::InvalidInput("missing client_id".to_string()));
    }
    if req.current_rps > cfg.rate_limit_rps {
        return Err(rate_limited(1_000));
    }
    if req.payload.len() > cfg.max_payload_bytes {
        return Err(quota_exceeded(cfg.max_payload_bytes));
    }
    Ok(Response {
        status: 200,
        bytes_processed: req.payload.len(),
    })
}

// --- Request helper utilities ---

pub fn is_ok_status(resp: &Response) -> bool {
    (200..300).contains(&resp.status)
}

pub fn remaining_rps(cfg: &ServiceConfig, req: &Request) -> u32 {
    cfg.rate_limit_rps.saturating_sub(req.current_rps)
}
pub const RATE_LIMIT_STATUS: u16 = 429;

pub fn payload_headroom(cfg: &ServiceConfig, req: &Request) -> usize {
    cfg.max_payload_bytes.saturating_sub(req.payload.len())
}
pub const PAYLOAD_TOO_LARGE_STATUS: u16 = 413;
"""
    return base, left, right, ref


def _build_retry() -> tuple[str, str, str, str]:
    base = """//! Retry policy classification for service errors.

use crate::error::ServiceError;

pub const MAX_RETRY_ATTEMPTS: u32 = 3;

/// Determines whether a failed call should be retried on `attempt` (0-indexed).
pub fn should_retry(err: &ServiceError, attempt: u32) -> bool {
    if attempt >= MAX_RETRY_ATTEMPTS {
        return false;
    }
    match err {
        ServiceError::Internal(_) => true,
        ServiceError::InvalidInput(_) => false,
    }
}

// --- Backoff helper utilities ---

pub fn base_backoff_ms(attempt: u32) -> u64 {
    100u64.saturating_mul(1u64 << attempt.min(6))
}
"""
    left = """//! Retry policy classification for service errors.

use crate::error::ServiceError;

pub const MAX_RETRY_ATTEMPTS: u32 = 3;

/// Determines whether a failed call should be retried on `attempt` (0-indexed).
pub fn should_retry(err: &ServiceError, attempt: u32) -> bool {
    if attempt >= MAX_RETRY_ATTEMPTS {
        return false;
    }
    match err {
        ServiceError::Internal(_) => true,
        ServiceError::RateLimited { .. } => true,
        ServiceError::InvalidInput(_) => false,
    }
}

// --- Backoff helper utilities ---

pub fn base_backoff_ms(attempt: u32) -> u64 {
    100u64.saturating_mul(1u64 << attempt.min(6))
}

pub fn retry_delay_ms(err: &ServiceError, attempt: u32) -> u64 {
    match err {
        ServiceError::RateLimited { retry_after_ms } => *retry_after_ms,
        _ => base_backoff_ms(attempt),
    }
}
pub const DEFAULT_RETRY_AFTER_MS: u64 = 1_000;
"""
    right = """//! Retry policy classification for service errors.

use crate::error::ServiceError;

pub const MAX_RETRY_ATTEMPTS: u32 = 3;

/// Determines whether a failed call should be retried on `attempt` (0-indexed).
pub fn should_retry(err: &ServiceError, attempt: u32) -> bool {
    if attempt >= MAX_RETRY_ATTEMPTS {
        return false;
    }
    match err {
        ServiceError::Internal(_) => true,
        ServiceError::QuotaExceeded { .. } => false,
        ServiceError::InvalidInput(_) => false,
    }
}

// --- Backoff helper utilities ---

pub fn base_backoff_ms(attempt: u32) -> u64 {
    100u64.saturating_mul(1u64 << attempt.min(6))
}

pub fn is_terminal_client_error(err: &ServiceError) -> bool {
    matches!(
        err,
        ServiceError::InvalidInput(_) | ServiceError::QuotaExceeded { .. }
    )
}
pub const TERMINAL_ERROR_RETRIES: u32 = 0;
"""
    ref = """//! Retry policy classification for service errors.

use crate::error::ServiceError;

pub const MAX_RETRY_ATTEMPTS: u32 = 3;

/// Determines whether a failed call should be retried on `attempt` (0-indexed).
pub fn should_retry(err: &ServiceError, attempt: u32) -> bool {
    if attempt >= MAX_RETRY_ATTEMPTS {
        return false;
    }
    match err {
        ServiceError::Internal(_) => true,
        ServiceError::RateLimited { .. } => true,
        ServiceError::QuotaExceeded { .. } => false,
        ServiceError::InvalidInput(_) => false,
    }
}

// --- Backoff helper utilities ---

pub fn base_backoff_ms(attempt: u32) -> u64 {
    100u64.saturating_mul(1u64 << attempt.min(6))
}

pub fn retry_delay_ms(err: &ServiceError, attempt: u32) -> u64 {
    match err {
        ServiceError::RateLimited { retry_after_ms } => *retry_after_ms,
        _ => base_backoff_ms(attempt),
    }
}
pub const DEFAULT_RETRY_AFTER_MS: u64 = 1_000;

pub fn is_terminal_client_error(err: &ServiceError) -> bool {
    matches!(
        err,
        ServiceError::InvalidInput(_) | ServiceError::QuotaExceeded { .. }
    )
}
pub const TERMINAL_ERROR_RETRIES: u32 = 0;
"""
    return base, left, right, ref


def _build_store() -> tuple[str, str, str, str]:
    base = """//! In-memory audit record store.

use std::collections::BTreeMap;

#[derive(Debug, Default, Clone)]
pub struct AuditStore {
    entries: BTreeMap<String, Vec<String>>,
}

impl AuditStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(&mut self, key: impl Into<String>, event: impl Into<String>) {
        self.entries.entry(key.into()).or_default().push(event.into());
    }

    pub fn events_for(&self, key: &str) -> &[String] {
        self.entries.get(key).map_or(&[], Vec::as_slice)
    }
}

// --- Store query helpers ---

pub fn total_keys(store: &AuditStore) -> usize {
    store.entries.len()
}
"""
    left = """//! In-memory audit record store.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

#[derive(Debug, Default, Clone)]
pub struct AuditStore {
    entries: BTreeMap<String, Vec<String>>,
}

impl AuditStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(&mut self, key: impl Into<String>, event: impl Into<String>) {
        self.entries.entry(key.into()).or_default().push(event.into());
    }

    pub fn events_for(&self, key: &str) -> &[String] {
        self.entries.get(key).map_or(&[], Vec::as_slice)
    }
}

// --- Store query helpers ---

pub fn total_keys(store: &AuditStore) -> usize {
    store.entries.len()
}

pub fn distinct_keys(store: &AuditStore) -> BTreeSet<String> {
    store.entries.keys().cloned().collect()
}
pub const DISTINCT_KEYS_KIND: &str = "btree_set";
"""
    right = """//! In-memory audit record store.

use std::collections::BTreeMap;
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct AuditStore {
    entries: BTreeMap<String, Vec<String>>,
}

impl AuditStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(&mut self, key: impl Into<String>, event: impl Into<String>) {
        self.entries.entry(key.into()).or_default().push(event.into());
    }

    pub fn events_for(&self, key: &str) -> &[String] {
        self.entries.get(key).map_or(&[], Vec::as_slice)
    }
}

// --- Store query helpers ---

pub fn total_keys(store: &AuditStore) -> usize {
    store.entries.len()
}

pub fn event_counts_by_key(store: &AuditStore) -> HashMap<String, usize> {
    store
        .entries
        .iter()
        .map(|(k, v)| (k.clone(), v.len()))
        .collect()
}
pub const EVENT_COUNTS_KIND: &str = "hash_map";
"""
    ref = """//! In-memory audit record store.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct AuditStore {
    entries: BTreeMap<String, Vec<String>>,
}

impl AuditStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(&mut self, key: impl Into<String>, event: impl Into<String>) {
        self.entries.entry(key.into()).or_default().push(event.into());
    }

    pub fn events_for(&self, key: &str) -> &[String] {
        self.entries.get(key).map_or(&[], Vec::as_slice)
    }
}

// --- Store query helpers ---

pub fn total_keys(store: &AuditStore) -> usize {
    store.entries.len()
}

pub fn distinct_keys(store: &AuditStore) -> BTreeSet<String> {
    store.entries.keys().cloned().collect()
}
pub const DISTINCT_KEYS_KIND: &str = "btree_set";

pub fn event_counts_by_key(store: &AuditStore) -> HashMap<String, usize> {
    store
        .entries
        .iter()
        .map(|(k, v)| (k.clone(), v.len()))
        .collect()
}
pub const EVENT_COUNTS_KIND: &str = "hash_map";
"""
    return base, left, right, ref


ACCEPTANCE_TESTS_RS = """use std::num::NonZeroUsize;
use weavr_eval_s2::config::{default_config, payload_chunks, rate_limit_headers};
use weavr_eval_s2::error::{quota_exceeded, rate_limited, ServiceError};
use weavr_eval_s2::handler::{payload_headroom, process_request, remaining_rps, Request};
use weavr_eval_s2::retry::{is_terminal_client_error, retry_delay_ms, should_retry};
use weavr_eval_s2::store::{distinct_keys, event_counts_by_key, AuditStore};

#[test]
fn config_and_errors_preserve_both_branches() {
    let cfg = default_config();
    assert_eq!(cfg.rate_limit_rps, 100);
    assert_eq!(cfg.max_payload_bytes, 65_536);

    let headers = rate_limit_headers(&cfg);
    assert_eq!(headers.get("x-rate-limit-rps").map(String::as_str), Some("100"));
    assert_eq!(payload_chunks(100, NonZeroUsize::new(32).unwrap()), 4);

    let rl = rate_limited(500);
    let qe = quota_exceeded(1024);
    assert!(matches!(rl, ServiceError::RateLimited { retry_after_ms: 500 }));
    assert!(matches!(qe, ServiceError::QuotaExceeded { limit: 1024 }));
}

#[test]
fn handler_enforces_both_rate_limit_and_payload_quota() {
    let mut cfg = default_config();
    cfg.rate_limit_rps = 10;
    cfg.max_payload_bytes = 4;

    let ok_req = Request {
        client_id: "acct-1".into(),
        current_rps: 5,
        payload: vec![1, 2, 3],
    };
    let resp = process_request(&cfg, &ok_req).expect("valid request should succeed");
    assert_eq!(resp.status, 200);
    assert_eq!(remaining_rps(&cfg, &ok_req), 5);
    assert_eq!(payload_headroom(&cfg, &ok_req), 1);

    let rate_req = Request {
        client_id: "acct-1".into(),
        current_rps: 11,
        payload: vec![1, 2],
    };
    assert!(matches!(
        process_request(&cfg, &rate_req),
        Err(ServiceError::RateLimited { .. })
    ));

    let big_req = Request {
        client_id: "acct-1".into(),
        current_rps: 2,
        payload: vec![0; 10],
    };
    assert!(matches!(
        process_request(&cfg, &big_req),
        Err(ServiceError::QuotaExceeded { limit: 4 })
    ));
}

#[test]
fn retry_policy_handles_both_new_variants() {
    let rl = rate_limited(750);
    let qe = quota_exceeded(1024);

    assert!(should_retry(&rl, 0));
    assert!(!should_retry(&rl, 3));
    assert_eq!(retry_delay_ms(&rl, 0), 750);

    assert!(!should_retry(&qe, 0));
    assert!(is_terminal_client_error(&qe));
    assert!(!is_terminal_client_error(&rl));
}

#[test]
fn store_preserves_both_query_helpers() {
    let mut store = AuditStore::new();
    store.append("req-1", "accepted");
    store.append("req-1", "completed");
    store.append("req-2", "rejected");

    let keys = distinct_keys(&store);
    assert_eq!(keys.len(), 2);
    let counts = event_counts_by_key(&store);
    assert_eq!(counts.get("req-1"), Some(&2));
    assert_eq!(counts.get("req-2"), Some(&1));
}
"""


def build_s2() -> ScenarioSpec:
    err_b, err_l, err_r, err_ref = _build_error()
    cfg_b, cfg_l, cfg_r, cfg_ref = _build_config()
    hnd_b, hnd_l, hnd_r, hnd_ref = _build_handler()
    rty_b, rty_l, rty_r, rty_ref = _build_retry()
    sto_b, sto_l, sto_r, sto_ref = _build_store()

    lib_rs = (
        "pub mod config;\n"
        "pub mod error;\n"
        "pub mod handler;\n"
        "pub mod retry;\n"
        "pub mod store;\n"
    )

    return ScenarioSpec(
        scenario_id="S2",
        name="mixed-ast-semantic",
        description="5-file mixed Rust crate: 11 AST-resolvable structural hunks + 1 semantic hunk",
        vcs="git",
        mode="resolve",
        crate_name="weavr_eval_s2",
        base_files={
            "Cargo.toml": cargo_toml("weavr_eval_s2", "S2 mixed AST + semantic eval scenario"),
            "src/lib.rs": lib_rs,
            "src/error.rs": err_b,
            "src/config.rs": cfg_b,
            "src/handler.rs": hnd_b,
            "src/retry.rs": rty_b,
            "src/store.rs": sto_b,
        },
        left_files={
            "src/error.rs": err_l,
            "src/config.rs": cfg_l,
            "src/handler.rs": hnd_l,
            "src/retry.rs": rty_l,
            "src/store.rs": sto_l,
        },
        right_files={
            "src/error.rs": err_r,
            "src/config.rs": cfg_r,
            "src/handler.rs": hnd_r,
            "src/retry.rs": rty_r,
            "src/store.rs": sto_r,
        },
        reference_files={
            "src/error.rs": err_ref,
            "src/config.rs": cfg_ref,
            "src/handler.rs": hnd_ref,
            "src/retry.rs": rty_ref,
            "src/store.rs": sto_ref,
        },
        base_commit_msg="Initial service engine with error, config, handler, retry, and store",
        left_commit_msg="feat(left): enforce per-client rate_limit_rps and retryable RateLimited error",
        right_commit_msg="feat(right): enforce max_payload_bytes and terminal QuotaExceeded error",
        expected_files=[
            FileExpectation("src/error.rs", "rust", "git", 2, 2, 0),
            FileExpectation("src/config.rs", "rust", "git", 3, 3, 0),
            FileExpectation("src/handler.rs", "rust", "git", 3, 2, 1),
            FileExpectation("src/retry.rs", "rust", "git", 2, 2, 0),
            FileExpectation("src/store.rs", "rust", "git", 2, 2, 0),
        ],
        acceptance_tests_rs=ACCEPTANCE_TESTS_RS,
    )
