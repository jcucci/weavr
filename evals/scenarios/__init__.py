"""Scenario registry for deterministic weavr sample-merge evaluation corpus (S1–S6)."""

from __future__ import annotations

from collections.abc import Callable

from .common import ScenarioSpec
from .s1_pure_ast import build_s1
from .s2_mixed import build_s2
from .s3_large_file import build_s3
from .s4_jj_native import build_s4
from .s5_tiny_control import build_s5
from .s6_high_risk import build_s6

SCENARIO_BUILDERS: dict[str, Callable[[], ScenarioSpec]] = {
    "S1": build_s1,
    "S2": build_s2,
    "S3": build_s3,
    "S4": build_s4,
    "S5": build_s5,
    "S6": build_s6,
}

SCENARIO_ORDER: tuple[str, ...] = ("S1", "S2", "S3", "S4", "S5", "S6")
