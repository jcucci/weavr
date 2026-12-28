# Benchmarks

`weavr` is evaluated with an automated, deterministic A/B/C harness (`evals/run_eval.py`) across 6 realistic Git and Jujutsu (`jj`) merge-conflict scenarios (`S1`–`S6`), comparing:

- **Arm A (Baseline)**: Raw coding agent with `weavr` stripped from `PATH` and no skill/MCP tooling.
- **Arm B (`weavr` Skill + CLI)**: Same agent with [`skills/weavr/SKILL.md`](../skills/weavr/SKILL.md) and the `weavr` CLI on `PATH`.
- **Arm C (`weavr mcp`)**: Same agent with `weavr mcp` configured as a stdio MCP server (`weavr` stripped from `PATH`).

## `v0.1.0` Baseline Summary (216 Trials Across 4 Models & 2 Harnesses)

Evaluated with `weavr 0.1.0` (`--features mcp`, release build) across **Claude Code `2.1.350`** (`claude-haiku-5-5`, `claude-sonnet-5-5`, `claude-opus-5-5`) and **Antigravity CLI `1.6.4`** (**`gemini-4-neon-high`** / Gemini Neon High) — `N = 3` trials per scenario × arm × model = **72 trials per arm (216 total)**.

| Arm | Strict Pass Rate (Raw / Isolated¹) | Clean-Segment Fidelity | Time Med / Mean (s) | Tokens Med / Mean | Mean Cost (Claude²) | Mean AST Offload |
|-----|------------------------------------|------------------------|---------------------|-------------------|---------------------|------------------|
| **Arm A (Baseline)** | `83.3%` (`60/72`) / `79.2%` (`57/72`) | `97.2%` (`70/72`) | `21.24` / `33.14` | `174,397` / `205,020` | `$0.0882` | `0.0%` |
| **Arm B (Skill + CLI)** | **`98.6%` (`71/72`)** | **`100.0%` (`72/72`)** | `21.72` / **`27.35`** (`-17.5%`) | `192,829` / `223,920` | `$0.0902` | **`34.7%`** (`51.2%` Neon) |
| **Arm C (`weavr mcp`)** | `95.8%` (`69/72`) | **`100.0%` (`72/72`)** | **`19.50`** / `27.78` (`-16.2%`) | `189,206` / **`202,084`** | **`$0.0630`** (`-28.6%`) | `8.9%` (`35.7%` Neon) |

¹ _In 3/12 `S6` Arm A trials (`sonnet` run 1, `opus` runs 2–3), the raw agent escaped `PATH` stripping via `find /` and invoked the host workspace's `weavr` binary directly; strict-isolated Arm A `S6` pass rate is `0/12` (`0%`)._
² _USD cost reflects exact list-basis billing reported by Claude Code across 162 trials; Antigravity CLI reports token usage without per-token USD billing._

### Key Takeaways

- **Reliability & zero drift**: Both `weavr` arms achieved **`100%` (`144/144`) clean-segment fidelity** with zero unintended edits outside conflict hunks (eliminating Arm A's `S3` drift failures). Arm B achieved **`98.6%` (`71/72`) overall pass rate** (`100%` on `Sonnet`, `Opus`, and `Gemini Neon`).
- **Gemini Neon (`agy`) + `weavr` Skill CLI shines**: On `gemini-4-neon-high`, Arm B hit **100% of the theoretical AST ceiling (`72/72` AST hunks)**, cutting mean time by **`-33.1%`**, mean tokens by **`-17.4%`**, and output tokens by **`-39.0%`** — winning `S1` (`-40.6%` time), `S4` `jj` (`-28.9%` time), and `S6` (`-64.3%` time).
- **Smaller-model lift**: On `claude-haiku-5-5`, Arm B improved pass rate by **`+22.2 pp`** (`72.2%` → `94.4%`), outperforming raw `claude-sonnet-5-5` (`83.3%`) at ~8× lower cost.
- **Harness architecture drives Arm B vs. Arm C**: On Claude Code (eager MCP schemas), Arm C cut cost by **`-28.6%`** vs. Arm A (`-30.1%` vs. Arm B) despite `0%` MCP AST offload; on Antigravity CLI (lazy MCP schemas), Arm B beat Arm C by **`-26.2%` time / `-47.0%` mean tokens** because `agy` read 6 MCP schema files per Arm C trial — yet reading those schemas enabled `35.7%` MCP AST offload on Gemini Neon.
- **Top `v0.2.0` gaps**: Transcript forensics identified a trailing EOF newline bug in `weavr-core` (`41` affected trials), zero `ast_merge_conflicts` calls in Claude Arm C + lazy schema overhead in `agy` Arm C ([#178](https://github.com/jcucci/weavr/issues/178)), an MCP `"strategy": "ai"` schema leak when `--features ai-*` is disabled, `41.7%` of AST bailouts coming from disjoint Rust `struct` fields / `enum` variants / `match` arms ([#180](https://github.com/jcucci/weavr/issues/180)), and follow-up signature reads on `S3` ([#179](https://github.com/jcucci/weavr/issues/179)).

## Full Report & Gap Analysis

See **[`evals/reports/v0.1.0-baseline.md`](../evals/reports/v0.1.0-baseline.md)** for the complete methodology, 4-model per-tier and per-scenario matrices, friction taxonomy, and prioritized `v0.2.0` engineering recommendations ([#178](https://github.com/jcucci/weavr/issues/178), [#179](https://github.com/jcucci/weavr/issues/179), [#180](https://github.com/jcucci/weavr/issues/180)).

## Running Locally

```bash
# Build weavr with MCP support
cargo build --release --bin weavr --features mcp

# Offline zero-cost harness validation (mock adapter)
./evals/run_eval.py --agent mock --scenarios all --runs 2 --weavr target/release/weavr

# Live A/B/C benchmark runs (Claude Code or Antigravity CLI)
./evals/run_eval.py --agent claude --model sonnet             --scenarios all --arms A,B,C --runs 3 --workers 3 --weavr target/release/weavr
./evals/run_eval.py --agent agy    --model gemini-4-neon-high --scenarios all --arms A,B   --runs 3 --workers 3 --weavr target/release/weavr
./evals/run_eval.py --agent agy    --model gemini-4-neon-high --scenarios all --arms C     --runs 3 --workers 1 --weavr target/release/weavr
```

See [`evals/README.md`](../evals/README.md) for scenario definitions (`S1`–`S6`), grader rules, and adapter options (`claude`, `codex`, `gemini`, `agy`, `mock`).
