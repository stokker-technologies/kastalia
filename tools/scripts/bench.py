# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Runs the criterion benchmarks and compares each median against the dev baseline.

The baseline is the one saved by --refresh-baseline, or, with --against, the given revision measured
on this machine just before the current tree. Wall-clock medians from two different runners differ by
tens of percent with no code change, so CI always passes --against.
"""

# === Imports === #

# Standard Library Imports
import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

CRITERION = Path("target/criterion")
REPORT = Path("target/benchmarks/summary.md")
BASELINE = "dev"
CURRENT = "current"
REGRESSION_PERCENT = 20.0

# Absolute Ceilings in Nanoseconds, by Benchmark Name Prefix; the Longest Matching Prefix Applies.
# A Query Block Refreshes After Every Save, So Each Query Over the 100,000-Block Fixture Must Stay
# Under 10 ms. Sorting Thousands of Overdue Tasks Is SQLite's Floor at About 14 ms, So It Has 20 ms.
BUDGETS = {
    "query/": 10e6,
    "query/overdue": 20e6,
}


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Measure every benchmark, report its change from the baseline, and fail on a regression."""
    arguments = parse()
    if arguments.against and not measure_revision(arguments.against, arguments):
        return 1
    # Measurements From an Earlier Run, Another Selection or a Removed Benchmark Must Not Be Reported or Fail This One.
    for stale in CRITERION.glob(f"**/{CURRENT}"):
        shutil.rmtree(stale)
    if subprocess.run(bench_command(CURRENT, arguments)).returncode != 0:
        return 1
    rows = compare()
    if not rows:
        print("no benchmark was measured", file=sys.stderr)
        return 1
    if arguments.against and all(change is None for _, _, change in rows):
        print(f"no benchmark could be compared with {arguments.against}", file=sys.stderr)
        return 1
    regressions = [name for name, _, change in rows if change is not None and change > arguments.threshold]
    regressions += [name for name, median, _ in rows if median > budget(name) and name not in regressions]
    write(rows, arguments.threshold)
    for name in regressions:
        print(f"benchmark regression: {name}", file=sys.stderr)
    if arguments.refresh_baseline and not regressions:
        refresh()
    return 1 if regressions else 0


# === Private Functions === #

def parse() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--select", help="Only benchmarks whose name matches this filter")
    parser.add_argument("--quick", action="store_true", help="Fewer samples, for a local look")
    parser.add_argument("--refresh-baseline", action="store_true", help="Save this run as the baseline when it has no regression")
    parser.add_argument("--against", help="Measure this revision on this machine first and compare against it")
    parser.add_argument("--threshold", type=float, default=REGRESSION_PERCENT, help="Percent slowdown that fails the run")
    return parser.parse_args()


def bench_command(baseline: str, arguments: argparse.Namespace) -> list[str]:
    command = ["cargo", "bench", "--locked", "--workspace", "--bench", "*", "--", "--save-baseline", baseline]
    if arguments.quick:
        command.append("--quick")
    if arguments.select:
        command.append(arguments.select)
    return command


def measure_revision(revision: str, arguments: argparse.Namespace) -> bool:
    """Save the revision's measurements as the baseline, sharing this tree's target directory so only workspace crates rebuild."""
    shutil.rmtree(CRITERION, ignore_errors=True)
    target = Path("target").resolve()
    environment = dict(os.environ, CARGO_TARGET_DIR=str(target), CRITERION_HOME=str(target / "criterion"))
    with tempfile.TemporaryDirectory() as directory:
        worktree = Path(directory) / "baseline"
        if subprocess.run(["git", "worktree", "add", "--detach", str(worktree), revision]).returncode != 0:
            return False
        try:
            return subprocess.run(bench_command(BASELINE, arguments), cwd=worktree, env=environment).returncode == 0
        finally:
            subprocess.run(["git", "worktree", "remove", "--force", str(worktree)])


def compare() -> list[tuple[str, float, float | None]]:
    """Each benchmark measured in this run, its median in nanoseconds, and its change in percent."""
    rows = []
    for current in sorted(CRITERION.glob(f"**/{CURRENT}/estimates.json")):
        name = current.parent.parent.relative_to(CRITERION).as_posix()
        median = median_of(current)
        baseline = current.parent.parent / BASELINE / "estimates.json"
        change = None
        if baseline.exists():
            before = median_of(baseline)
            change = (median - before) / before * 100
        rows.append((name, median, change))
    return rows


def budget(name: str) -> float:
    """The absolute ceiling for a benchmark's median, or infinity when it has none."""
    matches = [prefix for prefix in BUDGETS if name.startswith(prefix)]
    return BUDGETS[max(matches, key=len)] if matches else float("inf")


def median_of(path: Path) -> float:
    return json.loads(path.read_text(encoding="utf-8"))["median"]["point_estimate"]


def write(rows: list[tuple[str, float, float | None]], threshold: float) -> None:
    """Write the summary as a Markdown table, and to the job summary on CI."""
    lines = [f"| Benchmark | Median | Change (fails over {threshold:g}%) |", "| --- | ---: | ---: |"]
    for name, median, change in rows:
        shown = "new" if change is None else f"{change:+.1f}%"
        if median > budget(name):
            shown += f" (over the {duration(budget(name))} budget)"
        lines.append(f"| `{name}` | {duration(median)} | {shown} |")
    text = "\n".join(lines) + "\n"
    REPORT.parent.mkdir(parents=True, exist_ok=True)
    REPORT.write_text(text, encoding="utf-8")
    print(text)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as file:
            file.write(text)


def duration(nanoseconds: float) -> str:
    for unit, scale in (("s", 1e9), ("ms", 1e6), ("µs", 1e3)):
        if nanoseconds >= scale:
            return f"{nanoseconds / scale:.2f} {unit}"
    return f"{nanoseconds:.0f} ns"


def refresh() -> None:
    """Make this run's measurements the baseline the next run compares against."""
    for current in CRITERION.glob(f"**/{CURRENT}"):
        baseline = current.parent / BASELINE
        shutil.rmtree(baseline, ignore_errors=True)
        shutil.copytree(current, baseline)


# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())

