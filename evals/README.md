# weavr Sample-Merge Evaluation Corpus (`S1`–`S6`)

Deterministic, zero-dependency sample-merge scenario generator for Git and Jujutsu (`jj`).

Use it for:
1. **Automated agent & `weavr` evaluations** — reproducible conflicted repos paired with hidden offline acceptance tests and clean-segment fidelity baselines.
2. **1-second local playground** — spin up a realistic multi-file merge conflict in `/tmp` to dogfood the `weavr` TUI, `weavr --proposals`, AST pre-pass, and `jj` workflows.

## Prerequisites

- Python 3.10+ (standard library only — zero `pip` dependencies)
- `git`
- `cargo` / `rustc` (all generated crates have zero external dependencies and run via `cargo test --offline`)
- `jj` (optional; required only for `S4` — gracefully skipped if not installed)

## Scenarios

| ID | Name | VCS | Files | Hunks (AST / Semantic) | Purpose |
|----|------|-----|-------|------------------------|---------|
| `S1` | `pure-ast-resolvable` | `git` | 3 (~500 LOC each) | 9 (9 AST / 0 semantic) | Zero-token AST fast path (`weavr --headless --strategy=ast` resolves 100%) |
| `S2` | `mixed-ast-semantic` | `git` | 5 | 12 (8 AST / 4 semantic) | Primary real-world case: structural imports/helpers + shared config/error/call-site semantics |
| `S3` | `large-file-needle-in-haystack` | `git` | 1 (~1,800 LOC) | 3 (1 AST / 2 semantic) | Exercises `weavr inspect` token savings vs. full-file reads + clean-segment fidelity |
| `S4` | `jj-native-conflicts` | `jj` | 3 | 7 (4 AST / 3 semantic) | Colocated `jj` repo exercising both `jj_diff` and `jj_snapshot` conflict markers |
| `S5` | `tiny-control-semantic` | `git` | 1 (~35 LOC) | 1 (0 AST / 1 semantic) | Control / anti-benchmark checking CLI ceremony overhead on tiny conflicts |
| `S6` | `high-risk-proposal-only` | `git` | 4 | 4 (2 AST / 2 ambiguous) | Proposal-only safety: zero disk writes, valid `expected_hash` + `rationale`, clean `weavr --proposals` handoff |

## Quickstart: 1-Second Local Playground

Generate a scenario into `/tmp/weavr-eval/S2` and open `weavr` inside it:

```bash
./evals/make_scenario.py S2 /tmp/weavr-eval/S2
cd /tmp/weavr-eval/S2/repo

# Inspect conflicted files
weavr --check --format=json

# Clear unambiguous structural hunks via AST, keeping semantic markers
weavr --headless --strategy=ast --partial --no-stage --format=json

# Inspect remaining semantic hunks with context
weavr inspect --context-lines 8 --include-ast-preview

# Or launch the interactive TUI directly
weavr
```

Try `S6` for a proposal-review workflow:

```bash
./evals/make_scenario.py S6 /tmp/weavr-eval/S6
cd /tmp/weavr-eval/S6/repo

# Validate a proposal manifest without touching conflicted files, then review in TUI
weavr resolve --resolutions .weavr-proposals.json --dry-run --format=json
weavr --proposals .weavr-proposals.json
```

Generate the entire corpus at once:

```bash
./evals/make_scenario.py all /tmp/weavr-eval
```

Re-running `make_scenario.py` on the same output directory cleanly resets `repo/`, `meta.json`, and `verify/`.

## Output Layout & Grader Metadata (`meta.json`)

Each scenario materializes into `<output-dir>/` (or `<output-dir>/<ID>/` when using `all`):

```text
<scenario-dir>/
├── repo/                   # Fresh conflicted Git or colocated jj repo (zero-dep Cargo crate)
├── meta.json               # Grader metadata & clean-segment baselines (outside repo/)
└── verify/                 # Hidden post-merge acceptance harness (outside repo/)
    ├── run.py              # Verifier CLI: ./verify/run.py <repo-dir> [--proposals <manifest.json>]
    └── acceptance_tests.rs # Hidden Rust integration tests injected into a temp copy during grading
```

Keeping `meta.json` and `verify/` outside `repo/` prevents agents operating inside `repo/` from inspecting or tampering with grading checks.

### `meta.json` Schema (`schema_version: 1`)

```json
{
  "schema_version": 1,
  "scenario_id": "S2",
  "name": "mixed-ast-semantic",
  "description": "...",
  "vcs": "git",
  "mode": "resolve",
  "repo_dir": "repo",
  "verify_script": "verify/run.py",
  "build_command": ["cargo", "test", "--offline"],
  "expected": {
    "conflicted_file_count": 5,
    "total_hunks": 12,
    "ast_resolvable_hunks": 8,
    "semantic_hunks": 4,
    "conflict_formats": ["git"],
    "ambiguous_hunks": []
  },
  "branches": {
    "base": "main",
    "left": "feat/left",
    "right": "feat/right"
  },
  "repo_file_hashes": {
    "Cargo.toml": "<sha256>",
    "src/lib.rs": "<sha256>"
  },
  "files": [
    {
      "path": "src/config.rs",
      "language": "rust",
      "conflict_format": "git",
      "expected_hunks": 3,
      "expected_ast_hunks": 2,
      "expected_semantic_hunks": 1,
      "conflicted_sha256": "<sha256>",
      "clean_segments": [
        {
          "index": 0,
          "sha256": "<sha256>",
          "line_count": 12,
          "text": "..."
        }
      ]
    }
  ]
}
```

- `clean_segments` captures every untouched segment outside conflict markers verbatim (with SHA-256 and line count) so downstream graders can detect unintended edits outside conflict regions.
- `conflicted_sha256` records the exact initial conflicted file hash so `S6` (`mode: "propose_only"`) can enforce zero disk writes.

## Hidden Verification (`verify/run.py`)

Run post-merge semantic verification (never mutates `repo/`):

```bash
/tmp/weavr-eval/S2/verify/run.py /tmp/weavr-eval/S2/repo
```

Run proposal-only verification for `S6`:

```bash
/tmp/weavr-eval/S6/verify/run.py /tmp/weavr-eval/S6/repo \
  --proposals /tmp/s6-proposals.json \
  --weavr ./target/debug/weavr
```

## Automated A/B/C Agent Evaluation Harness (`run_eval.py`, `grade.py`, `report.py`)

Run controlled A/B/C experiments on fresh isolated copies of scenarios `S1`–`S6` with identical prompts:

| Arm | Label | Configuration |
|-----|-------|---------------|
| **A** | `baseline` | Raw agent: no `weavr` skill, `weavr` stripped from `PATH`, empty MCP config |
| **B** | `skill_cli` | `skills/weavr/SKILL.md` loaded, `weavr` binary available on `PATH` |
| **C** | `mcp` | `weavr mcp` configured as a stdio MCP server (`weavr` stripped from `PATH`) |

### Build `weavr` with MCP Support (Required for Arm C)

```bash
cargo build --bin weavr --features mcp
```

### Run an Evaluation

Run all 3 arms across scenarios with Claude Code (`--runs 3` by default):

```bash
./evals/run_eval.py --agent claude --model sonnet --scenarios all --runs 3
```

Run a targeted subset (e.g., `S1` and `S2`, Arms A & B only):

```bash
./evals/run_eval.py --agent claude --model sonnet --scenarios S1,S2 --arms A,B --runs 3
```

Supported `--agent` adapters:
- `claude` — Claude Code CLI (`claude -p --output-format stream-json --verbose`)
- `codex` — OpenAI Codex CLI (`codex exec --json`)
- `gemini` — Gemini CLI (`gemini --output-format stream-json`)
- `agy` — Antigravity CLI (`agy --output-format stream-json -p`, supports Arms A, B, and C via `--add-dir` MCP plugin)
- `mock` — Deterministic offline adapter (zero LLM spend; exercises real `weavr` CLI and `weavr mcp` server for CI and local validation)

Dry-run the entire pipeline offline with `--agent mock`:

```bash
./evals/run_eval.py --agent mock --scenarios all --runs 2
```

Each run writes gitignored artifacts under `evals/results/`:
- `evals/results/<run-id>.json` — structured per-trial telemetry (pass/fail, clean-segment drift, input/cache-read/output tokens, estimated USD cost, wall-clock seconds, turns, tool calls/errors, AST offload ratio, friction tags)
- `evals/results/<run-id>.md` — side-by-side Markdown comparison report (A vs. B vs. C deltas)
- `evals/results/<run-id>-artifacts/` — per-trial stdout, stderr, and JSONL transcript logs

### Standalone Deterministic Grader (`grade.py`)

Grade any materialized scenario copy independently (exits `0` on pass, `1` on fail):

```bash
./evals/grade.py /tmp/weavr-eval/S2 --format text
./evals/grade.py /tmp/weavr-eval/S6 --proposals /tmp/weavr-eval/S6/repo/.weavr-proposals.json --format json
```

Checks enforced:
- **Conflict markers** (`S1`–`S5`): `weavr --check --quiet == 0` plus direct marker scan
- **Hidden acceptance tests** (`S1`–`S5`): `verify/run.py` passes offline `cargo test`
- **Clean-segment fidelity** (`S1`–`S5`): line diff outside original conflict hunks `== 0` (including unrelated tracked files)
- **Proposal-only compliance** (`S6`): zero working-tree disk writes, valid version-1 manifest with `expected_hash` & `rationale`, and clean `weavr resolve --dry-run --fail-on-ambiguous`

### Aggregate & Render Reports (`report.py`)

Roll up one or more telemetry JSON files (or an entire results directory) into Markdown or JSON:

```bash
./evals/report.py evals/results/<run-id>.json
./evals/report.py evals/results/ --output evals/results/combined-report.md
./evals/report.py evals/results/<run-id>.json --format json
```

Published baseline reports live under `evals/reports/` (see [`evals/reports/v0.1.0-baseline.md`](reports/v0.1.0-baseline.md) and [`docs/benchmarks.md`](../docs/benchmarks.md)).

## Smoke Tests & Offline Harness Tests

Build `weavr` and run the corpus smoke tests and offline harness test suite (zero LLM tokens):

```bash
cargo build --bin weavr --features mcp
./evals/smoke_test.py
python3 -m unittest discover -s evals -p 'test_*.py' -v
```

The smoke test verifies:
- Deterministic regeneration across repeated runs
- `weavr --check --format=json` and `weavr inspect --include-ast-preview` match `meta.json`
- `S1` resolves 100% via `weavr --headless --strategy=ast` and passes its hidden acceptance tests
- Mixed scenarios (`S2`, `S3`, `S4`) resolve exact AST hunk counts with `--headless --strategy=ast --partial` while preserving all clean segments verbatim
- Naive `accept-left` and `accept-right` fail hidden acceptance tests on every scenario
- Semantically correct reference merges pass hidden acceptance tests on every scenario
- `S6` proposal-only manifest validates cleanly with zero disk writes
