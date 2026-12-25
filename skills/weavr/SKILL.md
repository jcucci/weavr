---
name: weavr
description: Resolve Git and Jujutsu (jj) merge, rebase, or cherry-pick conflicts deterministically using the `weavr` CLI. Use whenever a repository has merge conflicts, conflict markers (`<<<<<<<`, `=======`, `>>>>>>>`, or `jj` `+++++++`/`%%%%%%%` markers), or the user asks to inspect, resolve, or propose merge conflict resolutions with weavr.
---

# weavr — Structured Merge Conflict Resolution

Use `weavr` to detect, structurally pre-merge, inspect, and apply (or propose) hash-guarded conflict resolutions across Git and Jujutsu (`jj`) repositories.

Run all commands from the repository root. Verify `weavr` is installed (`command -v weavr`) before proceeding; if missing, stop and tell the user to install it (`cargo install weavr-cli`).

## Workflow

### 1. Detect conflicted files

Inventory all conflicted files and hunk counts (auto-detects `jj` first, then Git; pass `--vcs git` or `--vcs jj` to force a backend in colocated repos):

```bash
weavr --check --format=json
```

Output shape:
```json
{
  "files": [
    { "path": "src/lib.rs", "conflict_count": 2 }
  ],
  "total_conflicts": 2
}
```

- Exit `0` (`total_conflicts: 0`): no conflicts remain — stop.
- Exit `1`: conflicts exist — continue to Step 2.
- Exit `2`: error (details in JSON on stderr as `{"error": "..."}`) — inspect and report.

### 2. Deterministic AST fast pass (when authorized to edit files)

If the user asked to resolve conflicts directly, clear unambiguous structural conflicts (such as imports or disjoint declarations in Rust, C#, TypeScript, and Go) with zero token cost and zero hallucination risk while preserving conflict markers for semantic conflicts:

```bash
weavr --headless --strategy=ast --partial --no-stage --format=json
```

> **Review-only requests:** This command writes AST-resolved hunks to disk. If the user only asked for proposals or review without modifying working-tree files, skip this step (or add `--dry-run` to preview) and proceed straight to Step 3—then include `"strategy": "ast"` entries in the proposal manifest for any hunk where `ast_preview.available` is `true`.

Output shape:
```json
{
  "results": [
    {
      "path": "src/lib.rs",
      "hunks_resolved": 1,
      "unresolved_hunks": [1],
      "strategy": "ast",
      "written": true,
      "hunks": [
        { "hunk_id": 0, "strategy": "ast_merged", "confidence": 95, "explanation": "..." },
        { "hunk_id": 1, "strategy": "unresolved", "note": "..." }
      ]
    }
  ]
}
```

- `--no-stage` prevents implicit staging even if repo config enables `auto_stage`. In `jj` repos where `[jj] squash_after_resolve = true` is configured, a fully-resolved `--headless` pass (exit `0`) still triggers `jj squash`; preview with `--dry-run` or check `.weavr.toml` / user config first when unsure.
- Exit `0`: all hunks across all files were cleanly resolved by AST — jump to verification in Step 5.
- Exit `1`: AST resolved what it could and preserved markers for remaining hunks — continue to Step 3.
- Exit `2`: error — inspect stderr JSON and stop.

### 3. Inspect remaining hunks

Always run `weavr inspect` **after** Step 2 because partial resolution re-indexes remaining hunks starting at `0` and updates the file state:

```bash
weavr inspect --context-lines 8 --include-ast-preview
```

(`weavr inspect` always outputs JSON to stdout; it accepts optional `FILE...` arguments and `--vcs auto|git|jj`.)

Output shape:
```json
{
  "files": [
    {
      "file": "src/lib.rs",
      "language": "rust",
      "format": "git",
      "hunks": [
        {
          "id": 0,
          "content_hash": "a1b2c3d4e5f60708",
          "left": "fn timeout() -> u64 { 30 }",
          "right": "fn timeout() -> u64 { 60 }",
          "base": "fn timeout() -> u64 { 15 }",
          "context": {
            "before": ["..."],
            "after": ["..."],
            "start_line_left": 10,
            "start_line_right": 10
          },
          "ast_preview": {
            "available": false,
            "reason": "AST could not structurally merge hunk (rust)"
          }
        }
      ]
    }
  ]
}
```

- `format` is `"git"`, `"jj_snapshot"`, or `"jj_diff"` (omitted if a file has 0 hunks).
- `base` is `null` for Git 2-way conflicts and populated for Git diff3 and `jj` conflicts.
- `content_hash` is a 16-character hex hash used as `expected_hash` in the manifest.

### 4. Reason and build a hash-guarded manifest

Read the surrounding files, referenced types/call sites, tests, and relevant Git or `jj` commit history (`git log --merge` / `jj log`) so each decision is grounded in full repository context.

Construct a `version: 1` multi-file JSON manifest. Note the field mapping from `inspect` to the manifest:
- `files[].file` -> `files[].path`
- `hunks[].id` -> `resolutions[].hunk_id`
- `hunks[].content_hash` -> `resolutions[].expected_hash`

```json
{
  "version": 1,
  "files": [
    {
      "path": "src/lib.rs",
      "resolutions": [
        {
          "hunk_id": 0,
          "expected_hash": "a1b2c3d4e5f60708",
          "strategy": "manual",
          "content": "fn timeout() -> u64 { 60 }",
          "confidence": 92,
          "rationale": "Adopted right branch timeout increase required by retry tests"
        }
      ]
    }
  ]
}
```

Manifest rules:
- `strategy`: `"left"` (ours/side 1), `"right"` (theirs/side 2), `"both"`, `"manual"` (requires `"content"`), or `"ast"`.
- `content` (required for `"manual"`): replacement text only — must **not** contain conflict markers (`<<<<<<<`, `=======`, `>>>>>>>`, or 7+ `+`/`-`/`%` `jj` markers).
- `expected_hash`: always include the exact `content_hash` from Step 3 to prevent stale writes.
- `confidence`: integer `0..=100` reflecting certainty.
- `rationale`: brief explanation of why this resolution preserves intent from both branches.

### 5. Apply directly or hand off proposals for review

Choose the mode based on user intent and conflict risk:

#### Option A — Direct atomic resolution (only when explicitly requested and conflicts are clear)

Optionally validate with `--dry-run` first, then apply via stdin (`--resolutions -`):

```bash
weavr resolve --resolutions - --fail-on-ambiguous --format=json <<'EOF'
{
  "version": 1,
  "files": [ ... ]
}
EOF
```

- `weavr resolve` validates all files, `hunk_id`s, and `expected_hash` values in memory before writing any file atomically.
- Add `--dedupe` if using `"strategy": "both"` and duplicate lines should be collapsed.
- Output shape (`--format=json`): `{"results": [{"path", "total_hunks", "resolved_hunks", "unresolved_hunks", "written", "hunks": [...]}]}`.
- Exit `0`: all hunks resolved and written. Exit `1`: uncovered hunk(s) with `--fail-on-ambiguous` (nothing written). Exit `2`: invalid JSON, unknown `hunk_id`, `expected_hash` mismatch, or conflict markers in `manual` content (nothing written).

After applying, verify zero conflict markers remain and run the project's test suite:

```bash
weavr --check --quiet
```

- Must exit `0`. Then run the repository's build/test command (e.g., `cargo test`, `npm test`, `go test ./...`, `dotnet test`) and report what was resolved and tested.

#### Option B — Human-in-the-loop TUI proposal review (default for high-risk/ambiguous conflicts or when the user wants to review)

Write the `version: 1` manifest to `.weavr-proposals.json` in Git repos — or to a path outside the working tree (for example, `/tmp/weavr-proposals.json`) in `jj` repos so `jj` does not auto-snapshot the file into `@` unless `.weavr-proposals.json` is gitignored. Verify it parses cleanly without modifying conflicted files:

```bash
weavr resolve --resolutions .weavr-proposals.json --dry-run --format=json
```

Then instruct the user to review and apply hunk-by-hunk in the interactive TUI:

```bash
weavr --proposals .weavr-proposals.json
```

(Substitute `/tmp/weavr-proposals.json` in `jj` repos.)

Tell the user:
- In the TUI, ghost-text previews show each proposal's strategy and confidence; press `?` for rationale, `Enter` to accept, `Esc` to dismiss, `o`/`t`/`b`/`i`/`e` to override, `:accept-all` for all remaining valid proposals in the file, and `:wq` to save and quit.
- Proposals whose `expected_hash` no longer matches disk are flagged `STALE` and never silently applied.
- Delete `.weavr-proposals.json` (or the temp manifest file) after review so it is not left behind or accidentally committed.

## Git and Jujutsu (`jj`) Notes

- `--vcs auto` (default) checks for `jj` first, then Git. Pass `--vcs git` or `--vcs jj` if you need a specific backend in a colocated repo.
- Both Git (`2-way` and `diff3`) and Jujutsu (`jj_snapshot` and `jj_diff`) conflict markers are parsed natively across `--check`, `--headless`, `inspect`, `resolve`, and `--proposals`.
- In `jj` repos, resolving markers in the working copy clears conflicts automatically on the next `jj` command (e.g., `jj status`); do not run `jj squash`, and write proposal manifests outside the working tree (e.g., `/tmp/weavr-proposals.json`) unless `.weavr-proposals.json` is gitignored so `jj` does not auto-snapshot them into `@`.

## Exit Codes

| Code | Meaning |
|------|---------|
| `0` | Success / no conflicts remain |
| `1` | Unresolved conflicts remain |
| `2` | Error (parse error, hash mismatch, invalid manifest, missing file, IO error) |

## Guardrails

- **Never edit conflict markers with raw text tools** (`sed`, direct file edits) when `weavr` is available — always go through `weavr --headless --strategy=ast --partial`, `weavr resolve`, or `.weavr-proposals.json`.
- **Never drop non-conflicting code** or embed conflict markers inside `"manual"` `content`.
- **Never reuse hunk IDs or hashes** from before `--headless --strategy=ast --partial`; always re-run `weavr inspect`.
- **Never apply changes silently** — only run `weavr --headless` or `weavr resolve` (without `--dry-run`) when the user asked to resolve conflicts automatically; otherwise write a proposal manifest (`.weavr-proposals.json` in Git, or `/tmp/weavr-proposals.json` in `jj`) for TUI review.
- **Never launch interactive TUI mode** (`weavr` or `weavr --proposals`) from a non-interactive shell — hand the command to the user instead.
- **Never auto-stage, squash, or commit** (`--auto-stage`, `git add`, `git commit`, `git rebase --continue`, `jj squash`) unless the user explicitly asks for it.
