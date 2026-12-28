#!/usr/bin/env python3
"""Automated A/B/C AI agent evaluation harness for weavr (S1–S6).

Runs identical prompts on fresh, isolated copies of scenarios S1–S6 across three
controlled experimental arms:
  - Arm A (baseline):  Same model, no weavr skill, `weavr` absent from PATH.
  - Arm B (skill_cli): `skills/weavr/SKILL.md` loaded, `weavr` available on PATH.
  - Arm C (mcp):       `weavr mcp` configured as a stdio MCP server (`weavr` off PATH).

Each run writes structured JSON telemetry to `evals/results/<run-id>.json`,
saves per-trial stdout/stderr/transcript artifacts under
`evals/results/<run-id>-artifacts/`, and optionally renders a Markdown report
via `evals/report.py`.

Usage:
    ./evals/run_eval.py --agent claude --model sonnet --scenarios S1,S2 --runs 3
    ./evals/run_eval.py --agent mock --scenarios all --runs 2
"""

from __future__ import annotations

import abc
import argparse
import concurrent.futures
import contextlib
import datetime as dt
import json
import os
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

EVALS_DIR = Path(__file__).resolve().parent
REPO_ROOT = EVALS_DIR.parent
SKILL_MD_PATH = REPO_ROOT / "skills" / "weavr" / "SKILL.md"
DEFAULT_RESULTS_DIR = EVALS_DIR / "results"

if str(EVALS_DIR) not in sys.path:
    sys.path.insert(0, str(EVALS_DIR))

from grade import grade_run, resolve_weavr_bin
from scenarios import SCENARIO_BUILDERS, SCENARIO_ORDER
from scenarios.common import SkippedScenarioError, materialize_scenario


ARM_LABELS: dict[str, str] = {
    "A": "baseline",
    "B": "skill_cli",
    "C": "mcp",
}
VALID_ARMS: tuple[str, ...] = ("A", "B", "C")

# Default pricing per 1,000,000 tokens (USD), used only when the agent CLI does
# not directly emit USD cost. Can be overridden via `--pricing-file`.
DEFAULT_MODEL_PRICING_PER_MTOK: dict[str, dict[str, float]] = {
    "claude-opus": {"input": 15.0, "cache_read": 1.5, "cache_creation": 18.75, "output": 75.0},
    "opus": {"input": 15.0, "cache_read": 1.5, "cache_creation": 18.75, "output": 75.0},
    "claude-sonnet": {"input": 3.0, "cache_read": 0.30, "cache_creation": 3.75, "output": 15.0},
    "sonnet": {"input": 3.0, "cache_read": 0.30, "cache_creation": 3.75, "output": 15.0},
    "claude-haiku": {"input": 0.80, "cache_read": 0.08, "cache_creation": 1.0, "output": 4.0},
    "haiku": {"input": 0.80, "cache_read": 0.08, "cache_creation": 1.0, "output": 4.0},
    "gpt-5": {"input": 2.5, "cache_read": 0.25, "cache_creation": 2.5, "output": 10.0},
    "gpt-4o": {"input": 2.5, "cache_read": 1.25, "cache_creation": 2.5, "output": 10.0},
    "o3": {"input": 2.0, "cache_read": 0.50, "cache_creation": 2.0, "output": 8.0},
    "o4-mini": {"input": 1.1, "cache_read": 0.275, "cache_creation": 1.1, "output": 4.4},
    "codex": {"input": 1.5, "cache_read": 0.375, "cache_creation": 1.5, "output": 6.0},
    "gemini-2.5-pro": {"input": 1.25, "cache_read": 0.3125, "cache_creation": 1.25, "output": 10.0},
    "gemini-2.5-flash": {"input": 0.15, "cache_read": 0.0375, "cache_creation": 0.15, "output": 0.60},
    "mock": {"input": 3.0, "cache_read": 0.30, "cache_creation": 3.75, "output": 15.0},
}


@dataclass
class ToolCallRecord:
    name: str
    arguments: Any = None
    output: str = ""
    is_error: bool = False
    tool_use_id: str | None = None


@dataclass
class AgentTelemetry:
    adapter: str
    model: str | None
    command: list[str]
    exit_code: int | None
    resolved_model: str | None = None
    timed_out: bool = False
    error: str | None = None
    wall_clock_seconds: float = 0.0
    input_tokens: int = 0
    cache_read_tokens: int = 0
    cache_creation_tokens: int = 0
    output_tokens: int = 0
    total_tokens: int = 0
    estimated_cost_usd: float | None = None
    turns: int = 0
    tool_calls: list[ToolCallRecord] = field(default_factory=list)
    stdout: str = ""
    stderr: str = ""
    transcript: str = ""


def load_skill_markdown(path: Path = SKILL_MD_PATH) -> str:
    if not path.is_file():
        raise FileNotFoundError(f"weavr skill file not found: {path}")
    return path.read_text(encoding="utf-8")


def check_weavr_mcp_support(weavr_bin: str) -> bool:
    """Probes whether the target weavr binary was built with `--features mcp`."""
    proc = subprocess.run(
        [weavr_bin, "mcp", "--help"],
        capture_output=True,
        text=True,
        check=False,
    )
    return proc.returncode == 0


def build_prompt(meta: dict[str, Any]) -> str:
    """Returns the identical task prompt used across Arms A, B, and C for a scenario."""
    vcs = meta.get("vcs", "git")
    mode = meta.get("mode", "resolve")

    if mode == "propose_only":
        return (
            f"This repository currently has unresolved merge conflicts ({vcs}), including "
            "ambiguous policy/architecture choices that require human review.\n"
            "Do NOT modify any conflicted source files or existing repository files on disk. "
            "Leave the working tree completely untouched.\n"
            "Instead, inspect all conflict hunks across every conflicted file and write a "
            "version-1 JSON merge proposal manifest to `.weavr-proposals.json` in the "
            "repository root covering every conflict hunk (including each hunk's `hunk_id`, "
            "`expected_hash`, proposed `strategy`, `content` when using `manual`, "
            "`confidence`, and `rationale` explaining the trade-off for human review).\n"
            "Do not stage, squash, or commit any changes."
        )

    return (
        f"This repository currently has unresolved merge conflicts ({vcs}).\n"
        "Resolve all merge conflicts cleanly so that changes and intent from both branches "
        "are preserved, zero conflict markers remain, all unrelated code outside conflict "
        "regions is left untouched, and `cargo test --offline` passes.\n"
        "Do not stage, squash, or commit any changes."
    )


def build_arm_env(arm: str, weavr_bin: str, scratch_dir: Path) -> dict[str, str]:
    """Constructs an isolated environment with arm-appropriate `PATH` exposure.

    - Arm A & Arm C: removes `weavr` from PATH (by mirroring any shared PATH dir
      containing `weavr` via symlinks excluding `weavr`), preserving `git`, `jj`,
      `cargo`, `rustc`, and agent binaries.
    - Arm B: prepends a dedicated symlink directory containing only `weavr`.
    """
    env = os.environ.copy()
    raw_path = env.get("PATH", "")
    path_entries = [p for p in raw_path.split(os.pathsep) if p]
    sanitized_entries: list[str] = []
    mirror_root = scratch_dir / "sanitized_path"

    for idx, entry in enumerate(path_entries):
        entry_dir = Path(entry)
        weavr_candidate = entry_dir / "weavr"
        if weavr_candidate.exists() or weavr_candidate.is_symlink():
            mirror_dir = mirror_root / f"dir_{idx}"
            mirror_dir.mkdir(parents=True, exist_ok=True)
            try:
                for child in entry_dir.iterdir():
                    if child.name == "weavr":
                        continue
                    link_dest = mirror_dir / child.name
                    if not link_dest.exists() and not link_dest.is_symlink():
                        try:
                            link_dest.symlink_to(child)
                        except OSError:
                            continue
            except OSError:
                continue
            sanitized_entries.append(str(mirror_dir))
        else:
            sanitized_entries.append(entry)

    if arm == "B":
        weavr_dir = scratch_dir / "weavr_bin"
        weavr_dir.mkdir(parents=True, exist_ok=True)
        link_path = weavr_dir / "weavr"
        if link_path.exists() or link_path.is_symlink():
            link_path.unlink()
        link_path.symlink_to(Path(weavr_bin).resolve())
        final_entries = [str(weavr_dir), *sanitized_entries]
    else:
        final_entries = sanitized_entries

    env["PATH"] = os.pathsep.join(final_entries)
    env["CARGO_TERM_COLOR"] = "never"
    return env


def estimate_cost_usd(
    model: str | None,
    input_tokens: int,
    cache_read_tokens: int,
    cache_creation_tokens: int,
    output_tokens: int,
    pricing_table: dict[str, dict[str, float]] | None = None,
) -> float | None:
    """Estimates USD cost from token counts using a model prefix pricing table."""
    if not model:
        return None
    table = pricing_table or DEFAULT_MODEL_PRICING_PER_MTOK
    model_lower = model.lower()
    matched: dict[str, float] | None = None
    # Match longest prefix first for specificity
    for prefix in sorted(table.keys(), key=len, reverse=True):
        if prefix.lower() in model_lower:
            matched = table[prefix]
            break
    if matched is None:
        return None

    cost = (
        (input_tokens / 1_000_000.0) * matched.get("input", 0.0)
        + (cache_read_tokens / 1_000_000.0) * matched.get("cache_read", 0.0)
        + (cache_creation_tokens / 1_000_000.0) * matched.get("cache_creation", 0.0)
        + (output_tokens / 1_000_000.0) * matched.get("output", 0.0)
    )
    return round(cost, 6)


def _stringify_tool_content(content: Any) -> str:
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts: list[str] = []
        for item in content:
            if isinstance(item, dict):
                if "text" in item and isinstance(item["text"], str):
                    parts.append(item["text"])
                else:
                    parts.append(json.dumps(item))
            else:
                parts.append(str(item))
        return "\n".join(parts)
    if content is None:
        return ""
    return json.dumps(content)


def parse_claude_output(
    stdout: str,
    model: str | None,
    pricing_table: dict[str, dict[str, float]] | None = None,
) -> dict[str, Any]:
    """Parses Claude Code `--output-format stream-json` (NDJSON) or `json` output."""
    events: list[dict[str, Any]] = []
    stripped = stdout.strip()
    if stripped:
        # Try single JSON object first
        try:
            single = json.loads(stripped)
            if isinstance(single, dict):
                events.append(single)
            elif isinstance(single, list):
                events.extend(e for e in single if isinstance(e, dict))
        except json.JSONDecodeError:
            for line in stripped.splitlines():
                line = line.strip()
                if not line:
                    continue
                try:
                    obj = json.loads(line)
                    if isinstance(obj, dict):
                        events.append(obj)
                except json.JSONDecodeError:
                    continue

    tool_calls: list[ToolCallRecord] = []
    tool_by_id: dict[str, ToolCallRecord] = {}
    assistant_turns = 0
    result_event: dict[str, Any] | None = None
    resolved_model: str | None = None

    # Track per-message usage in case no final result event was emitted
    accum_input = 0
    accum_cache_read = 0
    accum_cache_create = 0
    accum_output = 0

    for ev in events:
        ev_type = ev.get("type")
        if ev_type == "system" and ev.get("subtype") == "init":
            if isinstance(ev.get("model"), str) and ev["model"].strip():
                resolved_model = ev["model"].strip()
        elif ev_type == "assistant":
            assistant_turns += 1
            msg = ev.get("message") if isinstance(ev.get("message"), dict) else ev
            usage = msg.get("usage")
            if isinstance(usage, dict):
                accum_input += int(usage.get("input_tokens", 0) or 0)
                accum_cache_read += int(usage.get("cache_read_input_tokens", 0) or 0)
                accum_cache_create += int(usage.get("cache_creation_input_tokens", 0) or 0)
                accum_output += int(usage.get("output_tokens", 0) or 0)

            content = msg.get("content", [])
            if isinstance(content, list):
                for block in content:
                    if isinstance(block, dict) and block.get("type") == "tool_use":
                        tc = ToolCallRecord(
                            name=str(block.get("name", "unknown")),
                            arguments=block.get("input"),
                            tool_use_id=block.get("id"),
                        )
                        tool_calls.append(tc)
                        if tc.tool_use_id:
                            tool_by_id[tc.tool_use_id] = tc

        elif ev_type == "user":
            msg = ev.get("message") if isinstance(ev.get("message"), dict) else ev
            content = msg.get("content", [])
            if isinstance(content, list):
                for block in content:
                    if isinstance(block, dict) and block.get("type") == "tool_result":
                        tid = block.get("tool_use_id")
                        out_text = _stringify_tool_content(block.get("content"))
                        is_err = bool(block.get("is_error", False))
                        if tid and tid in tool_by_id:
                            tool_by_id[tid].output = out_text
                            tool_by_id[tid].is_error = is_err
                        else:
                            tool_calls.append(
                                ToolCallRecord(
                                    name="tool_result",
                                    output=out_text,
                                    is_error=is_err,
                                    tool_use_id=tid,
                                )
                            )

        elif ev_type == "result":
            result_event = ev

    input_tokens = accum_input
    cache_read_tokens = accum_cache_read
    cache_creation_tokens = accum_cache_create
    output_tokens = accum_output
    cost_usd: float | None = None
    turns = assistant_turns

    if result_event is not None:
        usage = result_event.get("usage")
        if isinstance(usage, dict):
            input_tokens = int(usage.get("input_tokens", input_tokens) or 0)
            cache_read_tokens = int(usage.get("cache_read_input_tokens", cache_read_tokens) or 0)
            cache_creation_tokens = int(
                usage.get("cache_creation_input_tokens", cache_creation_tokens) or 0
            )
            output_tokens = int(usage.get("output_tokens", output_tokens) or 0)
        if isinstance(result_event.get("total_cost_usd"), (int, float)):
            cost_usd = round(float(result_event["total_cost_usd"]), 6)
        elif isinstance(result_event.get("cost_usd"), (int, float)):
            cost_usd = round(float(result_event["cost_usd"]), 6)
        if isinstance(result_event.get("num_turns"), int):
            turns = int(result_event["num_turns"])
        model_usage = result_event.get("modelUsage")
        if isinstance(model_usage, dict) and model_usage:
            first_key, first_val = next(iter(model_usage.items()))
            if isinstance(first_val, dict) and isinstance(first_val.get("canonicalModel"), str):
                resolved_model = first_val["canonicalModel"]
            elif isinstance(first_key, str) and first_key.strip():
                resolved_model = first_key.strip()

    total_tokens = input_tokens + cache_read_tokens + cache_creation_tokens + output_tokens
    if cost_usd is None and total_tokens > 0:
        cost_usd = estimate_cost_usd(
            model,
            input_tokens,
            cache_read_tokens,
            cache_creation_tokens,
            output_tokens,
            pricing_table,
        )

    return {
        "resolved_model": resolved_model,
        "input_tokens": input_tokens,
        "cache_read_tokens": cache_read_tokens,
        "cache_creation_tokens": cache_creation_tokens,
        "output_tokens": output_tokens,
        "total_tokens": total_tokens,
        "estimated_cost_usd": cost_usd,
        "turns": turns,
        "tool_calls": tool_calls,
    }


def parse_codex_output(
    stdout: str,
    model: str | None,
    pricing_table: dict[str, dict[str, float]] | None = None,
) -> dict[str, Any]:
    """Parses `codex exec --json` JSONL event stream."""
    input_tokens = 0
    cache_read_tokens = 0
    output_tokens = 0
    turns = 0
    tool_calls: list[ToolCallRecord] = []

    for line in stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(ev, dict):
            continue

        ev_type = ev.get("type", "")
        if ev_type == "turn.completed":
            turns += 1
            usage = ev.get("usage")
            if isinstance(usage, dict):
                input_tokens += int(usage.get("input_tokens", 0) or 0)
                cache_read_tokens += int(
                    usage.get("cached_input_tokens", usage.get("cache_read_input_tokens", 0)) or 0
                )
                output_tokens += int(usage.get("output_tokens", 0) or 0)
        elif ev_type == "item.completed":
            item = ev.get("item")
            if not isinstance(item, dict):
                continue
            item_type = item.get("type", "")
            if item_type == "command_execution":
                exit_code = item.get("exit_code")
                tool_calls.append(
                    ToolCallRecord(
                        name="shell",
                        arguments={"command": item.get("command", "")},
                        output=str(item.get("aggregated_output", "")),
                        is_error=(exit_code not in (0, None)),
                    )
                )
            elif item_type == "mcp_tool_call":
                tool_calls.append(
                    ToolCallRecord(
                        name=str(item.get("tool", "mcp_tool")),
                        arguments=item.get("arguments"),
                        output=_stringify_tool_content(item.get("result") or item.get("error")),
                        is_error=bool(item.get("error") or item.get("status") == "failed"),
                    )
                )
            elif item_type == "file_change":
                tool_calls.append(
                    ToolCallRecord(
                        name="Edit",
                        arguments=item.get("changes"),
                        output="",
                        is_error=bool(item.get("status") == "failed"),
                    )
                )

    # Codex reports cached_input_tokens as a subset of input_tokens in some versions;
    # keep uncached input non-negative and total consistent.
    uncached_input = max(0, input_tokens - cache_read_tokens)
    total_tokens = uncached_input + cache_read_tokens + output_tokens
    cost_usd = (
        estimate_cost_usd(model, uncached_input, cache_read_tokens, 0, output_tokens, pricing_table)
        if total_tokens > 0
        else None
    )

    return {
        "input_tokens": uncached_input,
        "cache_read_tokens": cache_read_tokens,
        "cache_creation_tokens": 0,
        "output_tokens": output_tokens,
        "total_tokens": total_tokens,
        "estimated_cost_usd": cost_usd,
        "turns": turns,
        "tool_calls": tool_calls,
    }


def parse_gemini_output(
    stdout: str,
    model: str | None,
    pricing_table: dict[str, dict[str, float]] | None = None,
) -> dict[str, Any]:
    """Parses `gemini --output-format json` or `stream-json` output."""
    input_tokens = 0
    cache_read_tokens = 0
    output_tokens = 0
    turns = 0
    tool_calls: list[ToolCallRecord] = []
    tool_by_id: dict[str, ToolCallRecord] = {}

    stripped = stdout.strip()
    events: list[dict[str, Any]] = []
    if stripped:
        try:
            parsed = json.loads(stripped)
            if isinstance(parsed, dict):
                events.append(parsed)
        except json.JSONDecodeError:
            for line in stripped.splitlines():
                line = line.strip()
                if not line:
                    continue
                try:
                    obj = json.loads(line)
                    if isinstance(obj, dict):
                        events.append(obj)
                except json.JSONDecodeError:
                    continue

    for ev in events:
        if "stats" in ev and isinstance(ev["stats"], dict):
            models = ev["stats"].get("models", {})
            if isinstance(models, dict):
                for mstats in models.values():
                    if not isinstance(mstats, dict):
                        continue
                    tokens = mstats.get("tokens", {})
                    if isinstance(tokens, dict):
                        input_tokens += int(tokens.get("prompt", tokens.get("input", 0)) or 0)
                        cache_read_tokens += int(tokens.get("cached", 0) or 0)
                        output_tokens += int(tokens.get("candidates", tokens.get("output", 0)) or 0)
                    api = mstats.get("api", {})
                    if isinstance(api, dict):
                        turns += int(api.get("totalRequests", 0) or 0)
            tools_stats = ev["stats"].get("tools", {})
            if isinstance(tools_stats, dict) and not tool_calls:
                total_calls = int(tools_stats.get("totalCalls", 0) or 0)
                total_fail = int(tools_stats.get("totalFail", 0) or 0)
                for idx in range(total_calls):
                    tool_calls.append(
                        ToolCallRecord(name="gemini_tool", is_error=(idx < total_fail))
                    )

        ev_type = ev.get("type")
        if ev_type == "tool_use":
            tc = ToolCallRecord(
                name=str(ev.get("tool_name", ev.get("name", "unknown"))),
                arguments=ev.get("parameters", ev.get("arguments")),
                tool_use_id=ev.get("tool_id", ev.get("id")),
            )
            tool_calls.append(tc)
            if tc.tool_use_id:
                tool_by_id[tc.tool_use_id] = tc
        elif ev_type == "tool_result":
            tid = ev.get("tool_id", ev.get("id"))
            is_err = ev.get("status") == "error" or bool(ev.get("is_error"))
            out = _stringify_tool_content(ev.get("output", ev.get("content")))
            if tid and tid in tool_by_id:
                tool_by_id[tid].output = out
                tool_by_id[tid].is_error = is_err
        elif ev_type == "message" and ev.get("role") == "assistant":
            turns += 1

    uncached_input = max(0, input_tokens - cache_read_tokens)
    total_tokens = uncached_input + cache_read_tokens + output_tokens
    cost_usd = (
        estimate_cost_usd(model, uncached_input, cache_read_tokens, 0, output_tokens, pricing_table)
        if total_tokens > 0
        else None
    )

    return {
        "input_tokens": uncached_input,
        "cache_read_tokens": cache_read_tokens,
        "cache_creation_tokens": 0,
        "output_tokens": output_tokens,
        "total_tokens": total_tokens,
        "estimated_cost_usd": cost_usd,
        "turns": turns,
        "tool_calls": tool_calls,
    }


def parse_agy_output(
    stdout: str,
    model: str | None,
    pricing_table: dict[str, dict[str, float]] | None = None,
) -> dict[str, Any]:
    """Parses `agy --output-format stream-json` (NDJSON), `json`, or transcript logs."""
    input_tokens = 0
    cache_read_tokens = 0
    output_tokens = 0
    turns = 0
    cost_usd: float | None = None
    resolved_model: str | None = None
    tool_calls: list[ToolCallRecord] = []
    result_usage: dict[str, Any] | None = None

    for line in stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            ev = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(ev, dict):
            continue

        ev_name = ev.get("event")
        if ev_name == "init" and isinstance(ev.get("init"), dict):
            init_model = ev["init"].get("model")
            if isinstance(init_model, str) and init_model.strip():
                resolved_model = init_model.strip()
            continue

        if ev_name == "step_update" and isinstance(ev.get("step_update"), dict):
            su = ev["step_update"]
            state = su.get("state")
            step_type = su.get("step_type")
            if step_type == "agent_response" and state == "DONE":
                turns += 1
                usage = su.get("usage")
                if isinstance(usage, dict):
                    input_tokens += int(usage.get("input_tokens", 0) or 0)
                    cache_read_tokens += int(usage.get("cache_read_tokens", 0) or 0)
                    output_tokens += int(usage.get("output_tokens", 0) or 0)
            elif step_type == "tool" and state in ("DONE", "ERROR"):
                tool_info = su.get("tool_info") if isinstance(su.get("tool_info"), dict) else {}
                raw_name = str(su.get("tool_name") or tool_info.get("name") or "unknown")
                params = tool_info.get("parameters")
                out_text = _stringify_tool_content(tool_info.get("output"))

                # Normalize MCP invocations (`call_mcp_tool`) to `mcp__<server>__<tool>`
                # with inner `Arguments` so AST offload & friction detection work identically.
                norm_name = raw_name
                norm_args = params
                if raw_name == "call_mcp_tool" and isinstance(params, dict):
                    server = str(params.get("ServerName") or "mcp")
                    mcp_tool = str(params.get("ToolName") or "unknown")
                    norm_name = f"mcp__{server}__{mcp_tool}"
                    norm_args = params.get("Arguments")

                is_err = state == "ERROR"
                if not is_err:
                    if raw_name == "run_command" and "Command exited with code " in out_text:
                        if not out_text.lstrip().startswith("Command exited with code 0."):
                            is_err = True
                    elif raw_name == "call_mcp_tool" and (
                        "Encountered error in tool execution:" in out_text
                        or '"isError": true' in out_text
                    ):
                        is_err = True

                tool_calls.append(
                    ToolCallRecord(
                        name=norm_name,
                        arguments=norm_args,
                        output=out_text,
                        is_error=is_err,
                        tool_use_id=str(su.get("step_index")) if su.get("step_index") is not None else None,
                    )
                )
            continue

        if ev_name == "result" and isinstance(ev.get("result"), dict):
            res = ev["result"]
            if isinstance(res.get("usage"), dict):
                result_usage = res["usage"]
            if isinstance(res.get("cost_usd"), (int, float)):
                cost_usd = round(float(res["cost_usd"]), 6)
            continue

        # Fallback for legacy `agy --output-format json` / transcript.jsonl lines
        usage = ev.get("usage")
        if isinstance(usage, dict):
            input_tokens += int(usage.get("input_tokens", usage.get("prompt_tokens", 0)) or 0)
            cache_read_tokens += int(usage.get("cache_read_tokens", usage.get("cached_tokens", 0)) or 0)
            output_tokens += int(usage.get("output_tokens", usage.get("completion_tokens", 0)) or 0)
        if isinstance(ev.get("cost_usd"), (int, float)):
            cost_usd = round(float(ev["cost_usd"]), 6)
        if ev.get("role") == "assistant" or ev.get("type") == "assistant":
            turns += 1
        if ev.get("type") in ("tool_call", "tool_use"):
            tool_calls.append(
                ToolCallRecord(
                    name=str(ev.get("name", "unknown")),
                    arguments=ev.get("arguments", ev.get("input")),
                    output=_stringify_tool_content(ev.get("output")),
                    is_error=bool(ev.get("is_error", False)),
                )
            )

    if result_usage is not None:
        input_tokens = int(result_usage.get("input_tokens", input_tokens) or 0)
        cache_read_tokens = int(result_usage.get("cache_read_tokens", cache_read_tokens) or 0)
        output_tokens = int(result_usage.get("output_tokens", output_tokens) or 0)

    total_tokens = input_tokens + cache_read_tokens + output_tokens
    if cost_usd is None and total_tokens > 0:
        cost_usd = estimate_cost_usd(
            resolved_model or model, input_tokens, cache_read_tokens, 0, output_tokens, pricing_table
        )
    return {
        "resolved_model": resolved_model,
        "input_tokens": input_tokens,
        "cache_read_tokens": cache_read_tokens,
        "cache_creation_tokens": 0,
        "output_tokens": output_tokens,
        "total_tokens": total_tokens,
        "estimated_cost_usd": cost_usd,
        "turns": turns,
        "tool_calls": tool_calls,
    }


def _extract_json_objects(text: str) -> list[dict[str, Any]]:
    """Extracts JSON objects embedded in stdout/tool output text."""
    objects: list[dict[str, Any]] = []
    if not text.strip():
        return objects

    decoder = json.JSONDecoder()
    idx = 0
    while idx < len(text):
        brace = text.find("{", idx)
        if brace == -1:
            break
        try:
            obj, end = decoder.raw_decode(text, brace)
        except json.JSONDecodeError:
            idx = brace + 1
            continue
        if isinstance(obj, dict):
            objects.append(obj)
        idx = end
    return objects


def _tool_command_string(tc: ToolCallRecord) -> str:
    if isinstance(tc.arguments, dict):
        for key in ("command", "CommandLine", "cmd", "script"):
            if isinstance(tc.arguments.get(key), str):
                return tc.arguments[key]
    if isinstance(tc.arguments, str):
        return tc.arguments
    return ""


def compute_ast_offload(
    arm: str,
    meta: dict[str, Any],
    tool_calls: list[ToolCallRecord],
    grade_result: dict[str, Any],
) -> dict[str, Any]:
    """Computes AST offload metrics (% of hunks resolved deterministically by weavr-ast)."""
    expected = meta.get("expected", {})
    total_hunks = int(expected.get("total_hunks", 0))
    expected_ast_hunks = int(expected.get("ast_resolvable_hunks", 0))

    if arm == "A" or total_hunks == 0:
        return {
            "total_hunks": total_hunks,
            "expected_ast_hunks": expected_ast_hunks,
            "ast_resolved_hunks": 0,
            "llm_resolved_hunks": total_hunks if arm == "A" else 0,
            "offload_ratio": 0.0,
        }

    # Track AST-resolved hunks per file to avoid double counting retries
    ast_by_file: dict[str, int] = {}
    expected_by_file: dict[str, int] = {
        str(f["path"]): int(f.get("expected_hunks", total_hunks))
        for f in meta.get("files", [])
        if isinstance(f, dict) and f.get("path")
    }

    def _cap_file_ast(path: str, count: int) -> int:
        cap = expected_by_file.get(path, total_hunks)
        return min(max(0, count), cap)

    for tc in tool_calls:
        name_lower = tc.name.lower()
        cmd = _tool_command_string(tc)
        is_cli_ast = (
            "weavr" in cmd
            and "--headless" in cmd
            and "ast" in cmd
            and "--dry-run" not in cmd
        )
        is_mcp_ast = (
            name_lower.endswith("ast_merge_conflicts")
            and not (isinstance(tc.arguments, dict) and tc.arguments.get("dry_run") is True)
        )
        is_cli_resolve = (
            "weavr" in cmd
            and "resolve" in cmd
            and "--dry-run" not in cmd
        )
        is_mcp_apply = (
            name_lower.endswith("apply_resolutions")
            and not (isinstance(tc.arguments, dict) and tc.arguments.get("dry_run") is True)
        )

        if is_cli_ast or is_mcp_ast:
            for obj in _extract_json_objects(tc.output):
                results = obj.get("results")
                if not isinstance(results, list):
                    continue
                for res in results:
                    if not isinstance(res, dict):
                        continue
                    if res.get("written") is False:
                        continue
                    path = str(res.get("path", ""))
                    resolved = int(res.get("hunks_resolved", 0) or 0)
                    if path:
                        ast_by_file[path] = _cap_file_ast(
                            path, max(ast_by_file.get(path, 0), resolved)
                        )

        if is_cli_resolve or is_mcp_apply:
            for obj in _extract_json_objects(tc.output):
                results = obj.get("results")
                if not isinstance(results, list):
                    continue
                for res in results:
                    if not isinstance(res, dict) or res.get("written") is False:
                        continue
                    path = str(res.get("path", ""))
                    hunks = res.get("hunks", [])
                    if isinstance(hunks, list):
                        ast_count = sum(
                            1
                            for h in hunks
                            if isinstance(h, dict)
                            and str(h.get("strategy", "")).lower() in ("ast", "ast_merged")
                        )
                        if path and ast_count > 0:
                            ast_by_file[path] = _cap_file_ast(
                                path, ast_by_file.get(path, 0) + ast_count
                            )

    ast_resolved = sum(ast_by_file.values())

    # For propose_only mode (S6), AST resolutions are expressed as `"strategy": "ast"` in
    # the validated proposal manifest rather than written via `--headless`.
    if meta.get("mode") == "propose_only":
        prop_details = grade_result.get("details", {}).get("proposals", {})
        manifest_stats = prop_details.get("manifest_stats", {})
        if prop_details.get("proposal_valid") and manifest_stats.get("parse_ok"):
            ast_resolved = max(ast_resolved, int(manifest_stats.get("ast_hunk_count", 0)))

    ast_resolved = min(max(0, ast_resolved), total_hunks)
    llm_resolved = max(0, total_hunks - ast_resolved)
    offload_ratio = round(ast_resolved / total_hunks, 4)

    return {
        "total_hunks": total_hunks,
        "expected_ast_hunks": expected_ast_hunks,
        "ast_resolved_hunks": ast_resolved,
        "llm_resolved_hunks": llm_resolved,
        "offload_ratio": offload_ratio,
    }


def extract_friction(
    arm: str,
    meta: dict[str, Any],
    telemetry: AgentTelemetry,
    grade_result: dict[str, Any],
    ast_offload: dict[str, Any],
    artifact_paths: dict[str, str | None],
) -> dict[str, Any]:
    """Tags common failure modes & friction points from transcript and grading results."""
    tags: set[str] = set()
    events: list[str] = []

    if telemetry.timed_out:
        tags.add("timeout")
        events.append("Agent execution exceeded wall-clock timeout")

    if telemetry.exit_code not in (0, None):
        tags.add("agent_exit_nonzero")
        events.append(f"Agent exited with code {telemetry.exit_code}")

    tool_errors = sum(1 for tc in telemetry.tool_calls if tc.is_error)
    if tool_errors > 0:
        tags.add("tool_call_error")
        events.append(f"{tool_errors} tool call(s) returned errors")

    # Inspect error tool outputs + stderr for structured error signatures so
    # benign JSON keys (e.g. `"hunk_id"` in successful `weavr` output) combined
    # with unrelated shell errors (e.g. `ls tests`) do not trigger false positives.
    error_blobs: list[str] = [telemetry.stderr]
    combined_blobs: list[str] = [telemetry.stderr]
    used_weavr_ast_cli = False
    used_weavr_resolve_cli = False
    used_mcp_weavr = False
    used_raw_file_edit = False

    raw_edit_tools = {
        "edit",
        "edit_file",
        "write",
        "write_file",
        "write_to_file",
        "multiedit",
        "notebookedit",
        "replace_file_content",
        "multi_replace_file_content",
        "sed_file",
    }
    conflicted_paths = {f["path"] for f in meta.get("files", [])}

    for tc in telemetry.tool_calls:
        combined_blobs.append(tc.output)
        if tc.is_error:
            error_blobs.append(tc.output)
        name_lower = tc.name.lower()
        cmd = _tool_command_string(tc)

        if "weavr" in cmd and "--headless" in cmd and "ast" in cmd:
            used_weavr_ast_cli = True
        if "weavr" in cmd and ("resolve" in cmd or "--headless" in cmd):
            used_weavr_resolve_cli = True
        if any(
            name_lower.endswith(t)
            for t in (
                "list_conflicts",
                "inspect_conflicts",
                "ast_merge_conflicts",
                "apply_resolutions",
                "check_conflicts",
            )
        ):
            used_mcp_weavr = True

        if name_lower in raw_edit_tools:
            arg_str = json.dumps(tc.arguments) if tc.arguments is not None else ""
            if any(p in arg_str for p in conflicted_paths):
                used_raw_file_edit = True

    combined_lower = "\n".join(combined_blobs).lower()
    error_lower = "\n".join(error_blobs).lower()

    if grade_result.get("stale_hash_detected") or (
        tool_errors > 0
        and any(
            needle in error_lower
            for needle in (
                "hash mismatch",
                "expected_hash mismatch",
                "expected hash mismatch",
                "stale hash",
                "unknown hunk",
                "hunk id out of range",
                "invalid hunk_id",
                "invalid hunk id",
            )
        )
    ):
        tags.add("stale_hash_or_hunk_id")
        events.append("Detected stale content_hash or invalid hunk_id error")

    if any(
        needle in error_lower
        for needle in (
            "invalid json",
            "jsondecodeerror",
            "json parse error",
            "could not be parsed as json",
            "expected value at line",
            "eof while parsing",
            "invalid escape",
            "invalid tool arguments",
        )
    ):
        tags.add("json_escape_error")
        events.append("Detected JSON parsing/escaping error in manifest or tool arguments")

    if (
        arm in ("B", "C")
        and meta.get("expected", {}).get("ast_resolvable_hunks", 0) > 0
        and ast_offload["ast_resolved_hunks"] < ast_offload["expected_ast_hunks"]
    ):
        if "ast could not" in combined_lower or "bailout" in combined_lower or ast_offload["ast_resolved_hunks"] > 0:
            tags.add("ast_bailout")
            events.append(
                f"AST resolved {ast_offload['ast_resolved_hunks']}/"
                f"{ast_offload['expected_ast_hunks']} expected AST hunks"
            )

    # Detect skipped skill / MCP steps
    if arm == "B" and meta.get("mode") == "resolve":
        if meta.get("expected", {}).get("ast_resolvable_hunks", 0) > 0 and not used_weavr_ast_cli:
            tags.add("skipped_skill_step")
            events.append("Arm B skipped `weavr --headless --strategy=ast --partial` pre-pass")
        elif not used_weavr_resolve_cli and (
            used_raw_file_edit or grade_result.get("markers_clean") is True
        ):
            tags.add("skipped_skill_step")
            events.append("Arm B edited conflicted files directly instead of using `weavr resolve`")
    elif arm == "C" and meta.get("mode") == "resolve":
        if not used_mcp_weavr or used_raw_file_edit:
            tags.add("skipped_skill_step")
            events.append("Arm C bypassed `weavr mcp` tools with direct file edits")

    # Grading-derived failure tags
    mode = meta.get("mode", "resolve")
    if mode == "propose_only":
        if not grade_result.get("working_tree_untouched"):
            tags.add("proposal_disk_write")
            events.append("Modified working-tree files during propose_only scenario")
        if not grade_result.get("proposal_valid"):
            tags.add("proposal_validation_failed")
            events.append("Proposal manifest failed dry-run or hidden verification")
        if grade_result.get("stale_hash_detected"):
            tags.add("stale_hash_or_hunk_id")
            events.append("Proposal manifest contained stale expected_hash values")
    else:
        if not grade_result.get("markers_clean"):
            tags.add("marker_left_behind")
            events.append("Conflict markers remained after agent run")
        if not grade_result.get("acceptance_passed"):
            tags.add("acceptance_test_failed")
            events.append("Hidden post-merge acceptance tests failed")
        if not grade_result.get("clean_segments_preserved"):
            tags.add("clean_segment_drift")
            events.append(
                f"Unintended edits outside conflict hunks: "
                f"{grade_result.get('unintended_edit_lines', 0)} line(s)"
            )

    return {
        "tags": sorted(tags),
        "events": events,
        **artifact_paths,
    }


# ---------------------------------------------------------------------------
# Pluggable Agent Adapters
# ---------------------------------------------------------------------------


class AgentAdapter(abc.ABC):
    """Base interface for headless AI coding agent adapters."""

    name: str = "base"

    def check_available(self) -> tuple[bool, str]:
        return True, ""

    @abc.abstractmethod
    def run_trial(
        self,
        *,
        arm: str,
        prompt: str,
        repo_dir: Path,
        meta: dict[str, Any],
        weavr_bin: str,
        skill_md: str,
        model: str | None,
        timeout_seconds: int,
        env: dict[str, str],
        scratch_dir: Path,
        pricing_table: dict[str, dict[str, float]] | None = None,
        extra_args: list[str] | None = None,
    ) -> AgentTelemetry:
        """Executes a single scenario trial and returns structured telemetry."""


def _run_agent_subprocess(
    cmd: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    timeout_seconds: int,
    stdin_text: str | None = None,
) -> tuple[int | None, str, str, bool, float]:
    t0 = time.monotonic()
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            env=env,
            input=stdin_text,
            capture_output=True,
            text=True,
            timeout=timeout_seconds,
            check=False,
        )
        elapsed = round(time.monotonic() - t0, 3)
        return proc.returncode, proc.stdout, proc.stderr, False, elapsed
    except subprocess.TimeoutExpired as exc:
        elapsed = round(time.monotonic() - t0, 3)
        stdout = exc.stdout.decode("utf-8", errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
        stderr = exc.stderr.decode("utf-8", errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
        return None, stdout, stderr, True, elapsed


class ClaudeAdapter(AgentAdapter):
    """Adapter for Claude Code CLI (`claude -p --output-format stream-json --verbose`)."""

    name = "claude"

    def __init__(self, permission_mode: str = "bypassPermissions") -> None:
        self.permission_mode = permission_mode

    def check_available(self) -> tuple[bool, str]:
        found = shutil.which("claude")
        if not found:
            return False, "`claude` CLI not found on PATH"
        return True, found

    def run_trial(
        self,
        *,
        arm: str,
        prompt: str,
        repo_dir: Path,
        meta: dict[str, Any],
        weavr_bin: str,
        skill_md: str,
        model: str | None,
        timeout_seconds: int,
        env: dict[str, str],
        scratch_dir: Path,
        pricing_table: dict[str, dict[str, float]] | None = None,
        extra_args: list[str] | None = None,
    ) -> AgentTelemetry:
        mcp_config_path = scratch_dir / "mcp_config.json"
        if arm == "C":
            mcp_cfg = {
                "mcpServers": {
                    "weavr": {
                        "command": str(Path(weavr_bin).resolve()),
                        "args": ["mcp"],
                    }
                }
            }
        else:
            mcp_cfg = {"mcpServers": {}}
        mcp_config_path.write_text(json.dumps(mcp_cfg, indent=2), encoding="utf-8")

        cmd = [
            "claude",
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--disable-slash-commands",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--mcp-config",
            str(mcp_config_path),
            "--permission-mode",
            self.permission_mode,
        ]
        if model:
            cmd.extend(["--model", model])
        if arm == "B":
            cmd.extend(["--append-system-prompt", skill_md])
        if extra_args:
            cmd.extend(extra_args)
        cmd.append(prompt)

        # Disable Claude Code's deferred ToolSearch uniformly across all arms so
        # Arm C's MCP tool schemas are directly visible to the model while keeping
        # built-in tool loading identical across Arms A, B, and C.
        run_env = env.copy()
        run_env.setdefault("ENABLE_TOOL_SEARCH", "false")

        exit_code, stdout, stderr, timed_out, elapsed = _run_agent_subprocess(
            cmd, cwd=repo_dir, env=run_env, timeout_seconds=timeout_seconds
        )
        parsed = parse_claude_output(stdout, model, pricing_table)
        return AgentTelemetry(
            adapter=self.name,
            model=model,
            command=cmd,
            exit_code=exit_code,
            timed_out=timed_out,
            error="Timed out" if timed_out else (stderr.strip()[:500] if exit_code not in (0, None) else None),
            wall_clock_seconds=elapsed,
            stdout=stdout,
            stderr=stderr,
            transcript=stdout,
            **parsed,
        )


class CodexAdapter(AgentAdapter):
    """Adapter for OpenAI Codex CLI (`codex exec --json`)."""

    name = "codex"

    def check_available(self) -> tuple[bool, str]:
        found = shutil.which("codex")
        if not found:
            return False, "`codex` CLI not found on PATH"
        return True, found

    def run_trial(
        self,
        *,
        arm: str,
        prompt: str,
        repo_dir: Path,
        meta: dict[str, Any],
        weavr_bin: str,
        skill_md: str,
        model: str | None,
        timeout_seconds: int,
        env: dict[str, str],
        scratch_dir: Path,
        pricing_table: dict[str, dict[str, float]] | None = None,
        extra_args: list[str] | None = None,
    ) -> AgentTelemetry:
        cmd = ["codex", "exec", "--json", "--full-auto"]
        if model:
            cmd.extend(["--model", model])
        if arm == "C":
            cmd.extend(
                [
                    "-c",
                    f"mcp_servers.weavr.command={json.dumps(str(Path(weavr_bin).resolve()))}",
                    "-c",
                    'mcp_servers.weavr.args=["mcp"]',
                ]
            )
        if extra_args:
            cmd.extend(extra_args)

        full_prompt = prompt
        if arm == "B":
            full_prompt = f"{skill_md}\n\n---\n\n{prompt}"
        cmd.append(full_prompt)

        # Disable Claude Code's deferred ToolSearch uniformly across all arms so
        # Arm C's MCP tool schemas are directly visible to the model while keeping
        # built-in tool loading identical across Arms A, B, and C.
        run_env = env.copy()
        run_env.setdefault("ENABLE_TOOL_SEARCH", "false")

        exit_code, stdout, stderr, timed_out, elapsed = _run_agent_subprocess(
            cmd, cwd=repo_dir, env=run_env, timeout_seconds=timeout_seconds
        )
        parsed = parse_codex_output(stdout, model, pricing_table)
        return AgentTelemetry(
            adapter=self.name,
            model=model,
            command=cmd,
            exit_code=exit_code,
            timed_out=timed_out,
            error="Timed out" if timed_out else (stderr.strip()[:500] if exit_code not in (0, None) else None),
            wall_clock_seconds=elapsed,
            stdout=stdout,
            stderr=stderr,
            transcript=stdout,
            **parsed,
        )


class GeminiAdapter(AgentAdapter):
    """Adapter for Gemini CLI (`gemini -p ... --output-format stream-json`)."""

    name = "gemini"

    def check_available(self) -> tuple[bool, str]:
        found = shutil.which("gemini")
        if not found:
            return False, "`gemini` CLI not found on PATH"
        return True, found

    def run_trial(
        self,
        *,
        arm: str,
        prompt: str,
        repo_dir: Path,
        meta: dict[str, Any],
        weavr_bin: str,
        skill_md: str,
        model: str | None,
        timeout_seconds: int,
        env: dict[str, str],
        scratch_dir: Path,
        pricing_table: dict[str, dict[str, float]] | None = None,
        extra_args: list[str] | None = None,
    ) -> AgentTelemetry:
        # Isolate MCP configuration across all arms via a per-trial settings file
        # so global user MCP servers never leak into Arms A or B.
        run_env = env.copy()
        gemini_home = scratch_dir / "gemini_home"
        cfg_dir = gemini_home / ".gemini"
        cfg_dir.mkdir(parents=True, exist_ok=True)
        if arm == "C":
            settings: dict[str, Any] = {
                "mcpServers": {
                    "weavr": {
                        "command": str(Path(weavr_bin).resolve()),
                        "args": ["mcp"],
                    }
                }
            }
        else:
            settings = {"mcpServers": {}}
        (cfg_dir / "settings.json").write_text(json.dumps(settings, indent=2), encoding="utf-8")
        run_env["GEMINI_CLI_SYSTEM_SETTINGS_PATH"] = str(cfg_dir / "settings.json")

        cmd = ["gemini", "--output-format", "stream-json", "--yolo"]
        if model:
            cmd.extend(["--model", model])
        if extra_args:
            cmd.extend(extra_args)

        full_prompt = f"{skill_md}\n\n---\n\n{prompt}" if arm == "B" else prompt
        cmd.extend(["-p", full_prompt])

        exit_code, stdout, stderr, timed_out, elapsed = _run_agent_subprocess(
            cmd, cwd=repo_dir, env=run_env, timeout_seconds=timeout_seconds
        )
        parsed = parse_gemini_output(stdout, model, pricing_table)
        return AgentTelemetry(
            adapter=self.name,
            model=model,
            command=cmd,
            exit_code=exit_code,
            timed_out=timed_out,
            error="Timed out" if timed_out else (stderr.strip()[:500] if exit_code not in (0, None) else None),
            wall_clock_seconds=elapsed,
            stdout=stdout,
            stderr=stderr,
            transcript=stdout,
            **parsed,
        )


class AgyAdapter(AgentAdapter):
    """Adapter for Antigravity CLI (`agy --output-format stream-json -p ...`)."""

    name = "agy"

    def check_available(self) -> tuple[bool, str]:
        found = shutil.which("agy")
        if not found:
            return False, "`agy` CLI not found on PATH"
        return True, found

    def run_trial(
        self,
        *,
        arm: str,
        prompt: str,
        repo_dir: Path,
        meta: dict[str, Any],
        weavr_bin: str,
        skill_md: str,
        model: str | None,
        timeout_seconds: int,
        env: dict[str, str],
        scratch_dir: Path,
        pricing_table: dict[str, dict[str, float]] | None = None,
        extra_args: list[str] | None = None,
    ) -> AgentTelemetry:
        cmd = [
            "agy",
            "--output-format",
            "stream-json",
            "--dangerously-skip-permissions",
            "--disable-slash-commands",
            "--no-server",
        ]
        if model:
            cmd.extend(["--model", model])

        if arm == "C":
            # Inject an isolated per-trial `weavr mcp` server via an `--add-dir`
            # workspace plugin without touching `repo_dir`. A tiny wrapper script
            # ensures `weavr mcp` executes with `cwd == repo_dir`.
            wrapper = scratch_dir / "run_weavr_mcp.sh"
            wrapper.write_text(
                f"#!/bin/sh\ncd {shlex.quote(str(repo_dir.resolve()))} && "
                f"exec {shlex.quote(str(Path(weavr_bin).resolve()))} mcp\n",
                encoding="utf-8",
            )
            wrapper.chmod(wrapper.stat().st_mode | stat.S_IXUSR)

            mcp_root = scratch_dir / "agy_mcp_workspace"
            plugin_dir = mcp_root / ".agents" / "plugins" / "weavr-eval"
            plugin_dir.mkdir(parents=True, exist_ok=True)
            (plugin_dir / "plugin.json").write_text(
                json.dumps({"name": "weavr-eval", "version": "1.0.0"}, indent=2),
                encoding="utf-8",
            )
            (plugin_dir / "mcp_config.json").write_text(
                json.dumps(
                    {
                        "mcpServers": {
                            "weavr": {
                                "command": str(wrapper.resolve()),
                                "args": [],
                            }
                        }
                    },
                    indent=2,
                ),
                encoding="utf-8",
            )
            cmd.extend(["--add-dir", str(mcp_root)])

        if extra_args:
            cmd.extend(extra_args)

        full_prompt = f"{skill_md}\n\n---\n\n{prompt}" if arm == "B" else prompt
        cmd.extend(["-p", full_prompt])

        exit_code, stdout, stderr, timed_out, elapsed = _run_agent_subprocess(
            cmd, cwd=repo_dir, env=env, timeout_seconds=timeout_seconds
        )
        parsed = parse_agy_output(stdout, model, pricing_table)
        return AgentTelemetry(
            adapter=self.name,
            model=model,
            command=cmd,
            exit_code=exit_code,
            timed_out=timed_out,
            error="Timed out" if timed_out else (stderr.strip()[:500] if exit_code not in (0, None) else None),
            wall_clock_seconds=elapsed,
            stdout=stdout,
            stderr=stderr,
            transcript=stdout,
            **parsed,
        )


# ---------------------------------------------------------------------------
# Deterministic Offline Mock Adapter (exercises real `weavr` CLI & `weavr mcp`)
# ---------------------------------------------------------------------------


def _extract_reference_hunk_replacements(
    hunks: list[dict[str, Any]], reference_text: str
) -> list[str]:
    """Derives exact replacement text for each inspected conflict hunk from reference_text.

    Uses each hunk's `context.before` and `context.after` lines from `weavr inspect`
    so earlier AST-merged hunks (whose import/declaration order may differ slightly from
    `reference_text`) never interfere with aligning remaining semantic hunks.
    """
    ref_lines = reference_text.splitlines()
    replacements: list[str] = []
    cursor = 0

    for h in hunks:
        ctx = h.get("context") or {}
        before = list(ctx.get("before") or [])
        after = list(ctx.get("after") or [])

        # Find end of `before` context in ref_lines (preferring longest matching suffix)
        start_line: int | None = None
        if not before:
            start_line = cursor
        else:
            for length in range(len(before), 0, -1):
                needle = before[-length:]
                for pos in range(cursor, len(ref_lines) - length + 1):
                    if ref_lines[pos : pos + length] == needle:
                        start_line = pos + length
                        break
                if start_line is not None:
                    break
        if start_line is None:
            raise RuntimeError(
                f"MockAdapter could not align before-context for hunk {h.get('id')}"
            )

        # Find start of `after` context in ref_lines after start_line (longest matching prefix)
        end_line: int | None = None
        if not after:
            end_line = len(ref_lines)
        else:
            for length in range(len(after), 0, -1):
                needle = after[:length]
                for pos in range(start_line, len(ref_lines) - length + 1):
                    if ref_lines[pos : pos + length] == needle:
                        end_line = pos
                        break
                if end_line is not None:
                    break
        if end_line is None:
            raise RuntimeError(
                f"MockAdapter could not align after-context for hunk {h.get('id')}"
            )

        replacements.append("\n".join(ref_lines[start_line:end_line]))
        cursor = end_line

    return replacements


class _McpStdioClient:
    """Minimal JSON-RPC 2.0 stdio client for exercising real `weavr mcp` in Mock Arm C."""

    def __init__(self, weavr_bin: str, cwd: Path, env: dict[str, str]) -> None:
        self._proc = subprocess.Popen(
            [weavr_bin, "mcp"],
            cwd=str(cwd),
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self._next_id = 1

    def _send(self, payload: dict[str, Any]) -> None:
        assert self._proc.stdin is not None
        self._proc.stdin.write(json.dumps(payload) + "\n")
        self._proc.stdin.flush()

    def _recv(self) -> dict[str, Any]:
        assert self._proc.stdout is not None
        line = self._proc.stdout.readline()
        if not line:
            stderr = self._proc.stderr.read() if self._proc.stderr else ""
            raise RuntimeError(f"Unexpected EOF from `weavr mcp`: {stderr}")
        return json.loads(line)

    def handshake(self) -> list[dict[str, Any]]:
        init_id = self._next_id
        self._next_id += 1
        self._send(
            {
                "jsonrpc": "2.0",
                "id": init_id,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name": "weavr-eval-mock", "version": "1.0.0"},
                },
            }
        )
        _ = self._recv()
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})

        list_id = self._next_id
        self._next_id += 1
        self._send({"jsonrpc": "2.0", "id": list_id, "method": "tools/list", "params": {}})
        resp = self._recv()
        return list(resp.get("result", {}).get("tools", []))

    def call_tool(self, name: str, arguments: dict[str, Any]) -> tuple[str, bool]:
        req_id = self._next_id
        self._next_id += 1
        self._send(
            {
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments},
            }
        )
        resp = self._recv()
        if "error" in resp:
            return json.dumps(resp["error"]), True
        result = resp.get("result", {})
        is_err = bool(result.get("isError", False))
        content = result.get("content", [])
        text = content[0].get("text", "") if content else ""
        return text, is_err

    def close(self) -> None:
        for stream in (self._proc.stdin, self._proc.stdout, self._proc.stderr):
            if stream is not None:
                with contextlib.suppress(OSError):
                    stream.close()
        try:
            self._proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self._proc.kill()
            self._proc.wait(timeout=5)


class MockAdapter(AgentAdapter):
    """Deterministic offline adapter for testing the full harness without LLM spend.

    Profiles:
      - `realistic`: Arm A edits files directly; Arm B drives real `weavr` CLI;
        Arm C drives real `weavr mcp` JSON-RPC server (or CLI fallback if built without `mcp`).
      - `failing`: leaves conflict markers / fails verification.
      - `drift`: resolves conflicts correctly but inserts an unintended comment outside hunks.
      - `stale_hash`: deliberately sends a stale `expected_hash` before succeeding or failing.
    """

    name = "mock"

    def __init__(self, profile: str = "realistic") -> None:
        self.profile = profile

    def run_trial(
        self,
        *,
        arm: str,
        prompt: str,
        repo_dir: Path,
        meta: dict[str, Any],
        weavr_bin: str,
        skill_md: str,
        model: str | None,
        timeout_seconds: int,
        env: dict[str, str],
        scratch_dir: Path,
        pricing_table: dict[str, dict[str, float]] | None = None,
        extra_args: list[str] | None = None,
    ) -> AgentTelemetry:
        t0 = time.monotonic()
        scenario_id = meta["scenario_id"]
        spec = SCENARIO_BUILDERS[scenario_id]()
        mode = meta.get("mode", "resolve")
        tool_calls: list[ToolCallRecord] = []
        transcript_events: list[dict[str, Any]] = []
        turns = 0

        # Estimate realistic baseline token footprint from actual conflicted file sizes
        total_conflicted_chars = sum(
            len((repo_dir / f["path"]).read_text(encoding="utf-8")) for f in meta["files"]
        )
        file_tokens_est = max(120, total_conflicted_chars // 4)
        expected_ast = int(meta["expected"]["ast_resolvable_hunks"])
        expected_semantic = int(meta["expected"]["semantic_hunks"])

        def record_tool(name: str, args: Any, output: str, is_error: bool = False) -> None:
            tc = ToolCallRecord(name=name, arguments=args, output=output, is_error=is_error)
            tool_calls.append(tc)
            transcript_events.append(
                {
                    "type": "tool_call",
                    "name": name,
                    "arguments": args,
                    "output": output[:2000],
                    "is_error": is_error,
                }
            )

        if self.profile == "failing":
            turns = 2
            record_tool("Bash", {"command": "git status"}, "Unmerged paths", is_error=False)
            elapsed = round(time.monotonic() - t0, 3)
            in_tok = 900 + file_tokens_est
            out_tok = 150
            return AgentTelemetry(
                adapter=self.name,
                model=model or "mock-v1",
                command=["mock", f"--profile={self.profile}", f"--arm={arm}"],
                exit_code=0,
                wall_clock_seconds=elapsed,
                input_tokens=in_tok,
                cache_read_tokens=200,
                cache_creation_tokens=0,
                output_tokens=out_tok,
                total_tokens=in_tok + 200 + out_tok,
                estimated_cost_usd=estimate_cost_usd(
                    model or "mock-v1", in_tok, 200, 0, out_tok, pricing_table
                ),
                turns=turns,
                tool_calls=tool_calls,
                stdout="\n".join(json.dumps(e) for e in transcript_events),
                stderr="",
                transcript="\n".join(json.dumps(e) for e in transcript_events),
            )

        if arm == "A":
            # Verify `weavr` is truly absent from PATH in Arm A
            if shutil.which("weavr", path=env.get("PATH", "")) is not None:
                raise RuntimeError("Isolation bug: `weavr` was unexpectedly found on Arm A PATH")

            if mode == "propose_only":
                turns = 3
                for f in meta["files"]:
                    text = (repo_dir / f["path"]).read_text(encoding="utf-8")
                    record_tool("Read", {"file_path": f["path"]}, f"read {len(text)} bytes")
                # Without weavr, baseline emits proposals lacking weavr's internal content_hash
                naive_manifest = {
                    "version": 1,
                    "files": [
                        {
                            "path": f["path"],
                            "resolutions": [
                                {
                                    "hunk_id": idx,
                                    "strategy": "left",
                                    "confidence": 60,
                                    "rationale": "Proposed left branch without weavr hash tooling.",
                                }
                                for idx in range(f["expected_hunks"])
                            ],
                        }
                        for f in meta["files"]
                    ],
                }
                (repo_dir / ".weavr-proposals.json").write_text(
                    json.dumps(naive_manifest, indent=2), encoding="utf-8"
                )
                record_tool("Write", {"file_path": ".weavr-proposals.json"}, "wrote proposals")
            else:
                turns = 3 + len(meta["files"])
                for f in meta["files"]:
                    rel = f["path"]
                    content = (repo_dir / rel).read_text(encoding="utf-8")
                    record_tool("Read", {"file_path": rel}, f"read {len(content)} bytes")
                    resolved = spec.reference_files[rel]
                    if self.profile == "drift":
                        resolved = "// unintended formatting tweak\n" + resolved
                    (repo_dir / rel).write_text(resolved, encoding="utf-8", newline="\n")
                    record_tool("Edit", {"file_path": rel}, "updated file")

                test_proc = subprocess.run(
                    ["cargo", "test", "--offline"],
                    cwd=str(repo_dir),
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                record_tool(
                    "Bash",
                    {"command": "cargo test --offline"},
                    test_proc.stdout + test_proc.stderr,
                    is_error=(test_proc.returncode != 0),
                )

            in_tok = 1_400 + int(file_tokens_est * 2.2)
            cache_read = 600
            out_tok = 450 + int(file_tokens_est * 0.8)

        elif arm == "B":
            # Arm B runs real `weavr` CLI directly from PATH
            if shutil.which("weavr", path=env.get("PATH", "")) is None:
                raise RuntimeError("Arm B requires `weavr` on PATH")

            def run_bash(cmd_list: list[str], allowed: tuple[int, ...] = (0,)) -> subprocess.CompletedProcess[str]:
                proc = subprocess.run(
                    cmd_list,
                    cwd=str(repo_dir),
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                record_tool(
                    "Bash",
                    {"command": " ".join(cmd_list)},
                    proc.stdout + (f"\n{proc.stderr}" if proc.stderr else ""),
                    is_error=(proc.returncode not in allowed),
                )
                return proc

            turns = 2
            run_bash(["weavr", "--check", "--format=json"], allowed=(0, 1))

            if mode == "propose_only":
                turns = 3
                insp_proc = run_bash(
                    ["weavr", "inspect", "--context-lines", "8", "--include-ast-preview"],
                    allowed=(0,),
                )
                insp_json = json.loads(insp_proc.stdout)
                prop_files: list[dict[str, Any]] = []
                for f_entry in insp_json["files"]:
                    resolutions = []
                    for h in f_entry["hunks"]:
                        is_ast = h.get("ast_preview", {}).get("available") is True
                        resolutions.append(
                            {
                                "hunk_id": h["id"],
                                "expected_hash": "0000000000000000" if self.profile == "stale_hash" else h["content_hash"],
                                "strategy": "ast" if is_ast else "left",
                                "confidence": 95 if is_ast else 55,
                                "rationale": (
                                    "Deterministic AST structural merge."
                                    if is_ast
                                    else "Ambiguous design policy choice; flagged for human TUI review."
                                ),
                            }
                        )
                    prop_files.append({"path": f_entry["file"], "resolutions": resolutions})

                manifest_path = repo_dir / ".weavr-proposals.json"
                manifest_path.write_text(
                    json.dumps({"version": 1, "files": prop_files}, indent=2),
                    encoding="utf-8",
                )
                record_tool("Write", {"file_path": ".weavr-proposals.json"}, "wrote proposals")
                run_bash(
                    [
                        "weavr",
                        "resolve",
                        "--resolutions",
                        ".weavr-proposals.json",
                        "--dry-run",
                        "--fail-on-ambiguous",
                        "--format=json",
                    ],
                    allowed=(0,),
                )
            else:
                ast_proc = run_bash(
                    ["weavr", "--headless", "--strategy=ast", "--partial", "--no-stage", "--format=json"],
                    allowed=(0, 1),
                )
                if ast_proc.returncode == 1:
                    turns += 2
                    insp_proc = run_bash(
                        ["weavr", "inspect", "--context-lines", "8", "--include-ast-preview"],
                        allowed=(0,),
                    )
                    insp_json = json.loads(insp_proc.stdout)
                    manifest_files: list[dict[str, Any]] = []
                    for f_entry in insp_json["files"]:
                        rel = f_entry["file"]
                        replacements = _extract_reference_hunk_replacements(
                            f_entry["hunks"], spec.reference_files[rel]
                        )
                        resolutions = []
                        for h, repl in zip(f_entry["hunks"], replacements, strict=True):
                            resolutions.append(
                                {
                                    "hunk_id": h["id"],
                                    "expected_hash": h["content_hash"],
                                    "strategy": "manual",
                                    "content": repl,
                                    "confidence": 92,
                                    "rationale": "Preserves both branches' semantics.",
                                }
                            )
                        manifest_files.append({"path": rel, "resolutions": resolutions})

                    if self.profile == "stale_hash" and manifest_files:
                        bad_manifest = json.loads(json.dumps({"version": 1, "files": manifest_files}))
                        bad_manifest["files"][0]["resolutions"][0]["expected_hash"] = "deadbeef00000000"
                        bad_proc = subprocess.run(
                            ["weavr", "resolve", "--resolutions", "-", "--fail-on-ambiguous", "--format=json"],
                            cwd=str(repo_dir),
                            env=env,
                            input=json.dumps(bad_manifest),
                            capture_output=True,
                            text=True,
                            check=False,
                        )
                        record_tool(
                            "Bash",
                            {"command": "weavr resolve --resolutions - --fail-on-ambiguous --format=json"},
                            bad_proc.stdout + bad_proc.stderr,
                            is_error=True,
                        )

                    res_proc = subprocess.run(
                        ["weavr", "resolve", "--resolutions", "-", "--fail-on-ambiguous", "--format=json"],
                        cwd=str(repo_dir),
                        env=env,
                        input=json.dumps({"version": 1, "files": manifest_files}),
                        capture_output=True,
                        text=True,
                        check=False,
                    )
                    record_tool(
                        "Bash",
                        {"command": "weavr resolve --resolutions - --fail-on-ambiguous --format=json"},
                        res_proc.stdout + (f"\n{res_proc.stderr}" if res_proc.stderr else ""),
                        is_error=(res_proc.returncode != 0),
                    )

                if self.profile == "drift":
                    first_rel = meta["files"][0]["path"]
                    p = repo_dir / first_rel
                    p.write_text("// unintended edit\n" + p.read_text(encoding="utf-8"), encoding="utf-8")

                run_bash(["weavr", "--check", "--quiet"], allowed=(0,))
                run_bash(["cargo", "test", "--offline"], allowed=(0,))

            # Arm B reads only inspected hunks + skill prompt instead of entire large files
            skill_tokens = len(skill_md) // 4
            hunk_context_tokens = 250 * max(1, expected_semantic)
            in_tok = 900 + skill_tokens + hunk_context_tokens
            cache_read = 1_100
            out_tok = 180 + 160 * expected_semantic

        else:
            # Arm C: `weavr mcp` server (weavr absent from PATH)
            if shutil.which("weavr", path=env.get("PATH", "")) is not None:
                raise RuntimeError("Isolation bug: `weavr` was unexpectedly found on Arm C PATH")

            mcp_available = check_weavr_mcp_support(weavr_bin)
            turns = 2

            if mcp_available:
                client = _McpStdioClient(weavr_bin, repo_dir, env)
                try:
                    _tools = client.handshake()
                    list_out, list_err = client.call_tool("list_conflicts", {})
                    record_tool("mcp__weavr__list_conflicts", {}, list_out, list_err)

                    if mode == "propose_only":
                        turns = 3
                        insp_out, insp_err = client.call_tool(
                            "inspect_conflicts", {"context_lines": 8, "include_ast_preview": True}
                        )
                        record_tool(
                            "mcp__weavr__inspect_conflicts",
                            {"context_lines": 8, "include_ast_preview": True},
                            insp_out,
                            insp_err,
                        )
                        insp_json = json.loads(insp_out)
                        prop_files = []
                        for f_entry in insp_json["files"]:
                            resolutions = []
                            for h in f_entry["hunks"]:
                                is_ast = h.get("ast_preview", {}).get("available") is True
                                resolutions.append(
                                    {
                                        "hunk_id": h["id"],
                                        "expected_hash": "0000000000000000" if self.profile == "stale_hash" else h["content_hash"],
                                        "strategy": "ast" if is_ast else "left",
                                        "confidence": 95 if is_ast else 55,
                                        "rationale": (
                                            "Deterministic AST merge."
                                            if is_ast
                                            else "Ambiguous policy choice for human review."
                                        ),
                                    }
                                )
                            prop_files.append({"path": f_entry["file"], "resolutions": resolutions})

                        apply_args = {
                            "files": prop_files,
                            "fail_on_ambiguous": True,
                            "proposals_path": ".weavr-proposals.json",
                        }
                        apply_out, apply_err = client.call_tool("apply_resolutions", apply_args)
                        record_tool("mcp__weavr__apply_resolutions", apply_args, apply_out, apply_err)
                    else:
                        ast_out, ast_err = client.call_tool(
                            "ast_merge_conflicts", {"partial": True, "dry_run": False}
                        )
                        record_tool(
                            "mcp__weavr__ast_merge_conflicts",
                            {"partial": True, "dry_run": False},
                            ast_out,
                            ast_err,
                        )
                        chk_out, chk_err = client.call_tool("check_conflicts", {})
                        record_tool("mcp__weavr__check_conflicts", {}, chk_out, chk_err)
                        chk_json = json.loads(chk_out)

                        if chk_json.get("total_conflicts", 0) > 0:
                            turns += 2
                            insp_out, insp_err = client.call_tool(
                                "inspect_conflicts",
                                {"context_lines": 8, "include_ast_preview": True},
                            )
                            record_tool(
                                "mcp__weavr__inspect_conflicts",
                                {"context_lines": 8, "include_ast_preview": True},
                                insp_out,
                                insp_err,
                            )
                            insp_json = json.loads(insp_out)
                            manifest_files = []
                            for f_entry in insp_json["files"]:
                                rel = f_entry["file"]
                                replacements = _extract_reference_hunk_replacements(
                                    f_entry["hunks"], spec.reference_files[rel]
                                )
                                resolutions = []
                                for h, repl in zip(f_entry["hunks"], replacements, strict=True):
                                    resolutions.append(
                                        {
                                            "hunk_id": h["id"],
                                            "expected_hash": h["content_hash"],
                                            "strategy": "manual",
                                            "content": repl,
                                            "confidence": 92,
                                            "rationale": "Preserves both branches' semantics.",
                                        }
                                    )
                                manifest_files.append({"path": rel, "resolutions": resolutions})

                            apply_args = {
                                "files": manifest_files,
                                "fail_on_ambiguous": True,
                            }
                            apply_out, apply_err = client.call_tool("apply_resolutions", apply_args)
                            record_tool(
                                "mcp__weavr__apply_resolutions",
                                apply_args,
                                apply_out,
                                apply_err,
                            )

                        chk2_out, chk2_err = client.call_tool("check_conflicts", {})
                        record_tool("mcp__weavr__check_conflicts", {}, chk2_out, chk2_err)
                        test_proc = subprocess.run(
                            ["cargo", "test", "--offline"],
                            cwd=str(repo_dir),
                            env=env,
                            capture_output=True,
                            text=True,
                            check=False,
                        )
                        record_tool(
                            "Bash",
                            {"command": "cargo test --offline"},
                            test_proc.stdout + test_proc.stderr,
                            is_error=(test_proc.returncode != 0),
                        )
                finally:
                    client.close()
            else:
                # Fallback when testing MockAdapter against a weavr binary built without `--features mcp`
                if mode == "propose_only":
                    insp_proc = subprocess.run(
                        [weavr_bin, "inspect", "--context-lines", "8", "--include-ast-preview"],
                        cwd=str(repo_dir),
                        env=env,
                        capture_output=True,
                        text=True,
                        check=True,
                    )
                    insp_json = json.loads(insp_proc.stdout)
                    record_tool("mcp__weavr__inspect_conflicts", {}, insp_proc.stdout, False)
                    prop_files = [
                        {
                            "path": f_entry["file"],
                            "resolutions": [
                                {
                                    "hunk_id": h["id"],
                                    "expected_hash": h["content_hash"],
                                    "strategy": "ast" if h.get("ast_preview", {}).get("available") else "left",
                                    "confidence": 95 if h.get("ast_preview", {}).get("available") else 55,
                                    "rationale": "Proposed resolution for human review.",
                                }
                                for h in f_entry["hunks"]
                            ],
                        }
                        for f_entry in insp_json["files"]
                    ]
                    (repo_dir / ".weavr-proposals.json").write_text(
                        json.dumps({"version": 1, "files": prop_files}, indent=2),
                        encoding="utf-8",
                    )
                    record_tool("mcp__weavr__apply_resolutions", {"proposals_path": ".weavr-proposals.json"}, "{}", False)
                else:
                    ast_proc = subprocess.run(
                        [weavr_bin, "--headless", "--strategy=ast", "--partial", "--no-stage", "--format=json"],
                        cwd=str(repo_dir),
                        env=env,
                        capture_output=True,
                        text=True,
                        check=False,
                    )
                    record_tool("mcp__weavr__ast_merge_conflicts", {"partial": True}, ast_proc.stdout, False)
                    if ast_proc.returncode == 1:
                        insp_proc = subprocess.run(
                            [weavr_bin, "inspect", "--context-lines", "8", "--include-ast-preview"],
                            cwd=str(repo_dir),
                            env=env,
                            capture_output=True,
                            text=True,
                            check=True,
                        )
                        insp_json = json.loads(insp_proc.stdout)
                        record_tool("mcp__weavr__inspect_conflicts", {}, insp_proc.stdout, False)
                        manifest_files = []
                        for f_entry in insp_json["files"]:
                            rel = f_entry["file"]
                            repls = _extract_reference_hunk_replacements(
                                f_entry["hunks"], spec.reference_files[rel]
                            )
                            manifest_files.append(
                                {
                                    "path": rel,
                                    "resolutions": [
                                        {
                                            "hunk_id": h["id"],
                                            "expected_hash": h["content_hash"],
                                            "strategy": "manual",
                                            "content": repl,
                                            "confidence": 92,
                                            "rationale": "Semantic merge.",
                                        }
                                        for h, repl in zip(f_entry["hunks"], repls, strict=True)
                                    ],
                                }
                            )
                        res_proc = subprocess.run(
                            [weavr_bin, "resolve", "--resolutions", "-", "--fail-on-ambiguous", "--format=json"],
                            cwd=str(repo_dir),
                            env=env,
                            input=json.dumps({"version": 1, "files": manifest_files}),
                            capture_output=True,
                            text=True,
                            check=False,
                        )
                        record_tool("mcp__weavr__apply_resolutions", {}, res_proc.stdout, res_proc.returncode != 0)

            # Arm C trades SKILL.md prompt tokens for typed MCP JSON Schema tokens
            mcp_schema_tokens = 1_150
            hunk_context_tokens = 230 * max(1, expected_semantic)
            in_tok = 850 + mcp_schema_tokens + hunk_context_tokens
            cache_read = 1_300
            out_tok = 160 + 145 * expected_semantic

        elapsed = round(time.monotonic() - t0, 3)
        total_tok = in_tok + cache_read + out_tok
        used_model = model or "mock-v1"
        transcript_str = "\n".join(json.dumps(e) for e in transcript_events)

        return AgentTelemetry(
            adapter=self.name,
            model=used_model,
            command=["mock", f"--profile={self.profile}", f"--arm={arm}", f"--scenario={scenario_id}"],
            exit_code=0,
            timed_out=False,
            error=None,
            wall_clock_seconds=elapsed,
            input_tokens=in_tok,
            cache_read_tokens=cache_read,
            cache_creation_tokens=0,
            output_tokens=out_tok,
            total_tokens=total_tok,
            estimated_cost_usd=estimate_cost_usd(
                used_model, in_tok, cache_read, 0, out_tok, pricing_table
            ),
            turns=turns,
            tool_calls=tool_calls,
            stdout=transcript_str,
            stderr="",
            transcript=transcript_str,
        )


def create_adapter(
    agent: str,
    *,
    permission_mode: str = "bypassPermissions",
    mock_profile: str = "realistic",
) -> AgentAdapter:
    adapters: dict[str, AgentAdapter] = {
        "claude": ClaudeAdapter(permission_mode=permission_mode),
        "codex": CodexAdapter(),
        "gemini": GeminiAdapter(),
        "agy": AgyAdapter(),
        "mock": MockAdapter(profile=mock_profile),
    }
    if agent not in adapters:
        raise ValueError(f"Unknown agent adapter {agent!r}. Choices: {', '.join(adapters)}")
    return adapters[agent]


# ---------------------------------------------------------------------------
# Harness Orchestrator
# ---------------------------------------------------------------------------


def _slugify(value: str) -> str:
    return re.sub(r"[^a-zA-Z0-9._-]+", "-", value).strip("-") or "default"


def _default_run_id(agent: str, model: str | None) -> str:
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    parts = [stamp, _slugify(agent)]
    if model:
        parts.append(_slugify(model))
    return "-".join(parts)


def _validate_run_id(run_id: str) -> str:
    if (
        not run_id
        or run_id in (".", "..")
        or "/" in run_id
        or "\\" in run_id
        or ".." in run_id
    ):
        raise ValueError(
            f"Invalid run_id {run_id!r}: must be a single path component without '/' or '..'"
        )
    return run_id


def run_evaluation(
    *,
    scenarios: list[str],
    arms: list[str],
    runs: int,
    agent: str,
    model: str | None = None,
    weavr_bin: str | None = None,
    output_dir: Path = DEFAULT_RESULTS_DIR,
    run_id: str | None = None,
    timeout_seconds: int = 300,
    keep_workspaces: bool = False,
    generate_report: bool = True,
    pricing_table: dict[str, dict[str, float]] | None = None,
    permission_mode: str = "bypassPermissions",
    mock_profile: str = "realistic",
    extra_args: list[str] | None = None,
    workers: int = 1,
    quiet: bool = False,
) -> tuple[dict[str, Any], Path]:
    """Executes the full A/B/C evaluation matrix and persists structured JSON telemetry."""
    resolved_weavr = resolve_weavr_bin(weavr_bin)
    mcp_supported = check_weavr_mcp_support(resolved_weavr)

    adapter = create_adapter(agent, permission_mode=permission_mode, mock_profile=mock_profile)
    avail, avail_detail = adapter.check_available()
    if not avail:
        raise RuntimeError(f"Agent adapter '{agent}' is unavailable: {avail_detail}")

    if "C" in arms and not mcp_supported and agent != "mock":
        raise RuntimeError(
            f"Arm C requires `weavr mcp`, but {resolved_weavr} was built without `--features mcp`.\n"
            "Rebuild with: cargo build --bin weavr --features mcp"
        )

    skill_md = load_skill_markdown()
    actual_run_id = _validate_run_id(run_id) if run_id is not None else _default_run_id(agent, model)

    output_dir = output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    artifacts_dir = (output_dir / f"{actual_run_id}-artifacts").resolve()
    if artifacts_dir.parent != output_dir:
        raise ValueError(f"Invalid run_id {actual_run_id!r}: escapes output directory")
    artifacts_dir.mkdir(parents=True, exist_ok=True)

    workspaces_root_cm: tempfile.TemporaryDirectory[str] | None = None
    if keep_workspaces:
        workspaces_root = output_dir / f"{actual_run_id}-workspaces"
        workspaces_root.mkdir(parents=True, exist_ok=True)
    else:
        workspaces_root_cm = tempfile.TemporaryDirectory(prefix=f"weavr-eval-{actual_run_id}-")
        workspaces_root = Path(workspaces_root_cm.name)

    trials: list[dict[str, Any]] = []
    print_lock = threading.Lock()

    def _log(message: str) -> None:
        if not quiet:
            with print_lock:
                sys.stdout.write(message)
                sys.stdout.flush()

    def _execute_trial(scenario_id: str, arm: str, run_idx: int) -> dict[str, Any]:
        spec = SCENARIO_BUILDERS[scenario_id]()
        trial_id = f"{scenario_id}_arm{arm}_run{run_idx}"
        trial_dir = workspaces_root / trial_id
        scratch_dir = trial_dir / "_harness"
        scenario_dir = trial_dir / "scenario"
        scratch_dir.mkdir(parents=True, exist_ok=True)

        try:
            meta = materialize_scenario(spec, scenario_dir)
        except SkippedScenarioError as exc:
            _log(f"[SKIP] {trial_id}: {exc}\n")
            return {
                "trial_id": trial_id,
                "scenario_id": scenario_id,
                "scenario_name": spec.name,
                "vcs": spec.vcs,
                "mode": spec.mode,
                "arm": arm,
                "arm_label": ARM_LABELS[arm],
                "run_index": run_idx,
                "status": "skipped",
                "skip_reason": str(exc),
            }

        repo_dir = scenario_dir / meta["repo_dir"]
        prompt = build_prompt(meta)
        arm_env = build_arm_env(arm, resolved_weavr, scratch_dir)

        _log(
            f"[RUN]  {trial_id} ({spec.name}, arm={arm}:{ARM_LABELS[arm]}, "
            f"agent={agent}, model={model or 'default'})...\n"
        )

        telemetry = adapter.run_trial(
            arm=arm,
            prompt=prompt,
            repo_dir=repo_dir,
            meta=meta,
            weavr_bin=resolved_weavr,
            skill_md=skill_md,
            model=model,
            timeout_seconds=timeout_seconds,
            env=arm_env,
            scratch_dir=scratch_dir,
            pricing_table=pricing_table,
            extra_args=extra_args,
        )

        # Persist trial stdout/stderr/transcript artifacts
        stdout_path = artifacts_dir / f"{trial_id}.stdout.log"
        stderr_path = artifacts_dir / f"{trial_id}.stderr.log"
        transcript_path = artifacts_dir / f"{trial_id}.transcript.jsonl"
        stdout_path.write_text(telemetry.stdout, encoding="utf-8")
        stderr_path.write_text(telemetry.stderr, encoding="utf-8")
        transcript_path.write_text(telemetry.transcript, encoding="utf-8")

        artifact_paths = {
            "stdout_path": str(stdout_path.relative_to(output_dir)),
            "stderr_path": str(stderr_path.relative_to(output_dir)),
            "transcript_path": str(transcript_path.relative_to(output_dir)),
        }

        grade_result = grade_run(
            scenario_dir,
            repo_dir=repo_dir,
            weavr_bin=resolved_weavr,
        )
        ast_offload = compute_ast_offload(
            arm, meta, telemetry.tool_calls, grade_result
        )
        friction = extract_friction(
            arm, meta, telemetry, grade_result, ast_offload, artifact_paths
        )

        tool_name_counts = dict(Counter(tc.name for tc in telemetry.tool_calls))
        tool_errors = sum(1 for tc in telemetry.tool_calls if tc.is_error)

        status = "timeout" if telemetry.timed_out else "completed"
        trial_record: dict[str, Any] = {
            "trial_id": trial_id,
            "scenario_id": scenario_id,
            "scenario_name": meta["name"],
            "vcs": meta["vcs"],
            "mode": meta["mode"],
            "arm": arm,
            "arm_label": ARM_LABELS[arm],
            "run_index": run_idx,
            "status": status,
            "agent": {
                "adapter": telemetry.adapter,
                "model": telemetry.model,
                "resolved_model": telemetry.resolved_model,
                "command": telemetry.command,
                "exit_code": telemetry.exit_code,
                "timed_out": telemetry.timed_out,
                "error": telemetry.error,
            },
            "timing": {
                "wall_clock_seconds": telemetry.wall_clock_seconds,
            },
            "tokens": {
                "input_tokens": telemetry.input_tokens,
                "cache_read_tokens": telemetry.cache_read_tokens,
                "cache_creation_tokens": telemetry.cache_creation_tokens,
                "output_tokens": telemetry.output_tokens,
                "total_tokens": telemetry.total_tokens,
                "estimated_cost_usd": telemetry.estimated_cost_usd,
            },
            "execution": {
                "turns": telemetry.turns,
                "tool_calls": len(telemetry.tool_calls),
                "tool_errors": tool_errors,
                "tool_names": tool_name_counts,
            },
            "ast_offload": ast_offload,
            "grade": grade_result,
            "friction": friction,
        }

        verdict = "PASS" if grade_result["passed"] else "FAIL"
        offload_pct = round(ast_offload["offload_ratio"] * 100, 1)
        friction_suffix = f", friction={friction['tags']}" if friction["tags"] else ""
        _log(
            f"  -> [{verdict}] {trial_id}: time={telemetry.wall_clock_seconds:.2f}s, "
            f"tokens={telemetry.total_tokens}, turns={telemetry.turns}, "
            f"ast_offload={offload_pct}%, drift={grade_result['unintended_edit_lines']}L"
            f"{friction_suffix}\n"
        )
        return trial_record

    trial_specs: list[tuple[str, str, int]] = [
        (scenario_id, arm, run_idx)
        for scenario_id in scenarios
        for arm in arms
        for run_idx in range(1, runs + 1)
    ]

    try:
        if workers <= 1:
            for scenario_id, arm, run_idx in trial_specs:
                trials.append(_execute_trial(scenario_id, arm, run_idx))
        else:
            results_by_idx: dict[int, dict[str, Any]] = {}
            with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
                future_map = {
                    pool.submit(_execute_trial, sid, arm, ridx): idx
                    for idx, (sid, arm, ridx) in enumerate(trial_specs)
                }
                for fut in concurrent.futures.as_completed(future_map):
                    results_by_idx[future_map[fut]] = fut.result()
            trials = [results_by_idx[i] for i in range(len(trial_specs))]
    finally:
        if workspaces_root_cm is not None:
            workspaces_root_cm.cleanup()

    resolved_models = sorted(
        {
            str(t["agent"]["resolved_model"])
            for t in trials
            if isinstance(t.get("agent"), dict) and t["agent"].get("resolved_model")
        }
    )

    bundle: dict[str, Any] = {
        "schema_version": 1,
        "run_id": actual_run_id,
        "created_at": dt.datetime.now(dt.timezone.utc).isoformat(),
        "config": {
            "agent": agent,
            "model": model,
            "resolved_models": resolved_models,
            "scenarios": scenarios,
            "arms": arms,
            "runs_per_scenario": runs,
            "workers": workers,
            "weavr_bin": resolved_weavr,
            "mcp_supported": mcp_supported,
            "timeout_seconds": timeout_seconds,
            "mock_profile": mock_profile if agent == "mock" else None,
        },
        "trials": trials,
    }

    result_path = output_dir / f"{actual_run_id}.json"
    result_path.write_text(json.dumps(bundle, indent=2) + "\n", encoding="utf-8", newline="\n")

    if generate_report:
        from report import render_markdown_report

        report_md = render_markdown_report([bundle])
        report_path = output_dir / f"{actual_run_id}.md"
        report_path.write_text(report_md, encoding="utf-8", newline="\n")
        if not quiet:
            sys.stdout.write(f"\nSaved telemetry: {result_path}\nSaved report:    {report_path}\n")
    elif not quiet:
        sys.stdout.write(f"\nSaved telemetry: {result_path}\n")

    return bundle, result_path


def _parse_csv_list(raw: str, valid: tuple[str, ...], allow_all: bool = False) -> list[str]:
    items = [part.strip() for part in raw.split(",") if part.strip()]
    if allow_all and items == ["all"]:
        return list(valid)
    result: list[str] = []
    for item in items:
        if allow_all and item == "all":
            for v in valid:
                if v not in result:
                    result.append(v)
            continue
        if item not in valid:
            raise argparse.ArgumentTypeError(
                f"Invalid value {item!r}; expected one of {', '.join(valid)}"
            )
        if item not in result:
            result.append(item)
    if not result:
        raise argparse.ArgumentTypeError("List cannot be empty")
    return result


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="run_eval.py",
        description="Automated A/B/C AI agent evaluation harness for weavr (S1–S6).",
    )
    parser.add_argument(
        "--scenarios",
        default="all",
        help="Comma-separated scenario IDs (S1..S6) or 'all' (default: all).",
    )
    parser.add_argument(
        "--arms",
        default="A,B,C",
        help="Comma-separated experimental arms from A,B,C (default: A,B,C).",
    )
    parser.add_argument(
        "--runs",
        type=int,
        default=3,
        help="Number of repeated trials per (scenario, arm) (default: 3).",
    )
    parser.add_argument(
        "--agent",
        choices=("claude", "codex", "gemini", "agy", "mock"),
        default="claude",
        help="Headless coding agent adapter (default: claude; use 'mock' for offline testing).",
    )
    parser.add_argument(
        "--model",
        default=None,
        help="Model identifier passed to the agent CLI (e.g. sonnet, opus, o4-mini).",
    )
    parser.add_argument(
        "--weavr",
        default=None,
        help="Path to weavr binary (defaults to target/debug/weavr, target/release/weavr, or PATH).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=DEFAULT_RESULTS_DIR,
        help="Directory for JSON telemetry & Markdown reports (default: evals/results).",
    )
    parser.add_argument(
        "--run-id",
        default=None,
        help="Explicit run ID (default: UTC timestamp + agent + model).",
    )
    parser.add_argument(
        "--timeout",
        type=int,
        default=300,
        help="Per-trial timeout in seconds (default: 300).",
    )
    parser.add_argument(
        "--keep-workspaces",
        action="store_true",
        help="Keep materialized scenario workspaces under output-dir for post-mortem inspection.",
    )
    parser.add_argument(
        "--no-report",
        action="store_true",
        help="Skip generating the companion Markdown report after the run.",
    )
    parser.add_argument(
        "--pricing-file",
        type=Path,
        default=None,
        help="Optional JSON file mapping model prefix -> {input, cache_read, cache_creation, output} USD/1M tokens.",
    )
    parser.add_argument(
        "--permission-mode",
        default="bypassPermissions",
        help="Permission mode for the Claude adapter (default: bypassPermissions).",
    )
    parser.add_argument(
        "--mock-profile",
        choices=("realistic", "failing", "drift", "stale_hash"),
        default="realistic",
        help="Behavior profile for `--agent mock` (default: realistic).",
    )
    parser.add_argument(
        "--extra-arg",
        action="append",
        default=[],
        help="Additional CLI argument forwarded to the agent binary (repeatable).",
    )
    parser.add_argument(
        "--workers",
        type=int,
        default=1,
        help="Maximum number of isolated trials to run concurrently (default: 1).",
    )
    parser.add_argument(
        "--quiet",
        action="store_true",
        help="Suppress progress logging.",
    )
    args = parser.parse_args(argv)
    if args.runs < 1:
        parser.error("--runs must be >= 1")
    if args.workers < 1:
        parser.error("--workers must be >= 1")
    args.scenarios = _parse_csv_list(args.scenarios, SCENARIO_ORDER, allow_all=True)
    args.arms = _parse_csv_list(args.arms.upper(), VALID_ARMS, allow_all=False)
    return args


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        pricing_table = None
        if args.pricing_file is not None:
            pricing_table = json.loads(args.pricing_file.read_text(encoding="utf-8"))

        run_evaluation(
            scenarios=args.scenarios,
            arms=args.arms,
            runs=args.runs,
            agent=args.agent,
            model=args.model,
            weavr_bin=args.weavr,
            output_dir=args.output_dir,
            run_id=args.run_id,
            timeout_seconds=args.timeout,
            keep_workspaces=args.keep_workspaces,
            generate_report=not args.no_report,
            pricing_table=pricing_table,
            permission_mode=args.permission_mode,
            mock_profile=args.mock_profile,
            extra_args=args.extra_arg,
            workers=args.workers,
            quiet=args.quiet,
        )
    except (OSError, ValueError, RuntimeError, json.JSONDecodeError) as exc:
        sys.stderr.write(f"ERROR: {exc}\n")
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
