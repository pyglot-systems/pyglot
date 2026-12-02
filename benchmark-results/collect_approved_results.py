#!/usr/bin/env python3
"""Collect only the approved Criterion runs into checked-in JSON."""

from datetime import datetime, timezone
import json
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parents[1]
CRITERION = ROOT / "target" / "criterion" / "approved-parser-paths"
RESULTS = ROOT / "benchmark-results"
BASE_REVISION = "0d102b2a5e2b7244238b15698ea0fd1df1e366b4"
SOURCE_REVISION = "27a8ae9ee251adc043623f1b93af5ac6b4e98a1c"
SOURCE_CHANGE_ID = "nrlonumqnqlszpsstywsuqqzuxrkupvr"
RUNS = ("run-01", "run-02", "run-03")
WORKLOADS = {
    "json-small": {"token_count": 11, "shape": "small object with a two-element array"},
    "json-long": {"token_count": 21, "shape": "object with a six-element mixed array"},
    "json-nested": {"token_count": 15, "shape": "nested arrays and object"},
    "json-list-512": {"token_count": 1025, "shape": "512-element boolean array"},
}
IMPLEMENTATIONS = ("dense-lr", "persistent-arena-elr")

# Captured from Criterion's console output for each independent run. No outliers
# are removed or winsorized; these counts accompany the unmodified raw samples.
OUTLIERS = {
    "run-01": {
        "dense-lr/json-small": {"high_mild": 1, "high_severe": 2},
        "persistent-arena-elr/json-small": {"high_mild": 1, "high_severe": 5},
        "dense-lr/json-long": {"high_mild": 1, "high_severe": 6},
        "persistent-arena-elr/json-long": {"low_mild": 1, "high_severe": 1},
        "dense-lr/json-nested": {"high_severe": 2},
        "persistent-arena-elr/json-nested": {"high_mild": 1, "high_severe": 1},
        "dense-lr/json-list-512": {"high_mild": 2, "high_severe": 1},
        "persistent-arena-elr/json-list-512": {"high_severe": 1},
    },
    "run-02": {
        "dense-lr/json-small": {"high_mild": 1, "high_severe": 6},
        "persistent-arena-elr/json-small": {},
        "dense-lr/json-long": {"high_mild": 1, "high_severe": 1},
        "persistent-arena-elr/json-long": {},
        "dense-lr/json-nested": {"high_severe": 3},
        "persistent-arena-elr/json-nested": {"high_mild": 3},
        "dense-lr/json-list-512": {"low_severe": 3, "high_mild": 1},
        "persistent-arena-elr/json-list-512": {"high_mild": 4},
    },
    "run-03": {
        "dense-lr/json-small": {"low_mild": 2, "high_mild": 1, "high_severe": 2},
        "persistent-arena-elr/json-small": {"high_mild": 1, "high_severe": 1},
        "dense-lr/json-long": {},
        "persistent-arena-elr/json-long": {},
        "dense-lr/json-nested": {},
        "persistent-arena-elr/json-nested": {"high_mild": 1, "high_severe": 1},
        "dense-lr/json-list-512": {"high_mild": 1, "high_severe": 1},
        "persistent-arena-elr/json-list-512": {"high_mild": 2},
    },
}
COMMANDS = [
    "taskset -c 2 cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- --noplot --save-baseline run-01",
    "taskset -c 2 cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- --noplot --save-baseline run-02",
    "taskset -c 2 cargo bench -p pyglot --features backend-bench-unprofiled --bench approved_parser_paths -- --noplot --save-baseline run-03",
]


def read_json(path: Path):
    with path.open(encoding="utf-8") as source:
        return json.load(source)


def dump_json(path: Path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="\n") as output:
        json.dump(value, output, indent=2, ensure_ascii=False, sort_keys=True)
        output.write("\n")


def main():
    raw_entries = []
    lookup = {}
    for workload, definition in WORKLOADS.items():
        for implementation in IMPLEMENTATIONS:
            benchmark_key = f"{implementation}/{workload}"
            directory = f"{implementation}_{workload}"
            for run in RUNS:
                base = CRITERION / directory / run
                entry = {
                    "workload": workload,
                    "implementation": implementation,
                    "run": run,
                    "criterion_outliers": OUTLIERS[run][benchmark_key],
                    "benchmark": read_json(base / "benchmark.json"),
                    "sample": read_json(base / "sample.json"),
                    "estimates": read_json(base / "estimates.json"),
                    "tukey": read_json(base / "tukey.json"),
                }
                if len(entry["sample"]["iters"]) != 30 or len(entry["sample"]["times"]) != 30:
                    raise ValueError(f"expected 30 Criterion observations in {base}")
                if entry["benchmark"]["full_id"] != f"approved-parser-paths/{benchmark_key}":
                    raise ValueError(f"unexpected benchmark identity in {base}")
                raw_entries.append(entry)
                lookup[(workload, implementation, run)] = entry

    raw = {
        "schema_version": 1,
        "source_revision": SOURCE_REVISION,
        "benchmark_group": "approved-parser-paths",
        "inclusion": {
            "implementations": list(IMPLEMENTATIONS),
            "workloads": list(WORKLOADS),
            "runs": list(RUNS),
            "excluded": [
                "all other LR representation variants",
                "all other snapshot and stack-mode variants",
                "other parser configurations",
            ],
        },
        "criterion_artifacts": raw_entries,
    }
    dump_json(RESULTS / "raw" / "criterion.json", raw)

    workload_summaries = []
    all_ratios = []
    for workload, definition in WORKLOADS.items():
        implementation_summaries = {}
        run_points = {}
        for implementation in IMPLEMENTATIONS:
            points = []
            intervals = []
            outliers = []
            for run in RUNS:
                entry = lookup[(workload, implementation, run)]
                slope = entry["estimates"]["slope"]
                points.append(slope["point_estimate"])
                intervals.append(
                    {
                        "run": run,
                        "confidence_level": slope["confidence_interval"]["confidence_level"],
                        "lower_ns": slope["confidence_interval"]["lower_bound"],
                        "upper_ns": slope["confidence_interval"]["upper_bound"],
                    }
                )
                counts = entry["criterion_outliers"]
                outliers.append(
                    {
                        "run": run,
                        "categories": counts,
                        "total": sum(counts.values()),
                        "sample_count": 30,
                    }
                )
            run_points[implementation] = points
            implementation_summaries[implementation] = {
                "criterion_slope_point_estimates_ns_per_parse": points,
                "median_of_three_run_estimates_ns_per_parse": median(points),
                "observed_three_run_point_estimate_range_ns_per_parse": [min(points), max(points)],
                "criterion_per_run_95_percent_intervals_ns_per_parse": intervals,
                "criterion_reported_outliers": outliers,
            }
        ratios = [
            elr / lr
            for lr, elr in zip(run_points["dense-lr"], run_points["persistent-arena-elr"])
        ]
        all_ratios.extend(ratios)
        workload_summaries.append(
            {
                "name": workload,
                **definition,
                "measurements": implementation_summaries,
                "persistent_arena_over_dense_lr_ratio_by_run": ratios,
                "median_paired_ratio_persistent_arena_over_dense_lr": median(ratios),
                "observed_paired_ratio_range": [min(ratios), max(ratios)],
                "persistent_arena_point_estimate_wins": sum(ratio < 1 for ratio in ratios),
                "paired_repeats": len(ratios),
            }
        )

    all_elr_slower = all(ratio > 1 for ratio in all_ratios)
    summary = {
        "schema_version": 1,
        "result_id": "pyglot-approved-parser-paths-2026-12-02",
        "collected_at_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "source": {
            "repository": "Pyglot core",
            "base_bookmark": "draft",
            "base_revision": BASE_REVISION,
            "benchmark_source_revision": SOURCE_REVISION,
            "revision_kind": "source-equivalent revision",
            "benchmark_source_change_id": SOURCE_CHANGE_ID,
        },
        "command": {
            "exact_repeated_commands": COMMANDS,
            "dependency_lock_precondition": "The recorded commands used the generated root Cargo.lock; the repository ignores that file. Copy benchmark-results/dependency-lock.txt to Cargo.lock before reproducing to restore the exact resolved package versions.",
            "criterion": "0.5.1",
            "cargo_profile": "bench (optimized)",
            "features": ["backend-bench-unprofiled"],
            "sample_size": 30,
            "warm_up_ms": 500,
            "measurement_time_ms": 2000,
            "independent_repetitions": 3,
            "cpu_affinity": "logical CPU 2 via taskset -c 2",
            "benchmark_executable_scope": "only core/benches/approved_parser_paths.rs",
        },
        "environment": {
            "rust_toolchain_channel": "nightly-2026-08-04",
            "rustc": "rustc 1.99.0-nightly (504869653 2026-08-03)",
            "rustc_commit_hash": "504869653f510b279c542e65ccd1ea9710c119ba",
            "cargo": "cargo 1.99.0-nightly (7c83d4cc0 2026-07-29)",
            "target": "x86_64-unknown-linux-gnu",
            "operating_system": "Linux, kernel 7.2.11-zen1-1-zen",
            "cpu_model": "AMD Ryzen 7 7840HS with Radeon 780M Graphics",
            "physical_cores": 8,
            "logical_cpus": 16,
            "cpu_frequency_scaling": {
                "policy": "dynamic scaling enabled",
                "lscpu_scaling_percent_at_capture": 78,
                "reported_min_mhz_at_capture": 419.4210,
                "reported_max_mhz_at_capture": 5137.9038,
            },
            "memory_bytes": 132711727104,
            "post_run_load_average_1_5_15_min": [4.35, 7.39, 7.12],
            "post_run_load_observation": "captured immediately after the third run; shared host, not an isolated benchmark machine",
            "criterion_dependency_lock_sha256": "53055fb9d520fb0eb0ede50af8683d5bb7816d22cabcae6052c75a1dc56a8989",
            "criterion_dependency_lock_archive": "dependency-lock.txt",
        },
        "method": {
            "unit": "nanoseconds per accepted parse",
            "timed_work": "steady-state tokenized recognition only; plan construction, token conversion/allocation, and source construction excluded",
            "dense_lr": "benchmark-only DenseLr1 over the right-linearized JSON reference grammar, using a preallocated u32 token slice",
            "persistent_arena_elr": "production ParserPlan artifact with hidden const mode 1 (persistent-arena snapshots), using a preallocated VecTokenSource reset inside each timed iteration",
            "fixture_acceptance": "each token stream asserted accepted by both runtimes before timing",
            "raw_samples": "Criterion linear sampling raw total nanoseconds and iteration counts preserved without trimming",
            "point_estimate": "Criterion slope point estimate per iteration",
            "uncertainty": "each repetition preserves Criterion's 95% bootstrap confidence interval for its slope; three-repeat range is descriptive only, not a cross-run confidence interval",
            "aggregation": "median of the three per-run Criterion slope point estimates; paired ratios are ELR estimate divided by dense-LR estimate within each run",
        },
        "workloads": workload_summaries,
        "negative_results": {
            "persistent_arena_slower_in_all_paired_repeats": all_elr_slower,
            "paired_comparisons": len(all_ratios),
            "persistent_arena_point_estimate_wins": sum(ratio < 1 for ratio in all_ratios),
            "statement": "Persistent-arena ELR had a higher point estimate than dense LR in all 12 workload/run comparisons; these local results show no persistent-arena runtime win on this fixture set, not a general performance conclusion.",
            "benchmark_failures": 0,
            "additional_implementations_measured": [],
        },
        "limitations": [
            "The dense LR reference and production ELR parser have different automaton/runtime designs and token-source interfaces; this is not an apples-to-apples parser-generator comparison.",
            "The dense LR closure receives a preallocated integer slice; the ELR closure resets a VecTokenSource inside the timed interval, so boundary overhead differs.",
            "All timings are steady-state tokenized recognition; they exclude lexing, grammar parsing, plan construction, and source-to-AST application pipelines.",
            "Only four accepted JSON shapes were measured; no rejected inputs, other languages, scanner workloads, or end-to-end application workloads were timed.",
            "The host used dynamic frequency scaling and had nontrivial shared-system load; CPU affinity reduces migration but does not isolate a core or eliminate contention.",
            "Three repetitions of 30 samples each are local evidence; Criterion intervals are per-run and no cross-run inferential confidence interval is claimed.",
            "The persistent-arena entry is benchmark-only and does not change ordinary production ParserPlan mode selection.",
        ],
        "raw_data_file": "raw/criterion.json",
        "figure_source": "../benchmark-figures/approved-parser-paths.typ",
    }
    dump_json(RESULTS / "summary.json", summary)
    print(f"wrote {len(raw_entries)} approved raw Criterion entries and {len(workload_summaries)} workload summaries")
    print(f"all persistent-arena paired estimates slower: {all_elr_slower}")


if __name__ == "__main__":
    main()
