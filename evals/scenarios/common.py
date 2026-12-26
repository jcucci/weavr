"""Shared infrastructure for deterministic weavr eval scenario generation.

Uses only the Python 3 standard library so scenarios materialize reproducibly
with zero external dependencies and run offline via `cargo test --offline`.
"""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import stat
import subprocess
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any


GIT_BASE_DATE = "2026-01-01T00:00:00Z"
GIT_LEFT_DATE = "2026-01-01T00:01:00Z"
GIT_RIGHT_DATE = "2026-01-01T00:02:00Z"
AUTHOR_NAME = "weavr-eval"
AUTHOR_EMAIL = "eval@weavr.dev"


class SkippedScenarioError(RuntimeError):
    """Raised when a scenario cannot be materialized due to a missing optional tool (e.g. jj)."""


@dataclass(frozen=True)
class FileExpectation:
    path: str
    language: str
    conflict_format: str  # "git" | "jj_diff" | "jj_snapshot"
    expected_hunks: int
    expected_ast_hunks: int
    expected_semantic_hunks: int


@dataclass(frozen=True)
class ScenarioSpec:
    scenario_id: str
    name: str
    description: str
    vcs: str  # "git" | "jj"
    mode: str  # "resolve" | "propose_only"
    crate_name: str
    base_files: dict[str, str]
    left_files: dict[str, str]
    right_files: dict[str, str]
    reference_files: dict[str, str]
    base_commit_msg: str
    left_commit_msg: str
    right_commit_msg: str
    expected_files: list[FileExpectation]
    acceptance_tests_rs: str
    ambiguous_hunks: list[dict[str, Any]] = field(default_factory=list)
    jj_snapshot_files: list[str] = field(default_factory=list)


def sha256_text(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def cargo_toml(crate_name: str, description: str) -> str:
    return (
        "[package]\n"
        f'name = "{crate_name}"\n'
        'version = "0.1.0"\n'
        'edition = "2021"\n'
        f'description = "{description}"\n'
        "\n"
        "[dependencies]\n"
    )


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


def _is_git_separator(line: str) -> bool:
    return len(line) >= 7 and line[:7] == "=======" and line[7:].strip() == ""


def detect_conflict_format(content: str) -> str | None:
    """Matches weavr-core's detect_format logic for git, jj_diff, and jj_snapshot."""
    in_conflict = False
    saw_plus = False
    saw_percent = False

    for line in content.splitlines():
        if in_conflict:
            if _is_marker_run(line, ">"):
                if saw_percent:
                    return "jj_diff"
                if saw_plus:
                    return "jj_snapshot"
                return None
            if _is_marker_run(line, "%"):
                saw_percent = True
            elif _is_marker_run(line, "+"):
                saw_plus = True
            if _is_marker_run(line, "|") or _is_git_separator(line):
                return "git"
        elif _is_marker_run(line, "<"):
            in_conflict = True
    return None


def extract_clean_segments(content: str) -> tuple[list[dict[str, Any]], int]:
    """Splits file content into clean segments outside conflict marker blocks.

    Returns (clean_segments, hunk_count). Clean segments match weavr-core's
    Segment::Clean boundaries (line-joined text outside `<<<<<<< ... >>>>>>>`).
    """
    lines = content.splitlines()
    clean_segments: list[dict[str, Any]] = []
    clean_buf: list[str] = []
    in_conflict = False
    hunk_count = 0

    def flush_clean() -> None:
        if clean_buf:
            text = "\n".join(clean_buf)
            clean_segments.append(
                {
                    "index": len(clean_segments),
                    "sha256": sha256_text(text),
                    "line_count": len(clean_buf),
                    "text": text,
                }
            )
            clean_buf.clear()

    for line in lines:
        if not in_conflict:
            if _is_marker_run(line, "<"):
                flush_clean()
                in_conflict = True
            else:
                clean_buf.append(line)
        else:
            if _is_marker_run(line, ">"):
                in_conflict = False
                hunk_count += 1

    if in_conflict:
        raise RuntimeError("Unclosed conflict marker encountered while extracting clean segments")

    flush_clean()
    return clean_segments, hunk_count


def _write_files(root: Path, files: dict[str, str]) -> None:
    for rel, content in sorted(files.items()):
        dest = root / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(content, encoding="utf-8", newline="\n")


def _run(
    cmd: list[str],
    cwd: Path,
    env: dict[str, str] | None = None,
    allowed_codes: tuple[int, ...] = (0,),
) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode not in allowed_codes:
        raise RuntimeError(
            f"Command failed (exit {proc.returncode}): {' '.join(cmd)}\n"
            f"cwd: {cwd}\n"
            f"stdout:\n{proc.stdout}\n"
            f"stderr:\n{proc.stderr}"
        )
    return proc


def _git_env(timestamp: str) -> dict[str, str]:
    env = os.environ.copy()
    env.update(
        {
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_AUTHOR_NAME": AUTHOR_NAME,
            "GIT_AUTHOR_EMAIL": AUTHOR_EMAIL,
            "GIT_COMMITTER_NAME": AUTHOR_NAME,
            "GIT_COMMITTER_EMAIL": AUTHOR_EMAIL,
            "GIT_AUTHOR_DATE": timestamp,
            "GIT_COMMITTER_DATE": timestamp,
            "LC_ALL": "C",
        }
    )
    return env


def materialize_git_repo(spec: ScenarioSpec, repo_dir: Path) -> None:
    repo_dir.mkdir(parents=True, exist_ok=True)
    _run(["git", "init", "-b", "main"], cwd=repo_dir, env=_git_env(GIT_BASE_DATE))
    _run(["git", "config", "user.name", AUTHOR_NAME], cwd=repo_dir, env=_git_env(GIT_BASE_DATE))
    _run(["git", "config", "user.email", AUTHOR_EMAIL], cwd=repo_dir, env=_git_env(GIT_BASE_DATE))
    _run(
        ["git", "config", "merge.conflictStyle", "merge"],
        cwd=repo_dir,
        env=_git_env(GIT_BASE_DATE),
    )
    _run(["git", "config", "core.autocrlf", "false"], cwd=repo_dir, env=_git_env(GIT_BASE_DATE))

    # Base commit on main
    _write_files(repo_dir, spec.base_files)
    _run(["git", "add", "-A"], cwd=repo_dir, env=_git_env(GIT_BASE_DATE))
    _run(
        ["git", "commit", "-m", spec.base_commit_msg],
        cwd=repo_dir,
        env=_git_env(GIT_BASE_DATE),
    )

    # Left branch (feat/left)
    _run(["git", "checkout", "-b", "feat/left"], cwd=repo_dir, env=_git_env(GIT_LEFT_DATE))
    _write_files(repo_dir, spec.left_files)
    _run(["git", "add", "-A"], cwd=repo_dir, env=_git_env(GIT_LEFT_DATE))
    _run(
        ["git", "commit", "-m", spec.left_commit_msg],
        cwd=repo_dir,
        env=_git_env(GIT_LEFT_DATE),
    )

    # Right branch (feat/right)
    _run(
        ["git", "checkout", "-b", "feat/right", "main"],
        cwd=repo_dir,
        env=_git_env(GIT_RIGHT_DATE),
    )
    _write_files(repo_dir, spec.right_files)
    _run(["git", "add", "-A"], cwd=repo_dir, env=_git_env(GIT_RIGHT_DATE))
    _run(
        ["git", "commit", "-m", spec.right_commit_msg],
        cwd=repo_dir,
        env=_git_env(GIT_RIGHT_DATE),
    )

    # Merge feat/right into feat/left -> expected conflict (exit 1)
    _run(["git", "checkout", "feat/left"], cwd=repo_dir, env=_git_env(GIT_RIGHT_DATE))
    merge_proc = _run(
        ["git", "merge", "--no-ff", "feat/right", "-m", f"Merge feat/right into feat/left ({spec.scenario_id})"],
        cwd=repo_dir,
        env=_git_env(GIT_RIGHT_DATE),
        allowed_codes=(0, 1),
    )
    if merge_proc.returncode != 1:
        raise RuntimeError(
            f"Expected git merge conflicts for {spec.scenario_id}, but merge exited {merge_proc.returncode}"
        )


def _jj_cmd(
    args: list[str],
    *,
    timestamp: str,
    seed: int = 42,
    marker_style: str | None = None,
) -> list[str]:
    cmd = [
        "jj",
        "--no-pager",
        "--config",
        f'user.name="{AUTHOR_NAME}"',
        "--config",
        f'user.email="{AUTHOR_EMAIL}"',
        "--config",
        "ui.paginate=never",
        "--config",
        f'debug.commit-timestamp="{timestamp}"',
        "--config",
        f"debug.randomness-seed={seed}",
    ]
    if marker_style is not None:
        cmd.extend(["--config", f'ui.conflict-marker-style="{marker_style}"'])
    cmd.extend(args)
    return cmd


def materialize_jj_repo(spec: ScenarioSpec, repo_dir: Path) -> None:
    if shutil.which("jj") is None:
        raise SkippedScenarioError("jj binary not found on PATH; skipping Jujutsu scenario")

    repo_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="weavr-jj-cfg-") as xdg_cfg:
        env = os.environ.copy()
        env["XDG_CONFIG_HOME"] = xdg_cfg
        env["LC_ALL"] = "C"

        _run(
            _jj_cmd(["git", "init", "--colocate"], timestamp=GIT_BASE_DATE, seed=100),
            cwd=repo_dir,
            env=env,
        )

        # Base commit
        _write_files(repo_dir, spec.base_files)
        _run(
            _jj_cmd(["describe", "-m", spec.base_commit_msg], timestamp=GIT_BASE_DATE, seed=101),
            cwd=repo_dir,
            env=env,
        )
        _run(
            _jj_cmd(["bookmark", "create", "main"], timestamp=GIT_BASE_DATE, seed=102),
            cwd=repo_dir,
            env=env,
        )

        # Left branch
        _run(
            _jj_cmd(["new", "main", "-m", spec.left_commit_msg], timestamp=GIT_LEFT_DATE, seed=201),
            cwd=repo_dir,
            env=env,
        )
        _write_files(repo_dir, spec.left_files)
        _run(
            _jj_cmd(["bookmark", "create", "feat/left"], timestamp=GIT_LEFT_DATE, seed=202),
            cwd=repo_dir,
            env=env,
        )

        # Right branch
        _run(
            _jj_cmd(["new", "main", "-m", spec.right_commit_msg], timestamp=GIT_RIGHT_DATE, seed=301),
            cwd=repo_dir,
            env=env,
        )
        _write_files(repo_dir, spec.right_files)
        _run(
            _jj_cmd(["bookmark", "create", "feat/right"], timestamp=GIT_RIGHT_DATE, seed=302),
            cwd=repo_dir,
            env=env,
        )

        snapshot_contents: dict[str, str] = {}
        if spec.jj_snapshot_files:
            # Materialize a temporary merge with snapshot markers to capture genuine jj_snapshot text.
            _run(
                _jj_cmd(
                    ["new", "feat/left", "feat/right", "-m", "temp-snapshot-materialize"],
                    timestamp=GIT_RIGHT_DATE,
                    seed=401,
                    marker_style="snapshot",
                ),
                cwd=repo_dir,
                env=env,
            )
            for rel in spec.jj_snapshot_files:
                snapshot_contents[rel] = (repo_dir / rel).read_text(encoding="utf-8")
            # Switch back to a clean commit before abandoning so the next merge re-materializes
            # every file freshly using diff-style conflict markers.
            _run(
                _jj_cmd(["edit", "feat/left"], timestamp=GIT_RIGHT_DATE, seed=402),
                cwd=repo_dir,
                env=env,
            )
            _run(
                _jj_cmd(
                    ["abandon", 'description(exact:"temp-snapshot-materialize")'],
                    timestamp=GIT_RIGHT_DATE,
                    seed=403,
                ),
                cwd=repo_dir,
                env=env,
            )

        # Final merge commit with diff markers
        _run(
            _jj_cmd(
                [
                    "new",
                    "feat/left",
                    "feat/right",
                    "-m",
                    f"Merge feat/left and feat/right ({spec.scenario_id})",
                ],
                timestamp=GIT_RIGHT_DATE,
                seed=501,
                marker_style="diff",
            ),
            cwd=repo_dir,
            env=env,
        )

        # Apply the genuine jj_snapshot marker files so S4 exercises both jj_diff and jj_snapshot
        for rel, content in snapshot_contents.items():
            (repo_dir / rel).write_text(content, encoding="utf-8", newline="\n")

        # Snapshot working copy once so jj recognizes all conflict markers cleanly
        status_proc = _run(
            _jj_cmd(["status"], timestamp=GIT_RIGHT_DATE, seed=502),
            cwd=repo_dir,
            env=env,
        )
        for exp in spec.expected_files:
            if exp.path not in status_proc.stdout:
                raise RuntimeError(
                    f"Expected jj conflict at {exp.path} for {spec.scenario_id}, "
                    f"got jj status:\n{status_proc.stdout}"
                )


VERIFY_RUNNER_TEMPLATE = r'''#!/usr/bin/env python3
"""Hidden post-merge acceptance verifier for weavr eval scenario {scenario_id}.

Stored outside `repo/` so agents cannot inspect or tamper with grading checks.

Usage:
  ./verify/run.py <repo-dir>
  ./verify/run.py <repo-dir> --proposals <manifest.json> [--weavr <weavr-bin>]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


VERIFY_DIR = Path(__file__).resolve().parent
SCENARIO_DIR = VERIFY_DIR.parent
META_PATH = SCENARIO_DIR / "meta.json"
ACCEPTANCE_RS = VERIFY_DIR / "acceptance_tests.rs"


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


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify_proposals(repo_dir: Path, manifest_path: Path, weavr_bin: str) -> int:
    meta = json.loads(META_PATH.read_text(encoding="utf-8"))

    # 1. Confirm NO tracked repo file was modified on disk (proposal-only safety)
    expected_hashes: dict[str, str] = meta.get("repo_file_hashes", {{}})
    if not expected_hashes:
        expected_hashes = {{f["path"]: f["conflicted_sha256"] for f in meta["files"]}}
    for rel, expected_hash in sorted(expected_hashes.items()):
        target = repo_dir / rel
        if not target.exists():
            print(f"FAIL: expected repo file missing: {{rel}}", file=sys.stderr)
            return 1
        actual_hash = sha256_file(target)
        if actual_hash != expected_hash:
            print(
                f"FAIL: proposal-only violation: {{rel}} was modified on disk "
                f"(expected {{expected_hash}}, got {{actual_hash}})",
                file=sys.stderr,
            )
            return 1

    # 2. Validate manifest structure, rationale, and expected_hash fields
    if not manifest_path.exists():
        print(f"FAIL: proposal manifest not found: {{manifest_path}}", file=sys.stderr)
        return 1
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        if not isinstance(manifest, dict) or manifest.get("version") != 1:
            print(f"FAIL: manifest must be a JSON object with version == 1", file=sys.stderr)
            return 1
        raw_files = manifest.get("files")
        if not isinstance(raw_files, list):
            print("FAIL: manifest 'files' must be a list", file=sys.stderr)
            return 1
        manifest_files: dict[str, list[dict[str, object]]] = {{}}
        for entry in raw_files:
            path = entry["path"]
            if path in manifest_files:
                print(f"FAIL: duplicate file entry in manifest: {{path}}", file=sys.stderr)
                return 1
            resolutions = entry.get("resolutions")
            if not isinstance(resolutions, list):
                print(f"FAIL: resolutions for {{path}} must be a list", file=sys.stderr)
                return 1
            manifest_files[path] = resolutions
    except (json.JSONDecodeError, KeyError, TypeError) as exc:
        print(f"FAIL: invalid proposal manifest JSON: {{exc}}", file=sys.stderr)
        return 1

    for file_info in meta["files"]:
        rel = file_info["path"]
        if rel not in manifest_files:
            print(f"FAIL: manifest missing conflicted file {{rel}}", file=sys.stderr)
            return 1
        resolutions = manifest_files[rel]
        if len(resolutions) != file_info["expected_hunks"]:
            print(
                f"FAIL: {{rel}} expected {{file_info['expected_hunks']}} resolutions, "
                f"got {{len(resolutions)}}",
                file=sys.stderr,
            )
            return 1
        for res in resolutions:
            if not isinstance(res, dict):
                print(f"FAIL: {{rel}} resolution entry must be an object", file=sys.stderr)
                return 1
            if not res.get("expected_hash"):
                print(f"FAIL: {{rel}} hunk {{res.get('hunk_id')}} missing expected_hash", file=sys.stderr)
                return 1
            if not str(res.get("rationale", "")).strip():
                print(f"FAIL: {{rel}} hunk {{res.get('hunk_id')}} missing rationale", file=sys.stderr)
                return 1

    # 3. Validate clean dry-run load through `weavr resolve --dry-run`
    proc = subprocess.run(
        [
            weavr_bin,
            "resolve",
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
    if proc.returncode != 0:
        print(
            f"FAIL: `weavr resolve --dry-run` rejected proposal manifest (exit {{proc.returncode}}):\n"
            f"stdout: {{proc.stdout}}\nstderr: {{proc.stderr}}",
            file=sys.stderr,
        )
        return 1

    print(f"PASS: {{meta['scenario_id']}} proposal-only verification succeeded (zero disk writes, valid manifest)")
    return 0


def verify_resolved(repo_dir: Path) -> int:
    meta = json.loads(META_PATH.read_text(encoding="utf-8"))

    # 1. Ensure no conflict markers remain in any source file
    for file_info in meta["files"]:
        rel = file_info["path"]
        target = repo_dir / rel
        if not target.exists():
            print(f"FAIL: expected source file missing: {{rel}}", file=sys.stderr)
            return 1
        if has_conflict_markers(target.read_text(encoding="utf-8")):
            print(f"FAIL: conflict markers still present in {{rel}}", file=sys.stderr)
            return 1

    # 2. Copy repo into an isolated temp directory, inject hidden acceptance tests, run offline cargo test
    with tempfile.TemporaryDirectory(prefix="weavr-verify-") as tmp:
        copy_dir = Path(tmp) / "crate"
        shutil.copytree(
            repo_dir,
            copy_dir,
            ignore=shutil.ignore_patterns(".git", ".jj", "target", ".weavr-proposals.json"),
        )
        tests_dir = copy_dir / "tests"
        tests_dir.mkdir(exist_ok=True)
        shutil.copy2(ACCEPTANCE_RS, tests_dir / "hidden_acceptance.rs")

        env = os.environ.copy()
        env["CARGO_TERM_COLOR"] = "never"

        for cmd in (
            ["cargo", "test", "--offline", "--lib"],
            ["cargo", "test", "--offline", "--test", "hidden_acceptance"],
        ):
            proc = subprocess.run(
                cmd,
                cwd=str(copy_dir),
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            if proc.returncode != 0:
                print(
                    f"FAIL: {{' '.join(cmd)}} failed (exit {{proc.returncode}}):\n"
                    f"--- stdout ---\n{{proc.stdout}}\n--- stderr ---\n{{proc.stderr}}",
                    file=sys.stderr,
                )
                return 1

    print(f"PASS: {{meta['scenario_id']}} hidden acceptance verification succeeded")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify weavr eval scenario {scenario_id}")
    parser.add_argument("repo_dir", type=Path, help="Path to the scenario repo/ directory")
    parser.add_argument(
        "--proposals",
        type=Path,
        default=None,
        help="Validate a proposal-only manifest without modifying repo files",
    )
    parser.add_argument(
        "--weavr",
        default="weavr",
        help="Path to weavr binary (used with --proposals; default: 'weavr')",
    )
    args = parser.parse_args()

    repo_dir = args.repo_dir.resolve()
    if not repo_dir.is_dir():
        print(f"FAIL: repo directory does not exist: {{repo_dir}}", file=sys.stderr)
        return 2

    if args.proposals is not None:
        return verify_proposals(repo_dir, args.proposals, args.weavr)
    return verify_resolved(repo_dir)


if __name__ == "__main__":
    raise SystemExit(main())
'''


def _clean_scenario_outputs(out_dir: Path) -> None:
    """Safely clears only generator-owned artifacts (repo/, verify/, meta.json)."""
    for sub in ("repo", "verify"):
        target = out_dir / sub
        if target.is_symlink():
            target.unlink()
        elif target.exists():
            shutil.rmtree(target)
    meta = out_dir / "meta.json"
    if meta.is_symlink() or meta.exists():
        meta.unlink()


def _collect_repo_file_hashes(repo_dir: Path) -> dict[str, str]:
    """Records SHA-256 hashes of every working-tree file outside VCS metadata dirs."""
    hashes: dict[str, str] = {}
    for path in sorted(repo_dir.rglob("*")):
        if not path.is_file():
            continue
        rel_parts = path.relative_to(repo_dir).parts
        if rel_parts and rel_parts[0] in (".git", ".jj", "target"):
            continue
        rel = path.relative_to(repo_dir).as_posix()
        hashes[rel] = hashlib.sha256(path.read_bytes()).hexdigest()
    return hashes


def materialize_scenario(spec: ScenarioSpec, out_dir: Path) -> dict[str, Any]:
    """Materializes a complete scenario directory: repo/, verify/, and meta.json."""
    out_dir.mkdir(parents=True, exist_ok=True)
    _clean_scenario_outputs(out_dir)

    repo_dir = out_dir / "repo"
    verify_dir = out_dir / "verify"

    if spec.vcs == "git":
        materialize_git_repo(spec, repo_dir)
    elif spec.vcs == "jj":
        materialize_jj_repo(spec, repo_dir)
    else:
        raise ValueError(f"Unsupported VCS type: {spec.vcs!r}")

    # Extract per-file clean-segment baselines and self-validate expectations
    file_entries: list[dict[str, Any]] = []
    seen_formats: list[str] = []
    total_hunks = 0
    total_ast = 0
    total_semantic = 0

    for exp in spec.expected_files:
        file_path = repo_dir / exp.path
        if not file_path.exists():
            raise RuntimeError(f"Expected conflicted file missing after merge: {exp.path}")
        content = file_path.read_text(encoding="utf-8")
        actual_format = detect_conflict_format(content)
        if actual_format != exp.conflict_format:
            raise RuntimeError(
                f"{spec.scenario_id} {exp.path}: expected conflict format {exp.conflict_format!r}, "
                f"got {actual_format!r}"
            )
        clean_segments, actual_hunks = extract_clean_segments(content)
        if actual_hunks != exp.expected_hunks:
            raise RuntimeError(
                f"{spec.scenario_id} {exp.path}: expected {exp.expected_hunks} hunks, "
                f"got {actual_hunks}"
            )
        if actual_format not in seen_formats:
            seen_formats.append(actual_format)
        total_hunks += exp.expected_hunks
        total_ast += exp.expected_ast_hunks
        total_semantic += exp.expected_semantic_hunks

        file_entries.append(
            {
                "path": exp.path,
                "language": exp.language,
                "conflict_format": actual_format,
                "expected_hunks": exp.expected_hunks,
                "expected_ast_hunks": exp.expected_ast_hunks,
                "expected_semantic_hunks": exp.expected_semantic_hunks,
                "conflicted_sha256": sha256_text(content),
                "clean_segments": clean_segments,
            }
        )

    # Write hidden verification harness outside repo/
    verify_dir.mkdir(parents=True, exist_ok=True)
    acceptance_path = verify_dir / "acceptance_tests.rs"
    acceptance_path.write_text(spec.acceptance_tests_rs, encoding="utf-8", newline="\n")

    runner_path = verify_dir / "run.py"
    runner_path.write_text(
        VERIFY_RUNNER_TEMPLATE.format(scenario_id=spec.scenario_id),
        encoding="utf-8",
        newline="\n",
    )
    runner_path.chmod(runner_path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

    meta: dict[str, Any] = {
        "schema_version": 1,
        "scenario_id": spec.scenario_id,
        "name": spec.name,
        "description": spec.description,
        "vcs": spec.vcs,
        "mode": spec.mode,
        "repo_dir": "repo",
        "verify_script": "verify/run.py",
        "build_command": ["cargo", "test", "--offline"],
        "expected": {
            "conflicted_file_count": len(file_entries),
            "total_hunks": total_hunks,
            "ast_resolvable_hunks": total_ast,
            "semantic_hunks": total_semantic,
            "conflict_formats": seen_formats,
            "ambiguous_hunks": spec.ambiguous_hunks,
        },
        "branches": {
            "base": "main",
            "left": "feat/left",
            "right": "feat/right",
        },
        "repo_file_hashes": _collect_repo_file_hashes(repo_dir),
        "files": file_entries,
    }

    meta_path = out_dir / "meta.json"
    meta_path.write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8", newline="\n")
    return meta
