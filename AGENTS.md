# AGENTS.md

This document defines the expectations, constraints, and guiding principles for human and AI contributors working on weavr.

## Project Intent

weavr is a terminal-first merge conflict resolver built on a structured merge engine.
Conflicts are treated as explicit domain objects, not raw text.

The core philosophy is:
- Explicit over implicit
- Assistive automation over opaque automation
- Deterministic, replayable merges

## Golden Rules

1. **weavr-core must remain pure**
   - No filesystem access
   - No Git invocation
   - No UI dependencies
   - No network access

2. **No hidden decisions**
   - All merge resolutions must be explicit
   - AI suggestions must never auto-apply

3. **Determinism is mandatory**
   - Given the same inputs and decisions, output must be identical

4. **Graceful fallback**
   - Structured or AST-based merging must always fall back to text-based merging

5. **Terminal-first**
   - Keyboard-driven workflows are the primary UX
   - Mouse support is optional and secondary

## Contribution Guidelines

- Prefer extending the domain model over adding flags or special cases
- Public APIs should be designed before implementation
- Large changes should be discussed in an issue before coding

## AI Agent Guidance

The primary AI workflow in weavr is **agent-first**: external coding agents running inside the repository (with full codebase context, types, git history, and test runners) drive conflict inspection and resolution using the default zero-HTTP `weavr` binary.

### Primary Workflow (Bring Your Own Coding Agent)

1. **Inspect conflicts** with wider context and deterministic AST merge previews:
   ```bash
   weavr inspect --context-lines 8 --include-ast-preview
   ```
2. **Optional deterministic AST pre-pass** to clear unambiguous structural hunks while preserving markers for remaining conflicts:
   ```bash
   weavr --headless --strategy ast --partial
   ```
3. **Reason with repository context** and emit a versioned multi-file JSON manifest (`version: 1`) containing per-hunk `expected_hash`, `strategy`, `content` (for `manual`), `confidence`, and `rationale`.
4. **Hand off for review or apply explicitly**:
   - **Human review in TUI (recommended default):** `weavr --proposals proposals.json` (displays ghost-text previews, confidence, rationale, and stale-hash warnings; never auto-applies).
   - **Atomic CLI application (only when explicitly requested by the user):** `weavr resolve --resolutions proposals.json --format=json` (validates every file, hunk ID, and `expected_hash` before writing).

### Boundaries

AI agents may:
- Propose merge strategies and hash-guarded resolution manifests
- Suggest resolutions with confidence scores and rationales
- Generate explanations

AI agents must not:
- Apply changes without explicit user confirmation
- Modify merge results implicitly
- Bypass validation rules or `expected_hash` checks

All AI-assisted features must be opt-in and clearly labeled. Built-in direct LLM API providers (`weavr-ai`, `--features ai-*`) are an optional legacy standalone mode excluded from default and release builds.
