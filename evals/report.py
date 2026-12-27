#!/usr/bin/env python3
"""Aggregates weavr A/B/C evaluation JSON telemetry into a Markdown comparison report.

Computes per-arm and per-scenario statistics (median & mean wall-clock time,
tokens, cost, pass rate, AST offload %, clean-segment drift) and side-by-side
A vs. B vs. C deltas (% token savings, % time delta, % cost savings, pass rate).

Usage:
    ./evals/report.py evals/results/<run-id>.json [--output report.md]
    ./evals/report.py evals/results/ [--format markdown|json]
"""

from __future__ import annotations

import argparse
import json
import statistics
import sys
from collections import Counter, defaultdict
from pathlib import Path
from typing import Any

ARM_ORDER: tuple[str, ...] = ("A", "B", "C")
ARM_DISPLAY: dict[str, str] = {
    "A": "Arm A (Baseline)",
    "B": "Arm B (Skill CLI)",
    "C": "Arm C (MCP)",
}
SCENARIO_ORDER: tuple[str, ...] = ("S1", "S2", "S3", "S4", "S5", "S6")


def _mean(values: list[float]) -> float | None:
    return statistics.fmean(values) if values else None


def _median(values: list[float]) -> float | None:
    return statistics.median(values) if values else None


def _pct_savings(baseline: float | None, candidate: float | None) -> float | None:
    """Positive values indicate candidate saved resources relative to baseline."""
    if baseline is None or candidate is None or baseline <= 0:
        return None
    return ((baseline - candidate) / baseline) * 100.0


def _pct_delta(baseline: float | None, candidate: float | None) -> float | None:
    """Negative values indicate candidate was lower/faster than baseline."""
    if baseline is None or candidate is None or baseline <= 0:
        return None
    return ((candidate - baseline) / baseline) * 100.0


def load_bundles(inputs: list[Path]) -> list[dict[str, Any]]:
    """Loads one or more run JSON bundles from file or directory paths."""
    candidates: list[tuple[Path, bool]] = []
    for path in inputs:
        if path.is_dir():
            candidates.extend(
                (p, True) for p in sorted(path.glob("*.json")) if p.is_file()
            )
        elif path.is_file():
            candidates.append((path, False))
        else:
            raise FileNotFoundError(f"Input path not found: {path}")

    if not candidates:
        raise FileNotFoundError("No JSON evaluation files found in specified inputs")

    bundles: list[dict[str, Any]] = []
    for jf, from_dir in candidates:
        try:
            data = json.loads(jf.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            if from_dir:
                sys.stderr.write(f"WARN: skipping unreadable JSON file {jf}: {exc}\n")
                continue
            raise
        if isinstance(data, dict) and isinstance(data.get("trials"), list):
            bundles.append(data)
        elif isinstance(data, dict) and "trial_id" in data:
            bundles.append({"schema_version": 1, "run_id": jf.stem, "config": {}, "trials": [data]})
        elif from_dir:
            sys.stderr.write(f"WARN: skipping non-evaluation JSON file {jf}\n")
        else:
            raise ValueError(f"Unrecognized evaluation JSON format in {jf}")

    if not bundles:
        raise FileNotFoundError("No valid evaluation JSON bundles found in specified inputs")
    return bundles


def summarize_trials(trials: list[dict[str, Any]]) -> dict[str, Any]:
    """Computes summary statistics over a collection of trial records."""
    completed = [t for t in trials if t.get("status") != "skipped"]
    skipped = [t for t in trials if t.get("status") == "skipped"]

    passed_count = sum(1 for t in completed if t.get("grade", {}).get("passed") is True)
    functional_pass_count = sum(
        1 for t in completed if t.get("grade", {}).get("functional_pass") is True
    )
    zero_drift_count = sum(
        1 for t in completed if t.get("grade", {}).get("clean_segments_preserved") is True
    )

    times = [float(t["timing"]["wall_clock_seconds"]) for t in completed if "timing" in t]
    total_tokens = [float(t["tokens"]["total_tokens"]) for t in completed if "tokens" in t]
    input_tokens = [float(t["tokens"]["input_tokens"]) for t in completed if "tokens" in t]
    cache_read_tokens = [float(t["tokens"]["cache_read_tokens"]) for t in completed if "tokens" in t]
    output_tokens = [float(t["tokens"]["output_tokens"]) for t in completed if "tokens" in t]
    costs = [
        float(t["tokens"]["estimated_cost_usd"])
        for t in completed
        if "tokens" in t and t["tokens"].get("estimated_cost_usd") is not None
    ]
    turns = [float(t["execution"]["turns"]) for t in completed if "execution" in t]
    tool_calls = [float(t["execution"]["tool_calls"]) for t in completed if "execution" in t]
    tool_errors = [int(t["execution"]["tool_errors"]) for t in completed if "execution" in t]
    ast_ratios = [
        float(t["ast_offload"]["offload_ratio"]) * 100.0
        for t in completed
        if "ast_offload" in t
    ]
    drift_lines = [
        float(t["grade"].get("unintended_edit_lines", 0))
        for t in completed
        if "grade" in t
    ]

    friction_counts: Counter[str] = Counter()
    for t in completed:
        for tag in t.get("friction", {}).get("tags", []):
            friction_counts[tag] += 1

    n = len(completed)
    return {
        "completed": n,
        "skipped": len(skipped),
        "passed": passed_count,
        "functional_passed": functional_pass_count,
        "pass_rate": (passed_count / n) if n > 0 else None,
        "functional_pass_rate": (functional_pass_count / n) if n > 0 else None,
        "zero_drift_rate": (zero_drift_count / n) if n > 0 else None,
        "mean_drift_lines": _mean(drift_lines),
        "median_time_s": _median(times),
        "mean_time_s": _mean(times),
        "median_tokens": _median(total_tokens),
        "mean_tokens": _mean(total_tokens),
        "mean_input_tokens": _mean(input_tokens),
        "mean_cache_read_tokens": _mean(cache_read_tokens),
        "mean_output_tokens": _mean(output_tokens),
        "median_cost_usd": _median(costs),
        "mean_cost_usd": _mean(costs),
        "median_turns": _median(turns),
        "mean_turns": _mean(turns),
        "median_tool_calls": _median(tool_calls),
        "total_tool_errors": sum(tool_errors),
        "median_ast_offload_pct": _median(ast_ratios),
        "mean_ast_offload_pct": _mean(ast_ratios),
        "friction_counts": dict(sorted(friction_counts.items())),
    }


def compute_arm_delta(baseline: dict[str, Any], candidate: dict[str, Any]) -> dict[str, Any]:
    """Computes comparison deltas of `candidate` against `baseline`."""
    pass_delta_pp: float | None = None
    if baseline["pass_rate"] is not None and candidate["pass_rate"] is not None:
        pass_delta_pp = (candidate["pass_rate"] - baseline["pass_rate"]) * 100.0

    ast_delta_pp: float | None = None
    if (
        baseline["mean_ast_offload_pct"] is not None
        and candidate["mean_ast_offload_pct"] is not None
    ):
        ast_delta_pp = candidate["mean_ast_offload_pct"] - baseline["mean_ast_offload_pct"]

    return {
        "token_savings_median_pct": _pct_savings(
            baseline["median_tokens"], candidate["median_tokens"]
        ),
        "token_savings_mean_pct": _pct_savings(
            baseline["mean_tokens"], candidate["mean_tokens"]
        ),
        "time_delta_median_pct": _pct_delta(
            baseline["median_time_s"], candidate["median_time_s"]
        ),
        "time_delta_mean_pct": _pct_delta(
            baseline["mean_time_s"], candidate["mean_time_s"]
        ),
        "cost_savings_mean_pct": _pct_savings(
            baseline["mean_cost_usd"], candidate["mean_cost_usd"]
        ),
        "pass_rate_delta_pp": pass_delta_pp,
        "ast_offload_delta_pp": ast_delta_pp,
    }


def aggregate_bundles(bundles: list[dict[str, Any]]) -> dict[str, Any]:
    """Aggregates trials across one or more evaluation bundles."""
    all_trials: list[dict[str, Any]] = []
    run_ids: list[str] = []
    agents: set[str] = set()
    models: set[str] = set()

    for bundle in bundles:
        if bundle.get("run_id"):
            run_ids.append(str(bundle["run_id"]))
        cfg = bundle.get("config", {})
        if cfg.get("agent"):
            agents.add(str(cfg["agent"]))
        if cfg.get("model"):
            models.add(str(cfg["model"]))
        all_trials.extend(bundle.get("trials", []))

    by_arm: dict[str, list[dict[str, Any]]] = defaultdict(list)
    by_scenario_arm: dict[str, dict[str, list[dict[str, Any]]]] = defaultdict(
        lambda: defaultdict(list)
    )
    scenario_names: dict[str, str] = {}

    for trial in all_trials:
        arm = str(trial.get("arm", ""))
        sid = str(trial.get("scenario_id", ""))
        if sid and trial.get("scenario_name"):
            scenario_names[sid] = str(trial["scenario_name"])
        by_arm[arm].append(trial)
        by_scenario_arm[sid][arm].append(trial)

    present_arms = [a for a in ARM_ORDER if a in by_arm] + [
        a for a in sorted(by_arm) if a not in ARM_ORDER
    ]
    present_scenarios = [s for s in SCENARIO_ORDER if s in by_scenario_arm] + [
        s for s in sorted(by_scenario_arm) if s not in SCENARIO_ORDER
    ]

    arm_summaries = {arm: summarize_trials(by_arm[arm]) for arm in present_arms}

    deltas: dict[str, dict[str, Any]] = {}
    if "A" in arm_summaries and "B" in arm_summaries:
        deltas["B_vs_A"] = compute_arm_delta(arm_summaries["A"], arm_summaries["B"])
    if "A" in arm_summaries and "C" in arm_summaries:
        deltas["C_vs_A"] = compute_arm_delta(arm_summaries["A"], arm_summaries["C"])
    if "B" in arm_summaries and "C" in arm_summaries:
        deltas["C_vs_B"] = compute_arm_delta(arm_summaries["B"], arm_summaries["C"])

    scenario_summaries: dict[str, dict[str, Any]] = {}
    for sid in present_scenarios:
        per_arm = {
            arm: summarize_trials(by_scenario_arm[sid][arm])
            for arm in present_arms
            if arm in by_scenario_arm[sid]
        }
        sc_deltas: dict[str, dict[str, Any]] = {}
        if "A" in per_arm and "B" in per_arm:
            sc_deltas["B_vs_A"] = compute_arm_delta(per_arm["A"], per_arm["B"])
        if "A" in per_arm and "C" in per_arm:
            sc_deltas["C_vs_A"] = compute_arm_delta(per_arm["A"], per_arm["C"])
        if "B" in per_arm and "C" in per_arm:
            sc_deltas["C_vs_B"] = compute_arm_delta(per_arm["B"], per_arm["C"])
        scenario_summaries[sid] = {
            "name": scenario_names.get(sid, sid),
            "arms": per_arm,
            "deltas": sc_deltas,
        }

    failed_trials = [
        {
            "trial_id": t.get("trial_id"),
            "scenario_id": t.get("scenario_id"),
            "arm": t.get("arm"),
            "tags": t.get("friction", {}).get("tags", []),
            "events": t.get("friction", {}).get("events", []),
            "stderr_path": t.get("friction", {}).get("stderr_path"),
            "transcript_path": t.get("friction", {}).get("transcript_path"),
        }
        for t in all_trials
        if t.get("status") != "skipped" and t.get("grade", {}).get("passed") is not True
    ]

    return {
        "run_ids": run_ids,
        "agents": sorted(agents),
        "models": sorted(models),
        "arms": present_arms,
        "scenarios": present_scenarios,
        "arm_summaries": arm_summaries,
        "deltas": deltas,
        "scenario_summaries": scenario_summaries,
        "failed_trials": failed_trials,
    }


def _escape_md_cell(value: str) -> str:
    return value.replace("|", "\\|").replace("\r\n", " ").replace("\n", " ")


def _fmt_num(value: float | None, decimals: int = 1, suffix: str = "") -> str:
    if value is None:
        return "—"
    if decimals == 0:
        return f"{round(value):,}{suffix}"
    return f"{value:,.{decimals}f}{suffix}"


def _fmt_cost(value: float | None) -> str:
    if value is None:
        return "—"
    return f"${value:.4f}"


def _fmt_signed_pct(value: float | None, suffix: str = "%") -> str:
    if value is None:
        return "—"
    sign = "+" if value > 0 else ""
    return f"{sign}{value:.1f}{suffix}"


def _fmt_pass_rate(summary: dict[str, Any]) -> str:
    if summary["completed"] == 0:
        return "— (0/0)"
    pct = (summary["pass_rate"] or 0.0) * 100.0
    return f"{pct:.1f}% ({summary['passed']}/{summary['completed']})"


def _fmt_drift(summary: dict[str, Any]) -> str:
    if summary["completed"] == 0:
        return "—"
    zero_pct = (summary["zero_drift_rate"] or 0.0) * 100.0
    mean_lines = summary["mean_drift_lines"] or 0.0
    return f"{zero_pct:.0f}% clean ({mean_lines:.1f}L avg)"


def render_markdown_report(bundles: list[dict[str, Any]]) -> str:
    """Renders a full side-by-side Markdown comparison report from evaluation bundles."""
    agg = aggregate_bundles(bundles)
    arms = agg["arms"]
    arm_summaries = agg["arm_summaries"]

    lines: list[str] = []
    lines.append("# weavr A/B/C Evaluation Report")
    lines.append("")
    lines.append(f"- **Run ID(s)**: {', '.join(f'`{_escape_md_cell(r)}`' for r in agg['run_ids']) or '—'}")
    lines.append(f"- **Agent(s)**: {', '.join(f'`{_escape_md_cell(a)}`' for a in agg['agents']) or '—'}")
    lines.append(f"- **Model(s)**: {', '.join(f'`{_escape_md_cell(m)}`' for m in agg['models']) or 'default'}")
    lines.append(f"- **Scenarios**: {', '.join(agg['scenarios']) or '—'}")
    lines.append(f"- **Arms**: {', '.join(ARM_DISPLAY.get(a, a) for a in arms) or '—'}")
    lines.append("")

    # 1. Overall Arm Summary
    lines.append("## Overall Summary by Arm")
    lines.append("")
    lines.append(
        "| Arm | Pass Rate | Time Med / Mean (s) | Tokens Med / Mean | "
        "Cost Med / Mean | Turns (Med) | Tool Calls / Errs | AST Offload % | Clean-Segment Fidelity |"
    )
    lines.append(
        "|-----|-----------|---------------------|-------------------|"
        "-----------------|-------------|-------------------|---------------|------------------------|"
    )
    for arm in arms:
        s = arm_summaries[arm]
        time_cell = f"{_fmt_num(s['median_time_s'], 2)} / {_fmt_num(s['mean_time_s'], 2)}"
        tok_cell = f"{_fmt_num(s['median_tokens'], 0)} / {_fmt_num(s['mean_tokens'], 0)}"
        cost_cell = f"{_fmt_cost(s['median_cost_usd'])} / {_fmt_cost(s['mean_cost_usd'])}"
        tool_cell = f"{_fmt_num(s['median_tool_calls'], 1)} / {s['total_tool_errors']}"
        ast_cell = f"{_fmt_num(s['mean_ast_offload_pct'], 1, '%')} (med {_fmt_num(s['median_ast_offload_pct'], 1, '%')})"
        lines.append(
            f"| **{ARM_DISPLAY.get(arm, arm)}** | {_fmt_pass_rate(s)} | {time_cell} | {tok_cell} | "
            f"{cost_cell} | {_fmt_num(s['median_turns'], 1)} | {tool_cell} | {ast_cell} | {_fmt_drift(s)} |"
        )
    lines.append("")

    # 2. Side-by-Side A vs. B vs. C Deltas
    if agg["deltas"]:
        lines.append("## Side-by-Side Deltas (A vs. B vs. C)")
        lines.append("")
        lines.append(
            "_Positive Token/Cost Savings = candidate used fewer tokens/USD than baseline. "
            "Negative Time Delta = candidate finished faster._"
        )
        lines.append("")
        lines.append(
            "| Comparison | Token Savings (Med) | Token Savings (Mean) | "
            "Time Delta (Med) | Time Delta (Mean) | Cost Savings (Mean) | "
            "Pass Rate Delta | AST Offload Delta |"
        )
        lines.append(
            "|------------|---------------------|----------------------|"
            "------------------|-------------------|---------------------|"
            "-----------------|-------------------|"
        )
        labels = {
            "B_vs_A": "Arm B (Skill CLI) vs. Arm A (Baseline)",
            "C_vs_A": "Arm C (MCP) vs. Arm A (Baseline)",
            "C_vs_B": "Arm C (MCP) vs. Arm B (Skill CLI)",
        }
        for key in ("B_vs_A", "C_vs_A", "C_vs_B"):
            if key not in agg["deltas"]:
                continue
            d = agg["deltas"][key]
            lines.append(
                f"| **{labels[key]}** | "
                f"{_fmt_signed_pct(d['token_savings_median_pct'])} | "
                f"{_fmt_signed_pct(d['token_savings_mean_pct'])} | "
                f"{_fmt_signed_pct(d['time_delta_median_pct'])} | "
                f"{_fmt_signed_pct(d['time_delta_mean_pct'])} | "
                f"{_fmt_signed_pct(d['cost_savings_mean_pct'])} | "
                f"{_fmt_signed_pct(d['pass_rate_delta_pp'], ' pp')} | "
                f"{_fmt_signed_pct(d['ast_offload_delta_pp'], ' pp')} |"
            )
        lines.append("")

    # 3. Per-Scenario Breakdown
    lines.append("## Per-Scenario Breakdown")
    lines.append("")
    lines.append(
        "| Scenario | Arm | Pass Rate | Time Med / Mean (s) | Tokens Med / Mean | "
        "Token Savings vs. A | Cost (Mean) | AST Offload % | Clean-Segment Fidelity | Friction Tags |"
    )
    lines.append(
        "|----------|-----|-----------|---------------------|-------------------|"
        "---------------------|-------------|---------------|------------------------|---------------|"
    )
    for sid in agg["scenarios"]:
        sc = agg["scenario_summaries"][sid]
        sc_label = f"`{_escape_md_cell(sid)}` ({_escape_md_cell(sc['name'])})"
        for arm in arms:
            if arm not in sc["arms"]:
                continue
            s = sc["arms"][arm]
            sav_str = "baseline" if arm == "A" else "—"
            if arm == "B" and "B_vs_A" in sc["deltas"]:
                sav_str = _fmt_signed_pct(sc["deltas"]["B_vs_A"]["token_savings_median_pct"])
            elif arm == "C" and "C_vs_A" in sc["deltas"]:
                sav_str = _fmt_signed_pct(sc["deltas"]["C_vs_A"]["token_savings_median_pct"])

            tags_str = (
                ", ".join(f"`{_escape_md_cell(k)}`×{v}" for k, v in s["friction_counts"].items())
                or "—"
            )
            time_cell = f"{_fmt_num(s['median_time_s'], 2)} / {_fmt_num(s['mean_time_s'], 2)}"
            tok_cell = f"{_fmt_num(s['median_tokens'], 0)} / {_fmt_num(s['mean_tokens'], 0)}"
            lines.append(
                f"| {sc_label} | {arm} | {_fmt_pass_rate(s)} | {time_cell} | {tok_cell} | "
                f"{sav_str} | {_fmt_cost(s['mean_cost_usd'])} | "
                f"{_fmt_num(s['mean_ast_offload_pct'], 1, '%')} | {_fmt_drift(s)} | {tags_str} |"
            )
    lines.append("")

    # 4. Friction / Failure Summary
    all_tags = sorted(
        {tag for s in arm_summaries.values() for tag in s["friction_counts"].keys()}
    )
    lines.append("## Friction & Failure Modes")
    lines.append("")
    if not all_tags:
        lines.append("No friction or failure tags recorded across all trials.")
    else:
        header = "| Friction Tag | " + " | ".join(ARM_DISPLAY.get(a, a) for a in arms) + " |"
        sep = "|--------------|" + "|".join("------" for _ in arms) + "|"
        lines.append(header)
        lines.append(sep)
        for tag in all_tags:
            counts = [str(arm_summaries[a]["friction_counts"].get(tag, 0)) for a in arms]
            lines.append(f"| `{tag}` | " + " | ".join(counts) + " |")

    if agg["failed_trials"]:
        lines.append("")
        lines.append("### Failed Trials")
        lines.append("")
        for ft in agg["failed_trials"]:
            tag_list = ", ".join(f"`{t}`" for t in ft["tags"]) or "none"
            event_note = "; ".join(ft["events"][:3]) if ft["events"] else "see transcript"
            lines.append(
                f"- **`{ft['trial_id']}`** ({ft['scenario_id']} / Arm {ft['arm']}): "
                f"tags=[{tag_list}] — {event_note} "
                f"(transcript: `{ft.get('transcript_path') or 'n/a'}`)"
            )

    lines.append("")
    return "\n".join(lines)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="report.py",
        description="Aggregate weavr A/B/C evaluation JSON files into a Markdown report.",
    )
    parser.add_argument(
        "inputs",
        nargs="+",
        type=Path,
        help="One or more evaluation JSON files or directories containing them.",
    )
    parser.add_argument(
        "--output",
        "-o",
        type=Path,
        default=None,
        help="Optional output file path (prints to stdout if omitted).",
    )
    parser.add_argument(
        "--format",
        choices=("markdown", "json"),
        default="markdown",
        help="Output format (default: markdown).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        bundles = load_bundles(args.inputs)
        if args.format == "json":
            rendered = json.dumps(aggregate_bundles(bundles), indent=2) + "\n"
        else:
            rendered = render_markdown_report(bundles)
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        sys.stderr.write(f"ERROR: {exc}\n")
        return 2

    if args.output is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(rendered, encoding="utf-8", newline="\n")
    else:
        sys.stdout.write(rendered)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
