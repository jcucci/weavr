//! External merge proposal review state for the TUI.
//!
//! This module manages pre-computed merge proposals loaded from an external
//! resolution manifest (`weavr --proposals <PATH>`). Unlike [`crate::ai`]
//! (which requires an async background worker and the `ai` feature), external
//! proposals work unconditionally in the default binary with no AI dependencies.

use std::collections::HashMap;

use weavr_core::{Action, HunkId, HunkState, ManifestStrategy, Resolution};

use crate::input::{Dialog, InputMode, ProposalExplanationState};
use crate::resolution;
use crate::App;

// ---------------------------------------------------------------------------
// Proposal types
// ---------------------------------------------------------------------------

/// A validated external proposal ready for human review on a single hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// Which hunk this proposal targets.
    pub hunk_id: HunkId,
    /// The proposed resolution content and kind.
    pub resolution: Resolution,
    /// The manifest strategy that produced this proposal.
    pub strategy: ManifestStrategy,
    /// Optional confidence score (`0..=100`).
    pub confidence: Option<u8>,
    /// Optional human-readable rationale explaining the proposal.
    pub rationale: Option<String>,
}

/// Metadata for a proposal skipped due to a content hash mismatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleProposal {
    /// Which hunk this proposal targeted.
    pub hunk_id: HunkId,
    /// Expected hash declared in the manifest (`expected_hash`).
    pub expected_hash: String,
    /// Actual content hash of the hunk currently on disk.
    pub actual_hash: String,
    /// The manifest strategy declared in the proposal.
    pub strategy: ManifestStrategy,
    /// Optional confidence score from the manifest.
    pub confidence: Option<u8>,
    /// Optional rationale from the manifest.
    pub rationale: Option<String>,
}

/// Tracks external proposal review state for a single file.
///
/// Stored per-file inside [`crate::workspace::FileState`] so multi-file
/// sessions preserve proposals, stale warnings, and review progress across
/// file switches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProposalState {
    /// Active (unreviewed) valid proposals keyed by hunk ID.
    pub proposals: HashMap<HunkId, Proposal>,
    /// Proposals skipped due to `expected_hash` mismatch, keyed by hunk ID.
    pub stale: HashMap<HunkId, StaleProposal>,
    /// Hunk IDs referenced in the manifest that did not exist in the file.
    pub skipped_unknown_hunks: Vec<u32>,
}

impl ProposalState {
    /// Returns `true` if there is a ready (non-stale) proposal for `hunk_id`.
    #[must_use]
    pub fn has_proposal_for(&self, hunk_id: HunkId) -> bool {
        self.proposals.contains_key(&hunk_id)
    }

    /// Returns the ready proposal for `hunk_id`, if any.
    #[must_use]
    pub fn proposal_for(&self, hunk_id: HunkId) -> Option<&Proposal> {
        self.proposals.get(&hunk_id)
    }

    /// Returns `true` if there is a stale (hash-mismatched) proposal for `hunk_id`.
    #[must_use]
    pub fn has_stale_for(&self, hunk_id: HunkId) -> bool {
        self.stale.contains_key(&hunk_id)
    }

    /// Returns the stale proposal metadata for `hunk_id`, if any.
    #[must_use]
    pub fn stale_for(&self, hunk_id: HunkId) -> Option<&StaleProposal> {
        self.stale.get(&hunk_id)
    }

    /// Returns `true` if `hunk_id` has either a ready proposal or a stale proposal warning.
    #[must_use]
    pub fn has_any_for(&self, hunk_id: HunkId) -> bool {
        self.has_proposal_for(hunk_id) || self.has_stale_for(hunk_id)
    }

    /// Returns the number of remaining unreviewed valid proposals.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.proposals.len()
    }

    /// Returns the number of flagged stale proposals.
    #[must_use]
    pub fn stale_count(&self) -> usize {
        self.stale.len()
    }

    /// Returns `true` if there are no active proposals or stale warnings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.proposals.is_empty() && self.stale.is_empty()
    }

    /// Removes any ready or stale proposal for `hunk_id`.
    pub fn remove(&mut self, hunk_id: HunkId) {
        self.proposals.remove(&hunk_id);
        self.stale.remove(&hunk_id);
    }

    /// Clears all proposals and stale warnings.
    pub fn clear(&mut self) {
        self.proposals.clear();
        self.stale.clear();
        self.skipped_unknown_hunks.clear();
    }

    /// Formats a concise status banner summarizing loaded proposals and warnings.
    ///
    /// Returns `None` if no proposals, stale entries, or skipped hunk IDs are present.
    #[must_use]
    pub fn summary_message(&self) -> Option<String> {
        let ready = self.proposals.len();
        let stale = self.stale.len();
        let unknown = self.skipped_unknown_hunks.len();

        if ready == 0 && stale == 0 && unknown == 0 {
            return None;
        }

        let mut parts = Vec::new();
        if ready > 0 {
            parts.push(format!(
                "{ready} proposal{} ready",
                if ready == 1 { "" } else { "s" }
            ));
        }
        if stale > 0 {
            parts.push(format!("{stale} stale (hash mismatch — skipped)"));
        }
        if unknown > 0 {
            parts.push(format!(
                "{unknown} unknown hunk ID{} skipped",
                if unknown == 1 { "" } else { "s" }
            ));
        }

        Some(if stale > 0 || unknown > 0 {
            format!("Warning: {}", parts.join(", "))
        } else {
            format!(
                "Loaded {} — Enter to accept, ? for rationale, Esc to dismiss",
                parts.join(", ")
            )
        })
    }
}

// ---------------------------------------------------------------------------
// Action functions
// ---------------------------------------------------------------------------

/// Returns the current hunk's ID only if the hunk is still unresolved.
pub(crate) fn current_unresolved_hunk_id(app: &App) -> Option<HunkId> {
    app.current_hunk()
        .filter(|h| matches!(h.state, HunkState::Unresolved))
        .map(|h| h.id)
}

/// Accepts the current unresolved hunk's ready proposal, applying it as a resolution.
///
/// If the current hunk has a stale proposal instead of a ready proposal,
/// displays a warning and refuses to apply it. The proposal is only removed
/// from [`ProposalState`] once [`weavr_core::MergeSession::set_resolution`] succeeds.
pub fn accept_proposal(app: &mut App) {
    let Some(hunk_id) = current_unresolved_hunk_id(app) else {
        return;
    };

    if let Some(proposal) = app.proposal_state.proposal_for(hunk_id) {
        let conf_str = proposal.confidence.map_or_default(|c| format!(" ({c}%)"));
        let msg = format!("Proposal accepted{conf_str}");
        let res = proposal.resolution.clone();
        // `apply_resolution` removes `hunk_id` from `app.proposal_state` on `Ok(())`.
        resolution::apply_resolution(app, &msg, |_hunk| res);
    } else if app.proposal_state.has_stale_for(hunk_id) {
        app.set_status_message(
            "Stale proposal (hash mismatch) cannot be accepted — resolve manually or Esc to dismiss",
        );
    }
}

/// Accepts all remaining unreviewed, non-stale proposals for unresolved hunks
/// in the current file.
///
/// Already-resolved hunks and stale (hash-mismatched) proposals are skipped.
/// Each accepted resolution is recorded in undo history.
pub fn accept_all_proposals(app: &mut App) {
    let candidates: Vec<HunkId> = {
        let Some(session) = app.session.as_ref() else {
            app.set_status_message("No file loaded");
            return;
        };
        session
            .hunks()
            .iter()
            .filter(|h| matches!(h.state, HunkState::Unresolved))
            .filter(|h| app.proposal_state.has_proposal_for(h.id))
            .map(|h| h.id)
            .collect()
    };

    let stale_count = app.proposal_state.stale_count();

    if candidates.is_empty() {
        if stale_count > 0 {
            app.set_status_message(&format!(
                "No valid proposals to accept ({stale_count} stale skipped)"
            ));
        } else {
            app.set_status_message("No pending proposals to accept");
        }
        return;
    }

    let mut accepted = 0usize;
    for hunk_id in candidates {
        let Some(res) = app
            .proposal_state
            .proposal_for(hunk_id)
            .map(|p| p.resolution.clone())
        else {
            continue;
        };
        if let Some(session) = app.session.as_mut() {
            let prev = session.resolutions().get(&hunk_id).cloned();
            if session.set_resolution(hunk_id, res.clone()).is_ok() {
                app.proposal_state.proposals.remove(&hunk_id);
                app.action_history.record(Action::SetResolution {
                    hunk_id,
                    old: prev,
                    new: res,
                });
                accepted += 1;
            }
        }
    }

    if accepted > 0 {
        app.invalidate_highlight_cache();
    }

    let plural = if accepted == 1 { "" } else { "s" };
    if stale_count > 0 {
        app.set_status_message(&format!(
            "Accepted {accepted} proposal{plural} ({stale_count} stale skipped)"
        ));
    } else {
        app.set_status_message(&format!("Accepted {accepted} proposal{plural}"));
    }
}

/// Dismisses the current unresolved hunk's proposal (or stale proposal warning)
/// without applying it.
pub fn dismiss_proposal(app: &mut App) {
    let Some(hunk_id) = current_unresolved_hunk_id(app) else {
        return;
    };
    if app.proposal_state.proposals.remove(&hunk_id).is_some() {
        app.set_status_message("Proposal dismissed");
    } else if app.proposal_state.stale.remove(&hunk_id).is_some() {
        app.set_status_message("Stale proposal warning dismissed");
    }
}

/// Opens the proposal rationale/details overlay dialog for the current unresolved hunk.
pub fn show_explanation(app: &mut App) {
    let Some(hunk_id) = current_unresolved_hunk_id(app) else {
        return;
    };

    if let Some(proposal) = app.proposal_state.proposal_for(hunk_id) {
        app.command.active_dialog = Some(Dialog::ProposalExplanation(ProposalExplanationState {
            strategy: proposal.strategy.as_str().to_string(),
            confidence: proposal.confidence,
            rationale: proposal.rationale.clone(),
            stale_hashes: None,
            scroll: 0,
        }));
        app.command.input_mode = InputMode::Dialog;
    } else if let Some(stale) = app.proposal_state.stale_for(hunk_id) {
        app.command.active_dialog = Some(Dialog::ProposalExplanation(ProposalExplanationState {
            strategy: stale.strategy.as_str().to_string(),
            confidence: stale.confidence,
            rationale: stale.rationale.clone(),
            stale_hashes: Some((stale.expected_hash.clone(), stale.actual_hash.clone())),
            scroll: 0,
        }));
        app.command.input_mode = InputMode::Dialog;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use weavr_core::MergeSession;

    fn two_hunk_session() -> MergeSession {
        let content = concat!(
            "before\n",
            "<<<<<<< HEAD\nleft1\n=======\nright1\n>>>>>>> branch\n",
            "middle\n",
            "<<<<<<< HEAD\nleft2\n=======\nright2\n>>>>>>> branch\n",
            "after\n"
        );
        MergeSession::from_conflicted(content, PathBuf::from("test.rs")).unwrap()
    }

    fn make_proposal(
        hunk_id: u32,
        content: &str,
        confidence: Option<u8>,
        rationale: Option<&str>,
    ) -> Proposal {
        Proposal {
            hunk_id: HunkId(hunk_id),
            resolution: Resolution::manual(content.to_string()),
            strategy: ManifestStrategy::Manual,
            confidence,
            rationale: rationale.map(String::from),
        }
    }

    #[test]
    fn proposal_state_default_is_empty() {
        let state = ProposalState::default();
        assert!(state.is_empty());
        assert_eq!(state.pending_count(), 0);
        assert_eq!(state.stale_count(), 0);
        assert!(state.summary_message().is_none());
    }

    #[test]
    fn accept_proposal_applies_resolution_and_records_undo() {
        let mut app = App::new();
        app.set_session(two_hunk_session());

        let mut proposals = ProposalState::default();
        proposals.proposals.insert(
            HunkId(0),
            make_proposal(0, "merged1", Some(92), Some("Combined both")),
        );
        app.set_proposals(proposals);

        accept_proposal(&mut app);

        assert!(!app.proposal_state().has_proposal_for(HunkId(0)));
        assert!(app.can_undo());
        let res = app
            .session()
            .unwrap()
            .resolutions()
            .get(&HunkId(0))
            .unwrap();
        assert_eq!(res.content, "merged1");
        assert!(app
            .status_message()
            .is_some_and(|(m, _)| m.contains("Proposal accepted (92%)")));
    }

    #[test]
    fn accept_proposal_refuses_stale_proposal() {
        let mut app = App::new();
        app.set_session(two_hunk_session());

        let mut proposals = ProposalState::default();
        proposals.stale.insert(
            HunkId(0),
            StaleProposal {
                hunk_id: HunkId(0),
                expected_hash: "0000000000000000".into(),
                actual_hash: "1111111111111111".into(),
                strategy: ManifestStrategy::Manual,
                confidence: Some(90),
                rationale: Some("Old rationale".into()),
            },
        );
        app.set_proposals(proposals);

        accept_proposal(&mut app);

        assert!(app
            .session()
            .unwrap()
            .resolutions()
            .get(&HunkId(0))
            .is_none());
        assert!(app.proposal_state().has_stale_for(HunkId(0)));
        assert!(app
            .status_message()
            .is_some_and(|(m, _)| m.contains("Stale proposal")));
    }

    #[test]
    fn accept_all_proposals_skips_resolved_and_stale() {
        let mut app = App::new();
        app.set_session(two_hunk_session());

        // Resolve hunk 0 manually first
        app.resolve_left();

        let mut proposals = ProposalState::default();
        proposals.proposals.insert(
            HunkId(0),
            make_proposal(0, "should_not_overwrite", Some(80), None),
        );
        proposals
            .proposals
            .insert(HunkId(1), make_proposal(1, "merged2", Some(95), None));
        app.set_proposals(proposals);

        accept_all_proposals(&mut app);

        let session = app.session().unwrap();
        // Hunk 0 keeps manual "left1", hunk 1 gets "merged2"
        assert_eq!(
            session.resolutions().get(&HunkId(0)).unwrap().content,
            "left1"
        );
        assert_eq!(
            session.resolutions().get(&HunkId(1)).unwrap().content,
            "merged2"
        );
        assert!(app
            .status_message()
            .is_some_and(|(m, _)| m.contains("Accepted 1 proposal")));
    }

    #[test]
    fn accept_all_reports_skipped_stale() {
        let mut app = App::new();
        app.set_session(two_hunk_session());

        let mut proposals = ProposalState::default();
        proposals
            .proposals
            .insert(HunkId(0), make_proposal(0, "merged1", Some(95), None));
        proposals.stale.insert(
            HunkId(1),
            StaleProposal {
                hunk_id: HunkId(1),
                expected_hash: "aaaa".into(),
                actual_hash: "bbbb".into(),
                strategy: ManifestStrategy::Left,
                confidence: None,
                rationale: None,
            },
        );
        app.set_proposals(proposals);

        accept_all_proposals(&mut app);

        let session = app.session().unwrap();
        assert_eq!(
            session.resolutions().get(&HunkId(0)).unwrap().content,
            "merged1"
        );
        assert!(session.resolutions().get(&HunkId(1)).is_none());
        assert!(app.proposal_state().has_stale_for(HunkId(1)));
        assert!(app
            .status_message()
            .is_some_and(|(m, _)| m.contains("1 stale skipped")));
    }

    #[test]
    fn dismiss_proposal_removes_ready_and_stale() {
        let mut app = App::new();
        app.set_session(two_hunk_session());

        let mut proposals = ProposalState::default();
        proposals
            .proposals
            .insert(HunkId(0), make_proposal(0, "merged1", Some(90), None));
        proposals.stale.insert(
            HunkId(1),
            StaleProposal {
                hunk_id: HunkId(1),
                expected_hash: "aaaa".into(),
                actual_hash: "bbbb".into(),
                strategy: ManifestStrategy::Left,
                confidence: None,
                rationale: None,
            },
        );
        app.set_proposals(proposals);

        // Dismiss ready proposal on hunk 0
        dismiss_proposal(&mut app);
        assert!(!app.proposal_state().has_proposal_for(HunkId(0)));
        assert!(app
            .status_message()
            .is_some_and(|(m, _)| m.contains("Proposal dismissed")));

        // Move to hunk 1 and dismiss stale warning
        app.next_hunk();
        dismiss_proposal(&mut app);
        assert!(!app.proposal_state().has_stale_for(HunkId(1)));
        assert!(app
            .status_message()
            .is_some_and(|(m, _)| m.contains("Stale proposal warning dismissed")));
    }

    #[test]
    fn show_explanation_opens_dialog_for_ready_and_stale() {
        let mut app = App::new();
        app.set_session(two_hunk_session());

        let mut proposals = ProposalState::default();
        proposals.proposals.insert(
            HunkId(0),
            make_proposal(0, "merged1", Some(88), Some("Kept both variants")),
        );
        proposals.stale.insert(
            HunkId(1),
            StaleProposal {
                hunk_id: HunkId(1),
                expected_hash: "aaaa".into(),
                actual_hash: "bbbb".into(),
                strategy: ManifestStrategy::Right,
                confidence: Some(70),
                rationale: Some("Outdated reason".into()),
            },
        );
        app.set_proposals(proposals);

        show_explanation(&mut app);
        assert_eq!(app.input_mode(), InputMode::Dialog);
        match app.active_dialog() {
            Some(Dialog::ProposalExplanation(state)) => {
                assert_eq!(state.strategy, "manual");
                assert_eq!(state.confidence, Some(88));
                assert_eq!(state.rationale.as_deref(), Some("Kept both variants"));
                assert!(state.stale_hashes.is_none());
            }
            other => panic!("expected ProposalExplanation dialog, got {other:?}"),
        }

        app.close_dialog();
        app.next_hunk();
        show_explanation(&mut app);
        match app.active_dialog() {
            Some(Dialog::ProposalExplanation(state)) => {
                assert_eq!(state.strategy, "right");
                assert_eq!(state.confidence, Some(70));
                assert_eq!(state.rationale.as_deref(), Some("Outdated reason"));
                assert_eq!(
                    state.stale_hashes,
                    Some(("aaaa".to_string(), "bbbb".to_string()))
                );
            }
            other => panic!("expected ProposalExplanation dialog, got {other:?}"),
        }
    }
}
