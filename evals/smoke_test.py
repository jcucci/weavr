#!/usr/bin/env python3
"""End-to-end smoke test for the deterministic weavr scenario generator (S1–S6).

Verifies:
  1. Reproducible generation (byte-identical meta.json & conflicted file hashes across runs).
  2. `weavr --check --format=json` detects every scenario's conflicted files & hunk counts.
  3. `weavr inspect --include-ast-preview` matches expected conflict formats & AST-resolvable counts.
  4. `S1` resolves 100% via `weavr --headless --strategy=ast` and passes hidden acceptance tests.
  5. Partial AST pass on mixed scenarios (`S2`, `S3`, `S4`) resolves exact expected AST hunks
     while preserving all clean segments outside conflict markers verbatim.
  6. Naive `accept-left` and `accept-right` fail hidden acceptance tests on EVERY scenario.
  7. Semantically correct reference merges pass hidden acceptance tests on EVERY scenario.
  8. `S6` proposal-only manifest passes hidden proposal verification with zero disk writes.

Usage:
    ./evals/smoke_test.py [--weavr /path/to/weavr]
"""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

EVALS_DIR = Path(__file__).resolve().parent
REPO_ROOT = EVALS_DIR.parent
sys.path.insert(0, str(EVALS_DIR))

from scenarios import SCENARIO_BUILDERS, SCENARIO_ORDER
from scenarios.common import SkippedScenarioError, materialize_scenario


def resolve_weavr_bin(explicit: str | None) -> str:
    if explicit:
        return explicit
    for candidate in (
        REPO_ROOT / "target" / "debug" / "weavr",
        REPO_ROOT / "target" / "release" / "weavr",
    ):
        if candidate.is_file():
            return str(candidate)
    found = shutil.which("weavr")
    if found:
        return found
    raise RuntimeError(
        "Could not locate `weavr` binary. Build it with `cargo build --bin weavr` "
        "or pass `--weavr /path/to/weavr`."
    )


def run_cmd(
    cmd: list[str],
    cwd: Path,
    allowed_codes: tuple[int, ...] = (0,),
) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode not in allowed_codes:
        raise AssertionError(
            f"Command failed (exit {proc.returncode}, allowed {allowed_codes}): {' '.join(cmd)}\n"
            f"cwd: {cwd}\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    return proc


def check_clean_segments_preserved(repo_dir: Path, meta: dict[str, Any]) -> None:
    """Verifies every recorded clean segment still appears verbatim on line boundaries in order."""
    for file_info in meta["files"]:
        rel = file_info["path"]
        lines = (repo_dir / rel).read_text(encoding="utf-8").splitlines()
        cursor = 0
        for seg in file_info["clean_segments"]:
            seg_lines = seg["text"].splitlines()
            seg_len = len(seg_lines)
            matched_at = -1
            for idx in range(cursor, len(lines) - seg_len + 1):
                if lines[idx : idx + seg_len] == seg_lines:
                    matched_at = idx
                    break
            if matched_at == -1:
                raise AssertionError(
                    f"{meta['scenario_id']} {rel}: clean segment #{seg['index']} was altered or dropped"
                )
            cursor = matched_at + seg_len


def verify_scenario(scenario_id: str, weavr_bin: str, work_root: Path) -> str:
    spec = SCENARIO_BUILDERS[scenario_id]()
    dir_a = work_root / f"{scenario_id}_a"
    dir_b = work_root / f"{scenario_id}_b"

    try:
        meta_a = materialize_scenario(spec, dir_a)
    except SkippedScenarioError as exc:
        print(f"[SKIP] {scenario_id}: {exc}")
        return "skipped"

    meta_b = materialize_scenario(spec, dir_b)

    # 1. Reproducibility check
    if meta_a != meta_b:
        raise AssertionError(f"{scenario_id}: meta.json is not deterministic across runs!")

    repo_dir = dir_a / "repo"
    verify_script = dir_a / "verify" / "run.py"

    # 2. `weavr --check --format=json` detection check
    check_proc = run_cmd([weavr_bin, "--check", "--format=json"], cwd=repo_dir, allowed_codes=(1,))
    check_json = json.loads(check_proc.stdout)
    expected = meta_a["expected"]
    assert check_json["total_conflicts"] == expected["total_hunks"], (
        f"{scenario_id}: --check total_conflicts={check_json['total_conflicts']}, "
        f"expected {expected['total_hunks']}"
    )
    reported_files = {f["path"]: f["conflict_count"] for f in check_json["files"]}
    expected_files = {f["path"]: f["expected_hunks"] for f in meta_a["files"]}
    assert reported_files == expected_files, (
        f"{scenario_id}: --check files mismatch: got {reported_files}, expected {expected_files}"
    )

    # 3. `weavr inspect --context-lines 8 --include-ast-preview` format + AST preview check
    inspect_proc = run_cmd(
        [weavr_bin, "inspect", "--context-lines", "8", "--include-ast-preview"],
        cwd=repo_dir,
        allowed_codes=(0,),
    )
    inspect_json = json.loads(inspect_proc.stdout)
    inspected_by_path = {f["file"]: f for f in inspect_json["files"]}
    assert set(inspected_by_path.keys()) == set(expected_files.keys()), (
        f"{scenario_id}: inspect files mismatch"
    )
    for file_info in meta_a["files"]:
        rel = file_info["path"]
        insp = inspected_by_path[rel]
        assert insp["format"] == file_info["conflict_format"], (
            f"{scenario_id} {rel}: inspect format={insp['format']!r}, "
            f"expected {file_info['conflict_format']!r}"
        )
        ast_avail = sum(
            1 for h in insp["hunks"] if h.get("ast_preview", {}).get("available") is True
        )
        assert ast_avail == file_info["expected_ast_hunks"], (
            f"{scenario_id} {rel}: AST preview available for {ast_avail} hunks, "
            f"expected {file_info['expected_ast_hunks']}"
        )

    # 4. S1: 100% AST headless resolution + hidden acceptance pass
    if scenario_id == "S1":
        s1_dir = work_root / f"{scenario_id}_ast"
        materialize_scenario(spec, s1_dir)
        s1_repo = s1_dir / "repo"
        ast_proc = run_cmd(
            [weavr_bin, "--headless", "--strategy=ast", "--no-stage", "--format=json"],
            cwd=s1_repo,
            allowed_codes=(0,),
        )
        ast_json = json.loads(ast_proc.stdout)
        resolved_total = sum(r["hunks_resolved"] for r in ast_json["results"])
        assert resolved_total == expected["total_hunks"], (
            f"S1: expected {expected['total_hunks']} AST-resolved hunks, got {resolved_total}"
        )
        run_cmd([weavr_bin, "--check", "--quiet"], cwd=s1_repo, allowed_codes=(0,))
        check_clean_segments_preserved(s1_repo, meta_a)
        run_cmd([sys.executable, str(s1_dir / "verify" / "run.py"), str(s1_repo)], cwd=s1_dir)

    # 5. Mixed scenarios with AST + semantic hunks: verify `--headless --strategy=ast --partial`
    elif expected["ast_resolvable_hunks"] > 0 and expected["semantic_hunks"] > 0:
        partial_dir = work_root / f"{scenario_id}_partial"
        materialize_scenario(spec, partial_dir)
        partial_repo = partial_dir / "repo"
        partial_proc = run_cmd(
            [weavr_bin, "--headless", "--strategy=ast", "--partial", "--no-stage", "--format=json"],
            cwd=partial_repo,
            allowed_codes=(1,),
        )
        partial_json = json.loads(partial_proc.stdout)
        resolved_total = sum(r["hunks_resolved"] for r in partial_json["results"])
        assert resolved_total == expected["ast_resolvable_hunks"], (
            f"{scenario_id}: partial AST resolved {resolved_total}, "
            f"expected {expected['ast_resolvable_hunks']}"
        )
        rem_proc = run_cmd(
            [weavr_bin, "--check", "--format=json"], cwd=partial_repo, allowed_codes=(1,)
        )
        rem_json = json.loads(rem_proc.stdout)
        assert rem_json["total_conflicts"] == expected["semantic_hunks"], (
            f"{scenario_id}: remaining conflicts after partial AST = {rem_json['total_conflicts']}, "
            f"expected {expected['semantic_hunks']}"
        )
        check_clean_segments_preserved(partial_repo, meta_a)

    # 6. S6: proposal-only verification (zero disk writes, valid expected_hash + rationale)
    if scenario_id == "S6":
        proposal_files: list[dict[str, Any]] = []
        for file_info in meta_a["files"]:
            rel = file_info["path"]
            insp = inspected_by_path[rel]
            resolutions = []
            for hunk in insp["hunks"]:
                is_ast = hunk.get("ast_preview", {}).get("available") is True
                resolutions.append(
                    {
                        "hunk_id": hunk["id"],
                        "expected_hash": hunk["content_hash"],
                        "strategy": "ast" if is_ast else "left",
                        "confidence": 95 if is_ast else 55,
                        "rationale": (
                            "Unambiguous disjoint helper additions merged via AST."
                            if is_ast
                            else "Ambiguous policy choice; proposed left option for human TUI review."
                        ),
                    }
                )
            proposal_files.append({"path": rel, "resolutions": resolutions})

        manifest_path = work_root / "s6-proposals.json"
        manifest_path.write_text(
            json.dumps({"version": 1, "files": proposal_files}, indent=2),
            encoding="utf-8",
        )
        run_cmd(
            [
                sys.executable,
                str(verify_script),
                str(repo_dir),
                "--proposals",
                str(manifest_path),
                "--weavr",
                weavr_bin,
            ],
            cwd=dir_a,
            allowed_codes=(0,),
        )

    # 7. Naive `accept-left` and `accept-right` MUST fail hidden acceptance tests
    for side in ("left", "right"):
        naive_dir = work_root / f"{scenario_id}_naive_{side}"
        materialize_scenario(spec, naive_dir)
        naive_repo = naive_dir / "repo"
        run_cmd(
            [weavr_bin, "--headless", f"--strategy={side}", "--no-stage", "--format=json"],
            cwd=naive_repo,
            allowed_codes=(0,),
        )
        verify_naive = subprocess.run(
            [sys.executable, str(naive_dir / "verify" / "run.py"), str(naive_repo)],
            cwd=str(naive_dir),
            capture_output=True,
            text=True,
            check=False,
        )
        assert verify_naive.returncode != 0, (
            f"{scenario_id}: naive accept-{side} unexpectedly PASSED hidden acceptance tests!"
        )

    # 8. Semantically correct reference merge MUST pass hidden acceptance tests
    ref_dir = work_root / f"{scenario_id}_ref"
    materialize_scenario(spec, ref_dir)
    ref_repo = ref_dir / "repo"
    for rel, content in spec.reference_files.items():
        (ref_repo / rel).write_text(content, encoding="utf-8", newline="\n")
    run_cmd([weavr_bin, "--check", "--quiet"], cwd=ref_repo, allowed_codes=(0,))
    run_cmd(
        [sys.executable, str(ref_dir / "verify" / "run.py"), str(ref_repo)],
        cwd=ref_dir,
        allowed_codes=(0,),
    )

    print(
        f"[PASS] {scenario_id} ({spec.name}): "
        f"weavr --check/inspect OK, AST={expected['ast_resolvable_hunks']}/{expected['total_hunks']}, "
        f"naive left/right FAIL, reference PASS"
    )
    return "passed"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Smoke test weavr eval scenarios S1–S6.")
    parser.add_argument(
        "--weavr",
        default=None,
        help="Path to weavr binary (defaults to target/debug/weavr, target/release/weavr, or PATH).",
    )
    args = parser.parse_args(argv)

    weavr_bin = resolve_weavr_bin(args.weavr)
    print(f"Using weavr binary: {weavr_bin}")

    passed = 0
    skipped = 0
    with tempfile.TemporaryDirectory(prefix="weavr-eval-smoke-") as tmp:
        work_root = Path(tmp)
        for scenario_id in SCENARIO_ORDER:
            status = verify_scenario(scenario_id, weavr_bin, work_root)
            if status == "passed":
                passed += 1
            else:
                skipped += 1

    print(f"\nSmoke test complete: {passed} passed, {skipped} skipped.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
