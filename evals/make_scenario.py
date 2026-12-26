#!/usr/bin/env python3
"""Deterministic sample-merge scenario generator (S1–S6) for Git and Jujutsu.

Usage:
    ./evals/make_scenario.py <S1|S2|S3|S4|S5|S6|all> <output-dir>

Single scenario:
    Materializes `repo/`, `meta.json`, and `verify/` directly into `<output-dir>`.

All scenarios (`all`):
    Materializes each scenario into `<output-dir>/<S1..S6>/` and writes
    `<output-dir>/index.json`. If `jj` is not installed, `S4` is gracefully
    skipped and recorded as skipped in `index.json`.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

# Ensure sibling `scenarios` package is importable regardless of cwd
sys.path.insert(0, str(Path(__file__).resolve().parent))

from scenarios import SCENARIO_BUILDERS, SCENARIO_ORDER
from scenarios.common import SkippedScenarioError, materialize_scenario


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="make_scenario.py",
        description="Generate deterministic sample-merge scenarios (S1–S6) for weavr.",
    )
    parser.add_argument(
        "scenario",
        choices=[*SCENARIO_ORDER, "all"],
        help="Scenario ID to generate (S1..S6) or 'all'.",
    )
    parser.add_argument(
        "output_dir",
        type=Path,
        help="Target output directory (e.g. /tmp/weavr-eval/S1 or /tmp/weavr-eval for 'all').",
    )
    parser.add_argument(
        "--json",
        action="store_true",
        dest="json_output",
        help="Emit summary metadata as JSON to stdout.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    out_dir = args.output_dir.resolve()

    if args.scenario == "all":
        out_dir.mkdir(parents=True, exist_ok=True)
        index: dict[str, Any] = {"schema_version": 1, "scenarios": {}}
        for scenario_id in SCENARIO_ORDER:
            spec = SCENARIO_BUILDERS[scenario_id]()
            target = out_dir / scenario_id
            try:
                meta = materialize_scenario(spec, target)
            except SkippedScenarioError as exc:
                index["scenarios"][scenario_id] = {
                    "status": "skipped",
                    "reason": str(exc),
                }
                if not args.json_output:
                    print(f"[SKIP] {scenario_id} ({spec.name}): {exc}")
                continue

            exp = meta["expected"]
            index["scenarios"][scenario_id] = {
                "status": "generated",
                "path": scenario_id,
                "vcs": meta["vcs"],
                "mode": meta["mode"],
                "conflicted_files": exp["conflicted_file_count"],
                "total_hunks": exp["total_hunks"],
                "ast_resolvable_hunks": exp["ast_resolvable_hunks"],
                "semantic_hunks": exp["semantic_hunks"],
            }
            if not args.json_output:
                print(
                    f"[OK]   {scenario_id} ({spec.name}) -> {target} "
                    f"[{meta['vcs']}, {exp['conflicted_file_count']} files, "
                    f"{exp['total_hunks']} hunks ({exp['ast_resolvable_hunks']} AST / "
                    f"{exp['semantic_hunks']} semantic)]"
                )

        index_path = out_dir / "index.json"
        index_path.write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8", newline="\n")
        if args.json_output:
            print(json.dumps(index, indent=2))
        return 0

    spec = SCENARIO_BUILDERS[args.scenario]()
    try:
        meta = materialize_scenario(spec, out_dir)
    except SkippedScenarioError as exc:
        if args.json_output:
            print(json.dumps({"scenario_id": args.scenario, "status": "skipped", "reason": str(exc)}))
        else:
            print(f"[SKIP] {args.scenario} ({spec.name}): {exc}", file=sys.stderr)
        return 0

    if args.json_output:
        print(json.dumps(meta, indent=2))
    else:
        exp = meta["expected"]
        print(
            f"[OK] {args.scenario} ({spec.name}) -> {out_dir}\n"
            f"     repo:   {out_dir / 'repo'}\n"
            f"     meta:   {out_dir / 'meta.json'}\n"
            f"     verify: {out_dir / 'verify' / 'run.py'}\n"
            f"     stats:  {meta['vcs']}, {exp['conflicted_file_count']} files, "
            f"{exp['total_hunks']} hunks ({exp['ast_resolvable_hunks']} AST / "
            f"{exp['semantic_hunks']} semantic)"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
