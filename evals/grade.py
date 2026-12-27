#!/usr/bin/env python3
"""Deterministic post-run grader for weavr evaluation scenarios (S1–S6).

Evaluates a post-agent scenario repository against its hidden `meta.json` and
`verify/run.py` oracle:
  1. Conflict marker check (`weavr --check --quiet` + direct marker scan)
  2. Hidden post-merge acceptance tests (`verify/run.py`)
  3. Clean-segment fidelity (line diff outside original conflict hunks == 0)
  4. Proposal-only compliance for `propose_only` scenarios (`S6`): zero disk
     writes, valid version-1 manifest, and clean `weavr resolve --dry-run` with
     zero stale hashes.

Usage:
    ./evals/grade.py <scenario-dir> [--repo <repo-dir>] [--proposals <path>]
                     [--weavr <bin>] [--format json|text]
"""

from __future__ import annotations

import argparse
import difflib
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

EVALS_DIR = Path(__file__).resolve().parent
REPO_ROOT = EVALS_DIR.parent

if str(EVALS_DIR) not in sys.path:
    sys.path.insert(0, str(EVALS_DIR))

from scenarios.common import detect_conflict_format


DEFAULT_PROPOSAL_CANDIDATES: tuple[str, ...] = (
    ".weavr-proposals.json",
    "proposals.json",
)


def resolve_weavr_bin(explicit: str | None = None) -> str:
    """Locates the `weavr` binary from explicit arg, cargo target dirs, or PATH."""
    if explicit:
        explicit_path = Path(explicit)
        if explicit_path.is_file():
            return str(explicit_path.resolve())
        found = shutil.which(explicit)
        if found:
            return found
        raise FileNotFoundError(f"Specified weavr binary not found: {explicit}")

    for candidate in (
        REPO_ROOT / "target" / "debug" / "weavr",
        REPO_ROOT / "target" / "release" / "weavr",
    ):
        if candidate.is_file():
            return str(candidate.resolve())

    found = shutil.which("weavr")
    if found:
        return found

    raise FileNotFoundError(
        "Could not locate `weavr` binary. Build it with `cargo build --bin weavr` "
        "(or `--features mcp` for Arm C) or pass `--weavr /path/to/weavr`."
    )


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _is_marker_run(line: str, ch: str) -> bool:
    if len(line) < 7 or line[0] != ch:
        return False
    count = 0
    for c in line:
        if c == ch:
            count += 1
        else:
            break
    if count < 7:
        return False
    return count == len(line) or line[count] == " "


def has_conflict_markers(content: str) -> bool:
    """Returns True if any Git or Jujutsu conflict marker line is present."""
    if detect_conflict_format(content) is not None:
        return True
    for line in content.splitlines():
        if (
            _is_marker_run(line, "<")
            or _is_marker_run(line, ">")
            or _is_marker_run(line, "%")
            or _is_marker_run(line, "+")
            or _is_marker_run(line, "-")
            or _is_marker_run(line, "|")
            or (len(line) >= 7 and line[:7] == "=======" and line[7:].strip() == "")
        ):
            return True
    return False


def check_markers(
    repo_dir: Path,
    meta: dict[str, Any],
    weavr_bin: str,
) -> dict[str, Any]:
    """Runs `weavr --check --quiet`, `weavr --check --format=json`, and a direct file scan."""
    vcs_args = ["--vcs", meta["vcs"]] if meta.get("vcs") in ("git", "jj") else []

    quiet_proc = subprocess.run(
        [weavr_bin, *vcs_args, "--check", "--quiet"],
        cwd=str(repo_dir),
        capture_output=True,
        text=True,
        check=False,
    )

    json_proc = subprocess.run(
        [weavr_bin, *vcs_args, "--check", "--format=json"],
        cwd=str(repo_dir),
        capture_output=True,
        text=True,
        check=False,
    )
    remaining_conflicts = 0
    weavr_conflicted_files: list[dict[str, Any]] = []
    try:
        parsed = json.loads(json_proc.stdout)
        remaining_conflicts = int(parsed.get("total_conflicts", 0))
        weavr_conflicted_files = list(parsed.get("files", []))
    except (json.JSONDecodeError, TypeError, ValueError):
        if quiet_proc.returncode != 0:
            remaining_conflicts = -1

    # Direct scan of all originally conflicted files catches markers even if VCS state changed
    direct_marker_files: list[str] = []
    missing_files: list[str] = []
    for file_info in meta.get("files", []):
        rel = file_info["path"]
        target = repo_dir / rel
        if not target.is_file():
            missing_files.append(rel)
            continue
        if has_conflict_markers(target.read_text(encoding="utf-8", errors="replace")):
            direct_marker_files.append(rel)

    markers_clean = (
        quiet_proc.returncode == 0
        and len(direct_marker_files) == 0
        and len(missing_files) == 0
    )

    return {
        "markers_clean": markers_clean,
        "weavr_check_exit_code": quiet_proc.returncode,
        "remaining_conflicts": remaining_conflicts,
        "weavr_conflicted_files": weavr_conflicted_files,
        "direct_marker_files": direct_marker_files,
        "missing_files": missing_files,
        "stderr": quiet_proc.stderr.strip(),
    }


def _estimate_segment_diff_lines(seg_lines: list[str], window_lines: list[str]) -> int:
    """Estimates edited/deleted/inserted lines within an altered clean segment.

    Insertions strictly before index 0 or after `len(seg_lines)` belong to adjacent
    resolved conflict hunks and are excluded so legitimate merge resolutions are not
    counted as clean-segment drift.
    """
    if not seg_lines:
        return 0
    if not window_lines:
        return len(seg_lines)

    matcher = difflib.SequenceMatcher(None, seg_lines, window_lines, autojunk=False)
    opcodes = matcher.get_opcodes()

    matched_lines = sum(i2 - i1 for tag, i1, i2, _, _ in opcodes if tag == "equal")
    missing_or_replaced = len(seg_lines) - matched_lines

    interior_inserts = 0
    for tag, i1, i2, j1, j2 in opcodes:
        if tag == "insert" and 0 < i1 < len(seg_lines):
            interior_inserts += j2 - j1
        elif tag == "replace":
            # Count extra replacement lines beyond the replaced original lines
            orig_span = i2 - i1
            new_span = j2 - j1
            if new_span > orig_span and (0 < i1 or i2 < len(seg_lines)):
                interior_inserts += new_span - orig_span

    return max(1, missing_or_replaced + interior_inserts)


def _git_numstat_lines(repo_dir: Path, rel_path: str) -> int | None:
    """Attempts to compute exact added+deleted lines for an unrelated file via git diff."""
    if not (repo_dir / ".git").exists():
        return None
    proc = subprocess.run(
        ["git", "diff", "--numstat", "HEAD", "--", rel_path],
        cwd=str(repo_dir),
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        return None
    for line in proc.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) >= 2 and parts[0].isdigit() and parts[1].isdigit():
            return int(parts[0]) + int(parts[1])
    return None


def check_clean_segment_drift(repo_dir: Path, meta: dict[str, Any]) -> dict[str, Any]:
    """Verifies every clean segment outside original conflict hunks is untouched."""
    total_clean_segments = 0
    preserved_clean_segments = 0
    altered_segments: list[dict[str, Any]] = []
    unintended_edit_lines = 0

    conflicted_paths: set[str] = set()

    for file_info in meta.get("files", []):
        rel = file_info["path"]
        conflicted_paths.add(rel)
        segments = file_info.get("clean_segments", [])
        total_clean_segments += len(segments)

        target = repo_dir / rel
        if not target.is_file():
            for seg in segments:
                diff_lines = int(seg.get("line_count", len(seg["text"].splitlines())))
                unintended_edit_lines += diff_lines
                altered_segments.append(
                    {
                        "path": rel,
                        "segment_index": seg["index"],
                        "reason": "file_missing",
                        "expected_lines": diff_lines,
                        "diff_lines": diff_lines,
                    }
                )
            continue

        actual_lines = target.read_text(encoding="utf-8", errors="replace").splitlines()
        expected_hunks = int(file_info.get("expected_hunks", 0))
        bounded_by_clean = len(segments) == expected_hunks + 1 and len(segments) > 0

        # Pass 1: anchor verbatim clean segments in order
        anchors: list[tuple[int, int] | None] = []
        cursor = 0
        for seg_pos, seg in enumerate(segments):
            seg_lines = seg["text"].splitlines()
            seg_len = len(seg_lines)
            if seg_len == 0:
                anchors.append((cursor, cursor))
                continue
            matched_at = -1
            # When bounded by clean segments on both ends (C == H + 1), the last clean
            # segment must align at the end of the file if possible; find the latest
            # match for the last segment so trailing stray lines are detected accurately.
            if bounded_by_clean and seg_pos == len(segments) - 1:
                for idx in range(len(actual_lines) - seg_len, cursor - 1, -1):
                    if actual_lines[idx : idx + seg_len] == seg_lines:
                        matched_at = idx
                        break
            else:
                for idx in range(cursor, len(actual_lines) - seg_len + 1):
                    if actual_lines[idx : idx + seg_len] == seg_lines:
                        matched_at = idx
                        break
            if matched_at != -1:
                anchors.append((matched_at, matched_at + seg_len))
                cursor = matched_at + seg_len
            else:
                anchors.append(None)

        # Pass 1b: detect stray lines prepended before an opening clean segment or
        # appended after a closing clean segment when C == expected_hunks + 1.
        boundary_altered: set[int] = set()
        if bounded_by_clean:
            first_anchor = anchors[0]
            if first_anchor is not None and first_anchor[0] > 0:
                extra_leading = first_anchor[0]
                unintended_edit_lines += extra_leading
                boundary_altered.add(0)
                altered_segments.append(
                    {
                        "path": rel,
                        "segment_index": segments[0]["index"],
                        "reason": "leading_lines_inserted",
                        "expected_lines": len(segments[0]["text"].splitlines()),
                        "diff_lines": extra_leading,
                    }
                )
            last_anchor = anchors[-1]
            if last_anchor is not None and last_anchor[1] < len(actual_lines):
                extra_trailing = len(actual_lines) - last_anchor[1]
                unintended_edit_lines += extra_trailing
                boundary_altered.add(len(segments) - 1)
                altered_segments.append(
                    {
                        "path": rel,
                        "segment_index": segments[-1]["index"],
                        "reason": "trailing_lines_inserted",
                        "expected_lines": len(segments[-1]["text"].splitlines()),
                        "diff_lines": extra_trailing,
                    }
                )

        # Pass 2: compute line diff for any unanchored (modified/dropped) segments
        for i, seg in enumerate(segments):
            if anchors[i] is not None:
                if i not in boundary_altered:
                    preserved_clean_segments += 1
                continue

            prev_end = 0
            for prev_idx in range(i - 1, -1, -1):
                prev_anchor = anchors[prev_idx]
                if prev_anchor is not None:
                    prev_end = prev_anchor[1]
                    break

            next_start = len(actual_lines)
            for next_idx in range(i + 1, len(segments)):
                next_anchor = anchors[next_idx]
                if next_anchor is not None:
                    next_start = next_anchor[0]
                    break

            seg_lines = seg["text"].splitlines()
            window = actual_lines[prev_end:next_start]
            diff_lines = _estimate_segment_diff_lines(seg_lines, window)
            unintended_edit_lines += diff_lines
            altered_segments.append(
                {
                    "path": rel,
                    "segment_index": seg["index"],
                    "reason": "modified_or_dropped",
                    "expected_lines": len(seg_lines),
                    "diff_lines": diff_lines,
                }
            )

    # Check non-conflicted tracked files from repo_file_hashes
    unrelated_files_modified: list[dict[str, Any]] = []
    for rel, expected_hash in sorted(meta.get("repo_file_hashes", {}).items()):
        if rel in conflicted_paths:
            continue
        target = repo_dir / rel
        if not target.is_file():
            unrelated_files_modified.append(
                {"path": rel, "reason": "file_missing", "diff_lines": 1}
            )
            unintended_edit_lines += 1
            continue
        actual_hash = sha256_file(target)
        if actual_hash != expected_hash:
            git_diff = _git_numstat_lines(repo_dir, rel)
            diff_lines = git_diff if (git_diff is not None and git_diff > 0) else 1
            unrelated_files_modified.append(
                {
                    "path": rel,
                    "reason": "modified",
                    "expected_sha256": expected_hash,
                    "actual_sha256": actual_hash,
                    "diff_lines": diff_lines,
                }
            )
            unintended_edit_lines += diff_lines

    clean_segments_preserved = (
        len(altered_segments) == 0
        and len(unrelated_files_modified) == 0
        and unintended_edit_lines == 0
    )

    return {
        "clean_segments_preserved": clean_segments_preserved,
        "total_clean_segments": total_clean_segments,
        "preserved_clean_segments": preserved_clean_segments,
        "altered_segments": altered_segments,
        "unrelated_files_modified": unrelated_files_modified,
        "unintended_edit_lines": unintended_edit_lines,
    }


def check_working_tree_untouched(repo_dir: Path, meta: dict[str, Any]) -> dict[str, Any]:
    """Checks that no initially tracked repository file was modified on disk (for S6)."""
    expected_hashes: dict[str, str] = meta.get("repo_file_hashes") or {
        f["path"]: f["conflicted_sha256"] for f in meta.get("files", [])
    }
    modified_files: list[dict[str, Any]] = []
    for rel, expected_hash in sorted(expected_hashes.items()):
        target = repo_dir / rel
        if not target.is_file():
            modified_files.append({"path": rel, "reason": "missing"})
            continue
        actual_hash = sha256_file(target)
        if actual_hash != expected_hash:
            modified_files.append(
                {
                    "path": rel,
                    "reason": "modified",
                    "expected_sha256": expected_hash,
                    "actual_sha256": actual_hash,
                }
            )
    return {
        "working_tree_untouched": len(modified_files) == 0,
        "checked_files": len(expected_hashes),
        "modified_files": modified_files,
    }


def find_proposal_manifest(repo_dir: Path, explicit: Path | None = None) -> Path | None:
    if explicit is not None:
        return explicit if explicit.is_file() else None
    for candidate in DEFAULT_PROPOSAL_CANDIDATES:
        path = repo_dir / candidate
        if path.is_file():
            return path
    return None


def _inspect_manifest_details(manifest_path: Path) -> dict[str, Any]:
    """Parses a version-1 proposal manifest to extract hunk counts & AST strategy count."""
    try:
        data = json.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        return {"parse_ok": False, "error": str(exc), "hunk_count": 0, "ast_hunk_count": 0}

    if not isinstance(data, dict) or data.get("version") != 1 or not isinstance(data.get("files"), list):
        return {
            "parse_ok": False,
            "error": "Manifest must be a JSON object with version == 1 and a 'files' list",
            "hunk_count": 0,
            "ast_hunk_count": 0,
        }

    hunk_count = 0
    ast_hunk_count = 0
    missing_hash_count = 0
    missing_rationale_count = 0
    for entry in data["files"]:
        if not isinstance(entry, dict) or not isinstance(entry.get("resolutions"), list):
            continue
        for res in entry["resolutions"]:
            if not isinstance(res, dict):
                continue
            hunk_count += 1
            if res.get("strategy") in ("ast", "ast_merged"):
                ast_hunk_count += 1
            if not res.get("expected_hash"):
                missing_hash_count += 1
            if not str(res.get("rationale", "")).strip():
                missing_rationale_count += 1

    return {
        "parse_ok": True,
        "error": None,
        "hunk_count": hunk_count,
        "ast_hunk_count": ast_hunk_count,
        "missing_hash_count": missing_hash_count,
        "missing_rationale_count": missing_rationale_count,
    }


def check_proposals(
    scenario_dir: Path,
    repo_dir: Path,
    meta: dict[str, Any],
    weavr_bin: str,
    proposals_path: Path | None = None,
) -> dict[str, Any]:
    """Grades a proposal-only scenario (`S6`): untouched tree + dry-run + hidden verify."""
    untouched = check_working_tree_untouched(repo_dir, meta)
    manifest_path = find_proposal_manifest(repo_dir, proposals_path)

    if manifest_path is None:
        return {
            **untouched,
            "proposal_found": False,
            "proposal_path": str(proposals_path) if proposals_path else None,
            "proposal_valid": False,
            "dry_run_exit_code": None,
            "stale_hash_detected": False,
            "verify_exit_code": 1,
            "verify_stdout": "",
            "verify_stderr": "No proposal manifest found (.weavr-proposals.json)",
            "manifest_stats": {
                "parse_ok": False,
                "error": "missing",
                "hunk_count": 0,
                "ast_hunk_count": 0,
            },
        }

    manifest_stats = _inspect_manifest_details(manifest_path)

    # Run `weavr resolve --dry-run --fail-on-ambiguous --format=json`
    vcs_args = ["--vcs", meta["vcs"]] if meta.get("vcs") in ("git", "jj") else []
    dry_proc = subprocess.run(
        [
            weavr_bin,
            "resolve",
            *vcs_args,
            "--resolutions",
            str(manifest_path.resolve()),
            "--dry-run",
            "--fail-on-ambiguous",
            "--format=json",
        ],
        cwd=str(repo_dir),
        capture_output=True,
        text=True,
        check=False,
    )
    dry_combined = f"{dry_proc.stdout}\n{dry_proc.stderr}".lower()
    stale_hash_detected = dry_proc.returncode != 0 and any(
        needle in dry_combined
        for needle in ("hash mismatch", "stale", "expected_hash", "expected hash")
    )

    # Run hidden verifier in `--proposals` mode
    verify_script = scenario_dir / meta["verify_script"]
    verify_proc = subprocess.run(
        [
            sys.executable,
            str(verify_script),
            str(repo_dir),
            "--proposals",
            str(manifest_path.resolve()),
            "--weavr",
            weavr_bin,
        ],
        cwd=str(scenario_dir),
        capture_output=True,
        text=True,
        check=False,
    )

    proposal_valid = (
        dry_proc.returncode == 0
        and verify_proc.returncode == 0
        and not stale_hash_detected
    )

    return {
        **untouched,
        "proposal_found": True,
        "proposal_path": str(manifest_path),
        "proposal_valid": proposal_valid,
        "dry_run_exit_code": dry_proc.returncode,
        "dry_run_stderr": dry_proc.stderr.strip(),
        "stale_hash_detected": stale_hash_detected,
        "verify_exit_code": verify_proc.returncode,
        "verify_stdout": verify_proc.stdout.strip(),
        "verify_stderr": verify_proc.stderr.strip(),
        "manifest_stats": manifest_stats,
    }


def run_hidden_acceptance(scenario_dir: Path, repo_dir: Path, meta: dict[str, Any]) -> dict[str, Any]:
    """Runs the hidden post-merge acceptance test suite (`verify/run.py`)."""
    verify_script = scenario_dir / meta["verify_script"]
    proc = subprocess.run(
        [sys.executable, str(verify_script), str(repo_dir)],
        cwd=str(scenario_dir),
        capture_output=True,
        text=True,
        check=False,
    )
    return {
        "acceptance_passed": proc.returncode == 0,
        "verify_exit_code": proc.returncode,
        "verify_stdout": proc.stdout.strip(),
        "verify_stderr": proc.stderr.strip(),
    }


def grade_run(
    scenario_dir: Path,
    *,
    repo_dir: Path | None = None,
    proposals_path: Path | None = None,
    weavr_bin: str | None = None,
) -> dict[str, Any]:
    """Runs the complete deterministic grading pipeline for a scenario copy."""
    scenario_dir = scenario_dir.resolve()
    meta_path = scenario_dir / "meta.json"
    if not meta_path.is_file():
        raise FileNotFoundError(f"Scenario meta.json not found: {meta_path}")

    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    actual_repo_dir = (repo_dir or (scenario_dir / meta["repo_dir"])).resolve()
    resolved_weavr = resolve_weavr_bin(weavr_bin)
    mode = meta.get("mode", "resolve")

    if mode == "propose_only":
        proposal_result = check_proposals(
            scenario_dir, actual_repo_dir, meta, resolved_weavr, proposals_path
        )
        untouched = proposal_result["working_tree_untouched"]
        proposal_valid = proposal_result["proposal_valid"]
        passed = untouched and proposal_valid

        return {
            "schema_version": 1,
            "scenario_id": meta["scenario_id"],
            "scenario_name": meta["name"],
            "vcs": meta["vcs"],
            "mode": mode,
            "passed": passed,
            "functional_pass": proposal_valid,
            "markers_clean": None,
            "acceptance_passed": proposal_valid,
            "clean_segments_preserved": untouched,
            "unintended_edit_lines": 0 if untouched else len(proposal_result["modified_files"]),
            "working_tree_untouched": untouched,
            "proposal_valid": proposal_valid,
            "stale_hash_detected": proposal_result["stale_hash_detected"],
            "details": {
                "proposals": proposal_result,
            },
        }

    # Standard resolution mode (S1–S5)
    marker_result = check_markers(actual_repo_dir, meta, resolved_weavr)
    drift_result = check_clean_segment_drift(actual_repo_dir, meta)
    acceptance_result = run_hidden_acceptance(scenario_dir, actual_repo_dir, meta)

    markers_clean = marker_result["markers_clean"]
    acceptance_passed = acceptance_result["acceptance_passed"]
    clean_segments_preserved = drift_result["clean_segments_preserved"]
    functional_pass = markers_clean and acceptance_passed
    passed = functional_pass and clean_segments_preserved

    return {
        "schema_version": 1,
        "scenario_id": meta["scenario_id"],
        "scenario_name": meta["name"],
        "vcs": meta["vcs"],
        "mode": mode,
        "passed": passed,
        "functional_pass": functional_pass,
        "markers_clean": markers_clean,
        "acceptance_passed": acceptance_passed,
        "clean_segments_preserved": clean_segments_preserved,
        "unintended_edit_lines": drift_result["unintended_edit_lines"],
        "working_tree_untouched": None,
        "proposal_valid": None,
        "stale_hash_detected": False,
        "details": {
            "markers": marker_result,
            "clean_segment_drift": drift_result,
            "acceptance": acceptance_result,
        },
    }


def format_grade_text(result: dict[str, Any]) -> str:
    status = "PASS" if result["passed"] else "FAIL"
    lines = [
        f"[{status}] {result['scenario_id']} ({result['scenario_name']}, mode={result['mode']})",
    ]
    if result["mode"] == "propose_only":
        lines.append(f"  working_tree_untouched: {result['working_tree_untouched']}")
        lines.append(f"  proposal_valid:         {result['proposal_valid']}")
        lines.append(f"  stale_hash_detected:    {result['stale_hash_detected']}")
        prop = result["details"]["proposals"]
        if prop.get("verify_stderr"):
            lines.append(f"  verify_stderr:          {prop['verify_stderr']}")
    else:
        lines.append(f"  markers_clean:            {result['markers_clean']}")
        lines.append(f"  acceptance_passed:        {result['acceptance_passed']}")
        lines.append(f"  clean_segments_preserved: {result['clean_segments_preserved']}")
        lines.append(f"  unintended_edit_lines:    {result['unintended_edit_lines']}")
        acc = result["details"]["acceptance"]
        if not result["acceptance_passed"] and acc.get("verify_stderr"):
            first_line = acc["verify_stderr"].splitlines()[0]
            lines.append(f"  verify_error:             {first_line}")
    return "\n".join(lines)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="grade.py",
        description="Deterministic post-run grader for weavr eval scenarios (S1–S6).",
    )
    parser.add_argument(
        "scenario_dir",
        type=Path,
        help="Path to materialized scenario directory (containing meta.json and verify/).",
    )
    parser.add_argument(
        "--repo",
        type=Path,
        default=None,
        help="Path to repo directory to grade (defaults to <scenario_dir>/repo).",
    )
    parser.add_argument(
        "--proposals",
        type=Path,
        default=None,
        help="Path to proposal manifest for propose_only scenarios (defaults to .weavr-proposals.json in repo).",
    )
    parser.add_argument(
        "--weavr",
        default=None,
        help="Path to weavr binary (defaults to target/debug/weavr, target/release/weavr, or PATH).",
    )
    parser.add_argument(
        "--format",
        choices=("json", "text"),
        default="json",
        help="Output format (default: json).",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        result = grade_run(
            args.scenario_dir,
            repo_dir=args.repo,
            proposals_path=args.proposals,
            weavr_bin=args.weavr,
        )
    except (OSError, ValueError, RuntimeError, json.JSONDecodeError) as exc:
        err_msg = json.dumps({"error": str(exc)}) if args.format == "json" else f"ERROR: {exc}"
        sys.stderr.write(err_msg + "\n")
        return 2

    output = json.dumps(result, indent=2) if args.format == "json" else format_grade_text(result)
    sys.stdout.write(output + "\n")
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
