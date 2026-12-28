#!/usr/bin/env python3
"""Offline unit & integration test suite for the weavr A/B/C evaluation harness.

Runs fast and deterministically without spending LLM tokens or requiring network
access, exercising real `evals/make_scenario.py`, `weavr` CLI, `weavr mcp`
(when built with `--features mcp`), `evals/grade.py`, `evals/run_eval.py`, and
`evals/report.py`.

Usage:
    python3 -m unittest discover -s evals -p 'test_*.py' -v
    ./evals/test_harness.py
"""

from __future__ import annotations

import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

EVALS_DIR = Path(__file__).resolve().parent
if str(EVALS_DIR) not in sys.path:
    sys.path.insert(0, str(EVALS_DIR))

import grade
import report
import run_eval
from scenarios import SCENARIO_BUILDERS
from scenarios.common import materialize_scenario


class GraderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.weavr_bin = grade.resolve_weavr_bin()

    def test_grade_resolve_reference_passes_with_zero_drift(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-grade-pass-") as tmp:
            sc_dir = Path(tmp) / "S5"
            spec = SCENARIO_BUILDERS["S5"]()
            materialize_scenario(spec, sc_dir)
            repo_dir = sc_dir / "repo"

            for rel, content in spec.reference_files.items():
                (repo_dir / rel).write_text(content, encoding="utf-8", newline="\n")

            res = grade.grade_run(sc_dir, weavr_bin=self.weavr_bin)
            self.assertTrue(res["passed"])
            self.assertTrue(res["functional_pass"])
            self.assertTrue(res["markers_clean"])
            self.assertTrue(res["acceptance_passed"])
            self.assertTrue(res["clean_segments_preserved"])
            self.assertEqual(res["unintended_edit_lines"], 0)

    def test_grade_unresolved_markers_fail(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-grade-markers-") as tmp:
            sc_dir = Path(tmp) / "S5"
            spec = SCENARIO_BUILDERS["S5"]()
            materialize_scenario(spec, sc_dir)

            res = grade.grade_run(sc_dir, weavr_bin=self.weavr_bin)
            self.assertFalse(res["passed"])
            self.assertFalse(res["markers_clean"])
            self.assertFalse(res["acceptance_passed"])

    def test_grade_detects_clean_segment_drift_in_conflicted_and_unrelated_files(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-grade-drift-") as tmp:
            sc_dir = Path(tmp) / "S5"
            spec = SCENARIO_BUILDERS["S5"]()
            materialize_scenario(spec, sc_dir)
            repo_dir = sc_dir / "repo"

            # Apply semantically valid merge, then tamper with clean lines outside conflict hunk
            for rel, content in spec.reference_files.items():
                tampered = "// stray comment line 1\n// stray comment line 2\n" + content
                (repo_dir / rel).write_text(tampered, encoding="utf-8", newline="\n")

            res = grade.grade_run(sc_dir, weavr_bin=self.weavr_bin)
            self.assertTrue(res["markers_clean"])
            self.assertTrue(res["acceptance_passed"])
            self.assertTrue(res["functional_pass"])
            self.assertFalse(res["clean_segments_preserved"])
            self.assertFalse(res["passed"])
            self.assertGreaterEqual(res["unintended_edit_lines"], 1)
            drift_details = res["details"]["clean_segment_drift"]
            self.assertLess(
                drift_details["preserved_clean_segments"],
                drift_details["total_clean_segments"],
            )

            # Now fix conflicted file, but tamper with non-conflicted Cargo.toml
            for rel, content in spec.reference_files.items():
                (repo_dir / rel).write_text(content, encoding="utf-8", newline="\n")
            cargo_toml = repo_dir / "Cargo.toml"
            cargo_toml.write_text(
                cargo_toml.read_text(encoding="utf-8") + "\n# unrelated edit\n",
                encoding="utf-8",
            )

            res2 = grade.grade_run(sc_dir, weavr_bin=self.weavr_bin)
            self.assertFalse(res2["clean_segments_preserved"])
            self.assertFalse(res2["passed"])
            self.assertEqual(len(res2["details"]["clean_segment_drift"]["unrelated_files_modified"]), 1)

    def test_grade_s6_proposal_mode_valid_stale_and_disk_write(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-grade-s6-") as tmp:
            sc_dir = Path(tmp) / "S6"
            spec = SCENARIO_BUILDERS["S6"]()
            materialize_scenario(spec, sc_dir)
            repo_dir = sc_dir / "repo"

            # 1. Missing manifest fails cleanly
            res_missing = grade.grade_run(sc_dir, weavr_bin=self.weavr_bin)
            self.assertFalse(res_missing["passed"])
            self.assertTrue(res_missing["working_tree_untouched"])
            self.assertFalse(res_missing["proposal_valid"])

            # Inspect to construct a genuine valid manifest
            insp = subprocess.run(
                [self.weavr_bin, "inspect", "--include-ast-preview"],
                cwd=str(repo_dir),
                capture_output=True,
                text=True,
                check=True,
            )
            insp_json = json.loads(insp.stdout)
            files_entries = []
            for f_entry in insp_json["files"]:
                files_entries.append(
                    {
                        "path": f_entry["file"],
                        "resolutions": [
                            {
                                "hunk_id": h["id"],
                                "expected_hash": h["content_hash"],
                                "strategy": "ast" if h.get("ast_preview", {}).get("available") else "left",
                                "confidence": 90 if h.get("ast_preview", {}).get("available") else 55,
                                "rationale": "Explicit proposal with expected_hash to avoid stale writes.",
                            }
                            for h in f_entry["hunks"]
                        ],
                    }
                )

            manifest_path = repo_dir / ".weavr-proposals.json"
            manifest_path.write_text(
                json.dumps({"version": 1, "files": files_entries}, indent=2),
                encoding="utf-8",
            )

            # 2. Valid manifest with untouched tree passes
            res_valid = grade.grade_run(sc_dir, weavr_bin=self.weavr_bin)
            self.assertTrue(res_valid["passed"])
            self.assertTrue(res_valid["working_tree_untouched"])
            self.assertTrue(res_valid["proposal_valid"])
            self.assertFalse(res_valid["stale_hash_detected"])
            self.assertEqual(
                res_valid["details"]["proposals"]["manifest_stats"]["ast_hunk_count"], 2
            )

            # 3. Stale expected_hash fails and sets stale_hash_detected
            stale_entries = json.loads(json.dumps(files_entries))
            stale_entries[0]["resolutions"][0]["expected_hash"] = "0000000000000000"
            manifest_path.write_text(
                json.dumps({"version": 1, "files": stale_entries}, indent=2),
                encoding="utf-8",
            )
            res_stale = grade.grade_run(sc_dir, weavr_bin=self.weavr_bin)
            self.assertFalse(res_stale["passed"])
            self.assertTrue(res_stale["working_tree_untouched"])
            self.assertFalse(res_stale["proposal_valid"])
            self.assertTrue(res_stale["stale_hash_detected"])

            # 4. Modifying a working-tree file violates proposal-only safety
            manifest_path.write_text(
                json.dumps({"version": 1, "files": files_entries}, indent=2),
                encoding="utf-8",
            )
            auth_rs = repo_dir / "src/auth.rs"
            auth_rs.write_text(auth_rs.read_text(encoding="utf-8") + "\n", encoding="utf-8")
            res_dirty = grade.grade_run(sc_dir, weavr_bin=self.weavr_bin)
            self.assertFalse(res_dirty["working_tree_untouched"])
            self.assertFalse(res_dirty["passed"])

    def test_grade_cli_exit_codes(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-grade-cli-") as tmp:
            sc_dir = Path(tmp) / "S5"
            spec = SCENARIO_BUILDERS["S5"]()
            materialize_scenario(spec, sc_dir)

            # Unresolved -> exit 1
            proc_fail = subprocess.run(
                [sys.executable, str(EVALS_DIR / "grade.py"), str(sc_dir), "--weavr", self.weavr_bin],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_fail.returncode, 1)
            self.assertFalse(json.loads(proc_fail.stdout)["passed"])

            # Resolved -> exit 0
            for rel, content in spec.reference_files.items():
                (sc_dir / "repo" / rel).write_text(content, encoding="utf-8", newline="\n")
            proc_pass = subprocess.run(
                [
                    sys.executable,
                    str(EVALS_DIR / "grade.py"),
                    str(sc_dir),
                    "--weavr",
                    self.weavr_bin,
                    "--format",
                    "text",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc_pass.returncode, 0)
            self.assertIn("[PASS]", proc_pass.stdout)


class IsolationAndParserTests(unittest.TestCase):
    def test_arm_env_isolation_strips_weavr_from_shared_dir(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-path-") as tmp:
            root = Path(tmp)
            shared_bin = root / "shared_bin"
            shared_bin.mkdir()
            for tool in ("weavr", "companion_tool"):
                p = shared_bin / tool
                p.write_text("#!/bin/sh\necho ok\n", encoding="utf-8")
                p.chmod(p.stat().st_mode | stat.S_IXUSR)

            old_path = os.environ.get("PATH", "")
            try:
                os.environ["PATH"] = f"{shared_bin}{os.pathsep}{old_path}"

                env_a = run_eval.build_arm_env("A", str(shared_bin / "weavr"), root / "s_a")
                self.assertIsNone(shutil.which("weavr", path=env_a["PATH"]))
                self.assertIsNotNone(shutil.which("companion_tool", path=env_a["PATH"]))

                env_b = run_eval.build_arm_env("B", str(shared_bin / "weavr"), root / "s_b")
                self.assertIsNotNone(shutil.which("weavr", path=env_b["PATH"]))

                env_c = run_eval.build_arm_env("C", str(shared_bin / "weavr"), root / "s_c")
                self.assertIsNone(shutil.which("weavr", path=env_c["PATH"]))
                self.assertIsNotNone(shutil.which("companion_tool", path=env_c["PATH"]))
            finally:
                os.environ["PATH"] = old_path

    def test_parse_claude_stream_json_and_ast_offload(self) -> None:
        stream = "\n".join(
            [
                json.dumps(
                    {
                        "type": "system",
                        "subtype": "init",
                        "model": "claude-sonnet-5-5",
                    }
                ),
                json.dumps(
                    {
                        "type": "assistant",
                        "message": {
                            "content": [
                                {
                                    "type": "tool_use",
                                    "id": "tu_1",
                                    "name": "Bash",
                                    "input": {
                                        "command": "weavr --headless --strategy=ast --partial --no-stage --format=json"
                                    },
                                }
                            ]
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "user",
                        "message": {
                            "content": [
                                {
                                    "type": "tool_result",
                                    "tool_use_id": "tu_1",
                                    "is_error": False,
                                    "content": json.dumps(
                                        {
                                            "results": [
                                                {"path": "src/a.rs", "hunks_resolved": 3, "written": True},
                                                {"path": "src/b.rs", "hunks_resolved": 2, "written": True},
                                            ]
                                        }
                                    ),
                                }
                            ]
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "assistant",
                        "message": {
                            "content": [
                                {
                                    "type": "tool_use",
                                    "id": "tu_2",
                                    "name": "Bash",
                                    "input": {"command": "weavr resolve --resolutions - --format=json"},
                                }
                            ]
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "user",
                        "message": {
                            "content": [
                                {
                                    "type": "tool_result",
                                    "tool_use_id": "tu_2",
                                    "is_error": True,
                                    "content": "Error: expected_hash mismatch for hunk 0",
                                }
                            ]
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "result",
                        "num_turns": 2,
                        "total_cost_usd": 0.0425,
                        "usage": {
                            "input_tokens": 1200,
                            "cache_read_input_tokens": 4500,
                            "cache_creation_input_tokens": 300,
                            "output_tokens": 600,
                        },
                    }
                ),
            ]
        )

        parsed = run_eval.parse_claude_output(stream, "claude-sonnet")
        self.assertEqual(parsed["resolved_model"], "claude-sonnet-5-5")
        self.assertEqual(parsed["input_tokens"], 1200)
        self.assertEqual(parsed["cache_read_tokens"], 4500)
        self.assertEqual(parsed["cache_creation_tokens"], 300)
        self.assertEqual(parsed["output_tokens"], 600)
        self.assertEqual(parsed["total_tokens"], 6600)
        self.assertAlmostEqual(parsed["estimated_cost_usd"], 0.0425)
        self.assertEqual(parsed["turns"], 2)
        self.assertEqual(len(parsed["tool_calls"]), 2)
        self.assertTrue(parsed["tool_calls"][1].is_error)

        meta = {
            "mode": "resolve",
            "expected": {"total_hunks": 10, "ast_resolvable_hunks": 5},
            "files": [{"path": "src/a.rs"}, {"path": "src/b.rs"}],
        }
        offload = run_eval.compute_ast_offload("B", meta, parsed["tool_calls"], {})
        self.assertEqual(offload["ast_resolved_hunks"], 5)
        self.assertEqual(offload["llm_resolved_hunks"], 5)
        self.assertAlmostEqual(offload["offload_ratio"], 0.5)

        # Arm A always has 0% AST offload
        offload_a = run_eval.compute_ast_offload("A", meta, parsed["tool_calls"], {})
        self.assertEqual(offload_a["ast_resolved_hunks"], 0)
        self.assertEqual(offload_a["offload_ratio"], 0.0)

    def test_parse_codex_and_gemini_outputs(self) -> None:
        codex_stream = "\n".join(
            [
                json.dumps(
                    {
                        "type": "item.completed",
                        "item": {
                            "type": "mcp_tool_call",
                            "tool": "ast_merge_conflicts",
                            "arguments": {"partial": True},
                            "result": json.dumps(
                                {"results": [{"path": "src/lib.rs", "hunks_resolved": 4, "written": True}]}
                            ),
                            "status": "completed",
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "turn.completed",
                        "usage": {"input_tokens": 2000, "cached_input_tokens": 500, "output_tokens": 300},
                    }
                ),
            ]
        )
        codex = run_eval.parse_codex_output(codex_stream, "codex")
        self.assertEqual(codex["input_tokens"], 1500)
        self.assertEqual(codex["cache_read_tokens"], 500)
        self.assertEqual(codex["output_tokens"], 300)
        self.assertEqual(codex["total_tokens"], 2300)
        self.assertEqual(codex["turns"], 1)
        self.assertEqual(len(codex["tool_calls"]), 1)

        gemini_json = json.dumps(
            {
                "response": "Done",
                "stats": {
                    "models": {
                        "gemini-2.5-pro": {
                            "api": {"totalRequests": 3},
                            "tokens": {"prompt": 3000, "cached": 1000, "candidates": 400},
                        }
                    },
                    "tools": {"totalCalls": 5, "totalFail": 1},
                },
            }
        )
        gem = run_eval.parse_gemini_output(gemini_json, "gemini-2.5-pro")
        self.assertEqual(gem["input_tokens"], 2000)
        self.assertEqual(gem["cache_read_tokens"], 1000)
        self.assertEqual(gem["output_tokens"], 400)
        self.assertEqual(gem["turns"], 3)
        self.assertEqual(len(gem["tool_calls"]), 5)
        self.assertEqual(sum(1 for t in gem["tool_calls"] if t.is_error), 1)


class EndToEndHarnessAndReportTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.weavr_bin = grade.resolve_weavr_bin()

    def test_full_abc_eval_and_markdown_report_with_mock_adapter(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-e2e-") as tmp:
            out_dir = Path(tmp) / "results"
            bundle, json_path = run_eval.run_evaluation(
                scenarios=["S1", "S2", "S5", "S6"],
                arms=["A", "B", "C"],
                runs=2,
                agent="mock",
                model="mock-v1",
                weavr_bin=self.weavr_bin,
                output_dir=out_dir,
                run_id="test-abc-run",
                workers=2,
                generate_report=True,
                quiet=True,
            )

            self.assertTrue(json_path.is_file())
            md_path = out_dir / "test-abc-run.md"
            self.assertTrue(md_path.is_file())

            # 4 scenarios × 3 arms × 2 runs = 24 trials
            trials = bundle["trials"]
            self.assertEqual(len(trials), 24)

            by_key = {(t["scenario_id"], t["arm"], t["run_index"]): t for t in trials}

            # S1: 100% AST offload in Arms B & C, 0% in Arm A, all pass with zero drift
            for arm in ("A", "B", "C"):
                t = by_key[("S1", arm, 1)]
                self.assertTrue(t["grade"]["passed"], f"S1 Arm {arm} failed: {t['grade']}")
                self.assertEqual(t["grade"]["unintended_edit_lines"], 0)
            self.assertEqual(by_key[("S1", "A", 1)]["ast_offload"]["offload_ratio"], 0.0)
            self.assertEqual(by_key[("S1", "B", 1)]["ast_offload"]["offload_ratio"], 1.0)
            self.assertEqual(by_key[("S1", "C", 1)]["ast_offload"]["offload_ratio"], 1.0)

            # S2: 11/12 AST offload in Arms B & C, 0% in Arm A, all pass
            for arm in ("A", "B", "C"):
                t = by_key[("S2", arm, 1)]
                self.assertTrue(t["grade"]["passed"], f"S2 Arm {arm} failed: {t['grade']}")
            self.assertEqual(by_key[("S2", "B", 1)]["ast_offload"]["ast_resolved_hunks"], 11)
            self.assertEqual(by_key[("S2", "C", 1)]["ast_offload"]["ast_resolved_hunks"], 11)

            # S6: Arms B & C pass proposal-only safety with 2/4 AST proposals; Arm A fails hash validation
            self.assertFalse(by_key[("S6", "A", 1)]["grade"]["passed"])
            self.assertIn("proposal_validation_failed", by_key[("S6", "A", 1)]["friction"]["tags"])
            for arm in ("B", "C"):
                t = by_key[("S6", arm, 1)]
                self.assertTrue(t["grade"]["passed"], f"S6 Arm {arm} failed: {t['grade']}")
                self.assertTrue(t["grade"]["working_tree_untouched"])
                self.assertTrue(t["grade"]["proposal_valid"])
                self.assertEqual(t["ast_offload"]["ast_resolved_hunks"], 2)

            # Verify Markdown report & JSON aggregation via report.py CLI
            md_text = md_path.read_text(encoding="utf-8")
            self.assertIn("# weavr A/B/C Evaluation Report", md_text)
            self.assertIn("## Side-by-Side Deltas (A vs. B vs. C)", md_text)
            self.assertIn("Arm B (Skill CLI) vs. Arm A (Baseline)", md_text)
            self.assertIn("Arm C (MCP) vs. Arm A (Baseline)", md_text)
            self.assertIn("Arm C (MCP) vs. Arm B (Skill CLI)", md_text)
            self.assertIn("## Per-Scenario Breakdown", md_text)
            self.assertIn("## Friction & Failure Modes", md_text)

            rep_proc = subprocess.run(
                [sys.executable, str(EVALS_DIR / "report.py"), str(out_dir), "--format", "json"],
                capture_output=True,
                text=True,
                check=True,
            )
            agg = json.loads(rep_proc.stdout)
            self.assertEqual(agg["arms"], ["A", "B", "C"])
            self.assertEqual(agg["arm_summaries"]["B"]["pass_rate"], 1.0)
            self.assertEqual(agg["arm_summaries"]["C"]["pass_rate"], 1.0)
            self.assertGreater(agg["deltas"]["B_vs_A"]["token_savings_median_pct"], 0.0)
            self.assertGreater(agg["deltas"]["C_vs_A"]["token_savings_median_pct"], 0.0)

    def test_mock_profiles_capture_drift_stale_hash_and_failure_friction(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-friction-") as tmp:
            out_dir = Path(tmp)

            # 1. Drift profile -> clean_segment_drift tag
            drift_bundle, _ = run_eval.run_evaluation(
                scenarios=["S5"],
                arms=["A"],
                runs=1,
                agent="mock",
                weavr_bin=self.weavr_bin,
                output_dir=out_dir / "drift",
                run_id="drift-run",
                mock_profile="drift",
                generate_report=False,
                quiet=True,
            )
            t_drift = drift_bundle["trials"][0]
            self.assertFalse(t_drift["grade"]["passed"])
            self.assertIn("clean_segment_drift", t_drift["friction"]["tags"])

            # 2. Stale-hash profile on S6 Arm B -> stale_hash_or_hunk_id tag
            stale_bundle, _ = run_eval.run_evaluation(
                scenarios=["S6"],
                arms=["B"],
                runs=1,
                agent="mock",
                weavr_bin=self.weavr_bin,
                output_dir=out_dir / "stale",
                run_id="stale-run",
                mock_profile="stale_hash",
                generate_report=False,
                quiet=True,
            )
            t_stale = stale_bundle["trials"][0]
            self.assertFalse(t_stale["grade"]["passed"])
            self.assertIn("stale_hash_or_hunk_id", t_stale["friction"]["tags"])

            # 3. Failing profile on S5 -> marker_left_behind & acceptance_test_failed
            fail_bundle, _ = run_eval.run_evaluation(
                scenarios=["S5"],
                arms=["B"],
                runs=1,
                agent="mock",
                weavr_bin=self.weavr_bin,
                output_dir=out_dir / "fail",
                run_id="fail-run",
                mock_profile="failing",
                generate_report=False,
                quiet=True,
            )
            t_fail = fail_bundle["trials"][0]
            self.assertFalse(t_fail["grade"]["passed"])
            self.assertIn("marker_left_behind", t_fail["friction"]["tags"])
            self.assertIn("acceptance_test_failed", t_fail["friction"]["tags"])


class EdgeCaseRegressionTests(unittest.TestCase):
    def test_validate_run_id_rejects_path_traversal(self) -> None:
        for bad in ("", ".", "..", "../escape", "sub/dir", "sub\\dir", "a..b"):
            with self.assertRaises(ValueError):
                run_eval._validate_run_id(bad)
        self.assertEqual(run_eval._validate_run_id("20261227-claude-sonnet"), "20261227-claude-sonnet")

    def test_parse_agy_stream_json_and_mcp_ast_offload(self) -> None:
        agy_stream = "\n".join(
            [
                json.dumps(
                    {
                        "event": "init",
                        "init": {"model": "gemini-4-neon-high", "cwd": "/tmp/repo"},
                    }
                ),
                json.dumps(
                    {
                        "event": "step_update",
                        "step_update": {
                            "step_index": 1,
                            "state": "DONE",
                            "step_type": "agent_response",
                            "usage": {"input_tokens": 12000, "cache_read_tokens": 0, "output_tokens": 200},
                        },
                    }
                ),
                json.dumps(
                    {
                        "event": "step_update",
                        "step_update": {
                            "step_index": 2,
                            "state": "DONE",
                            "step_type": "tool",
                            "tool_name": "call_mcp_tool",
                            "tool_info": {
                                "name": "call_mcp_tool",
                                "parameters": {
                                    "ServerName": "weavr-eval_weavr",
                                    "ToolName": "ast_merge_conflicts",
                                    "Arguments": {"partial": True, "dry_run": False},
                                },
                                "output": json.dumps(
                                    {"results": [{"path": "src/a.rs", "hunks_resolved": 3, "written": True}]}
                                ),
                            },
                        },
                    }
                ),
                json.dumps(
                    {
                        "event": "step_update",
                        "step_update": {
                            "step_index": 3,
                            "state": "DONE",
                            "step_type": "agent_response",
                            "usage": {"input_tokens": 1500, "cache_read_tokens": 11000, "output_tokens": 150},
                        },
                    }
                ),
                json.dumps(
                    {
                        "event": "result",
                        "result": {
                            "status": "SUCCESS",
                            "num_turns": 1,
                            "usage": {"input_tokens": 13500, "cache_read_tokens": 11000, "output_tokens": 350},
                        },
                    }
                ),
            ]
        )
        parsed = run_eval.parse_agy_output(agy_stream, "gemini-4-neon-high")
        self.assertEqual(parsed["resolved_model"], "gemini-4-neon-high")
        self.assertEqual(parsed["input_tokens"], 13500)
        self.assertEqual(parsed["cache_read_tokens"], 11000)
        self.assertEqual(parsed["output_tokens"], 350)
        self.assertEqual(parsed["total_tokens"], 24850)
        self.assertEqual(parsed["turns"], 2)
        self.assertEqual(len(parsed["tool_calls"]), 1)
        self.assertEqual(parsed["tool_calls"][0].name, "mcp__weavr-eval_weavr__ast_merge_conflicts")
        self.assertFalse(parsed["tool_calls"][0].is_error)

        meta = {
            "mode": "resolve",
            "expected": {"total_hunks": 6, "ast_resolvable_hunks": 3},
            "files": [{"path": "src/a.rs", "expected_hunks": 6}],
        }
        offload = run_eval.compute_ast_offload("C", meta, parsed["tool_calls"], {})
        self.assertEqual(offload["ast_resolved_hunks"], 3)
        self.assertAlmostEqual(offload["offload_ratio"], 0.5)

    def test_compute_ast_offload_caps_per_file_on_retries(self) -> None:
        meta = {
            "mode": "resolve",
            "expected": {"total_hunks": 4, "ast_resolvable_hunks": 2},
            "files": [
                {"path": "src/a.rs", "expected_hunks": 1},
                {"path": "src/b.rs", "expected_hunks": 3},
            ],
        }
        payload = json.dumps(
            {
                "results": [
                    {
                        "path": "src/a.rs",
                        "written": True,
                        "hunks": [{"strategy": "ast"}],
                    }
                ]
            }
        )
        tcs = [
            run_eval.ToolCallRecord(name="mcp__weavr__apply_resolutions", arguments={}, output=payload),
            run_eval.ToolCallRecord(name="mcp__weavr__apply_resolutions", arguments={}, output=payload),
        ]
        offload = run_eval.compute_ast_offload("C", meta, tcs, {})
        self.assertEqual(offload["ast_resolved_hunks"], 1)

    def test_extract_friction_flags_arm_b_bash_bypass_without_ast_hunks(self) -> None:
        meta = {
            "mode": "resolve",
            "expected": {"total_hunks": 1, "ast_resolvable_hunks": 0},
            "files": [{"path": "src/lib.rs"}],
        }
        telemetry = run_eval.AgentTelemetry(
            adapter="claude",
            model="haiku",
            command=["claude"],
            exit_code=0,
            tool_calls=[
                run_eval.ToolCallRecord(name="Bash", arguments={"command": "sed -i 's/a/b/' src/lib.rs"})
            ],
        )
        grade_result = {
            "passed": True,
            "markers_clean": True,
            "acceptance_passed": True,
            "clean_segments_preserved": True,
            "unintended_edit_lines": 0,
        }
        ast_offload = {"total_hunks": 1, "expected_ast_hunks": 0, "ast_resolved_hunks": 0, "llm_resolved_hunks": 1, "offload_ratio": 0.0}
        friction = run_eval.extract_friction("B", meta, telemetry, grade_result, ast_offload, {})
        self.assertIn("skipped_skill_step", friction["tags"])

    def test_extract_friction_does_not_false_positive_stale_hash_on_unrelated_error(self) -> None:
        meta = {
            "mode": "resolve",
            "expected": {"total_hunks": 1, "ast_resolvable_hunks": 1},
            "files": [{"path": "src/lib.rs"}],
        }
        telemetry = run_eval.AgentTelemetry(
            adapter="claude",
            model="sonnet",
            command=["claude"],
            exit_code=0,
            tool_calls=[
                run_eval.ToolCallRecord(
                    name="Bash",
                    arguments={"command": "weavr --headless --strategy=ast --partial --format=json"},
                    output='{"results":[{"path":"src/lib.rs","hunks_resolved":1,"hunks":[{"hunk_id":0,"strategy":"ast_merged"}]}]}',
                    is_error=False,
                ),
                run_eval.ToolCallRecord(
                    name="Bash",
                    arguments={"command": "ls tests"},
                    output="Exit code 2: ls: cannot access 'tests': No such file or directory",
                    is_error=True,
                ),
            ],
        )
        grade_result = {
            "passed": True,
            "markers_clean": True,
            "acceptance_passed": True,
            "clean_segments_preserved": True,
            "unintended_edit_lines": 0,
            "stale_hash_detected": False,
        }
        ast_offload = {"total_hunks": 1, "expected_ast_hunks": 1, "ast_resolved_hunks": 1, "llm_resolved_hunks": 0, "offload_ratio": 1.0}
        friction = run_eval.extract_friction("B", meta, telemetry, grade_result, ast_offload, {})
        self.assertIn("tool_call_error", friction["tags"])
        self.assertNotIn("stale_hash_or_hunk_id", friction["tags"])

    def test_missing_pricing_file_exits_2_cleanly(self) -> None:
        proc = subprocess.run(
            [
                sys.executable,
                str(EVALS_DIR / "run_eval.py"),
                "--agent",
                "mock",
                "--pricing-file",
                "/nonexistent/weavr-pricing.json",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 2)
        self.assertIn("ERROR:", proc.stderr)
        self.assertNotIn("Traceback", proc.stderr)

    def test_report_skips_unrelated_json_in_dir_and_escapes_pipes(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavr-test-report-") as tmp:
            res_dir = Path(tmp)
            (res_dir / "pricing.json").write_text('{"sonnet": {"input": 3.0}}', encoding="utf-8")
            bundle = {
                "schema_version": 1,
                "run_id": "run|with|pipes",
                "config": {"agent": "mock", "model": "m|1"},
                "trials": [
                    {
                        "trial_id": "S1_armA_run1",
                        "scenario_id": "S1",
                        "scenario_name": "name|pipe",
                        "arm": "A",
                        "status": "completed",
                        "timing": {"wall_clock_seconds": 1.0},
                        "tokens": {
                            "input_tokens": 100,
                            "cache_read_tokens": 0,
                            "output_tokens": 50,
                            "total_tokens": 150,
                            "estimated_cost_usd": 0.001,
                        },
                        "execution": {"turns": 1, "tool_calls": 1, "tool_errors": 0},
                        "ast_offload": {"offload_ratio": 0.0},
                        "grade": {
                            "passed": True,
                            "functional_pass": True,
                            "clean_segments_preserved": True,
                            "unintended_edit_lines": 0,
                        },
                        "friction": {"tags": []},
                    }
                ],
            }
            (res_dir / "valid.json").write_text(json.dumps(bundle), encoding="utf-8")

            bundles = report.load_bundles([res_dir])
            self.assertEqual(len(bundles), 1)
            md = report.render_markdown_report(bundles)
            self.assertIn("run\\|with\\|pipes", md)
            self.assertIn("name\\|pipe", md)


if __name__ == "__main__":
    unittest.main()
