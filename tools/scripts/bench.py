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

A shared runner also slows down for seconds at a time, so with --against each benchmark that looks
slower, or over its budget, is measured three more times, alternating between the two sides, and fails
only when the median of those rounds says so too.
"""

# === Imports === #

# Standard Library Imports
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path
from statistics import median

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
CONFIRMATION_ROUNDS = 3

# Absolute Ceilings in Nanoseconds, by Benchmark Name Prefix; the Longest Matching Prefix Applies.
# A Query Block Refreshes After Every Save, So Each Query Over the 100,000-Block Fixture Must Stay
# Under 10 ms. Sorting Thousands of Overdue Tasks Is SQLite's Floor at About 14 ms, So It Has 20 ms.
BUDGETS = {
    "query/": 10e6,
    "query/overdue": 20e6,
}


# === Types === #

# A Benchmark's Name, Median in Nanoseconds, and Change From the Baseline in Percent.
Row = tuple[str, float, float | None]

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Measure every benchmark, report its change from the baseline, and fail on a regression."""
    arguments = parse()
    if not arguments.against:
        return measure(arguments, None)
    with checkout(arguments.against) as tree:
        if tree is None:
            return 1
        shutil.rmtree(CRITERION, ignore_errors=True)
        return measure(arguments, tree)


# === Private Functions === #

def measure(arguments: argparse.Namespace, tree: Path | None) -> int:
    """Measure the baseline checkout, if any, then this tree, and report the difference."""
    if tree and not run(BASELINE, arguments, arguments.select, tree):
        return 1
    # Measurements From an Earlier Run, Another Selection or a Removed Benchmark Must Not Be Reported or Fail This One.
    for stale in CRITERION.glob(f"**/{CURRENT}"):
        shutil.rmtree(stale)
    if not run(CURRENT, arguments, arguments.select):
        return 1
    rows = compare()
    if not rows:
        print("no benchmark was measured", file=sys.stderr)
        return 1
    if tree and all(change is None for _, _, change in rows):
        print(f"no benchmark could be compared with {arguments.against}", file=sys.stderr)
        return 1
    regressions = regressed(rows, arguments.threshold)
    if tree and regressions:
        print(f"measuring again: {', '.join(regressions)}", file=sys.stderr)
        confirmed = confirm(regressions, arguments, tree)
        if confirmed is None:
            return 1
        rows = [confirmed.get(row[0], row) for row in rows]
        regressions = regressed(list(confirmed.values()), arguments.threshold)
    write(rows, arguments.threshold)
    for name in regressions:
        print(f"benchmark regression: {name}", file=sys.stderr)
    if arguments.refresh_baseline and not regressions:
        refresh()
    return 1 if regressions else 0


def confirm(names: list[str], arguments: argparse.Namespace, tree: Path) -> dict[str, Row] | None:
    """The rows of `names` from the median of several alternating rounds, or None when a run fails."""
    select = f"^({'|'.join(re.escape(name) for name in names)})$"
    rounds = []
    for _ in range(CONFIRMATION_ROUNDS):
        # A Benchmark the Baseline Lacks Is Simply Not Matched There.
        if not run(BASELINE, arguments, select, tree) or not run(CURRENT, arguments, select):
            return None
        rounds.append({name: (before, after) for name, before, after in measurements() if name in names})
    rows = {}
    for name in names:
        befores = [measured[name][0] for measured in rounds if measured[name][0] is not None]
        after = median(measured[name][1] for measured in rounds)
        rows[name] = (name, after, percent(median(befores), after) if befores else None)
        shown = ", ".join(f"{duration(old) if old else 'new'} to {duration(new)}" for old, new in (measured[name] for measured in rounds))
        print(f"measured again: {name}: {shown}", file=sys.stderr)
    return rows


def parse() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--select", help="Only benchmarks whose name matches this filter")
    parser.add_argument("--quick", action="store_true", help="Fewer samples, for a local look")
    parser.add_argument("--refresh-baseline", action="store_true", help="Save this run as the baseline when it has no regression")
    parser.add_argument("--against", help="Measure this revision on this machine first and compare against it")
    parser.add_argument("--threshold", type=float, default=REGRESSION_PERCENT, help="Percent slowdown that fails the run")
    return parser.parse_args()


def run(baseline: str, arguments: argparse.Namespace, select: str | None, tree: Path | None = None) -> bool:
    """Save the measurements of `tree`, or of this tree, as `baseline`; a checkout shares this tree's
    target directory, so only workspace crates rebuild."""
    command = ["cargo", "bench", "--locked", "--workspace", "--bench", "*", "--", "--save-baseline", baseline]
    if arguments.quick:
        command.append("--quick")
    if select:
        command.append(select)
    environment = dict(os.environ)
    if tree:
        target = Path("target").resolve()
        environment |= {"CARGO_TARGET_DIR": str(target), "CRITERION_HOME": str(target / "criterion")}
    return subprocess.run(command, cwd=tree, env=environment).returncode == 0


@contextmanager
def checkout(revision: str) -> Iterator[Path | None]:
    """A temporary worktree of `revision`, or None when git cannot make one."""
    with tempfile.TemporaryDirectory() as directory:
        worktree = Path(directory) / "baseline"
        if subprocess.run(["git", "worktree", "add", "--detach", str(worktree), revision]).returncode != 0:
            yield None
            return
        try:
            yield worktree
        finally:
            subprocess.run(["git", "worktree", "remove", "--force", str(worktree)])


def compare() -> list[Row]:
    """The row of each benchmark measured in this run."""
    return [(name, after, None if before is None else percent(before, after)) for name, before, after in measurements()]


def measurements() -> list[tuple[str, float | None, float]]:
    """Each benchmark measured in this run, with its baseline median, if any, and its current one."""
    found = []
    for current in sorted(CRITERION.glob(f"**/{CURRENT}/estimates.json")):
        name = current.parent.parent.relative_to(CRITERION).as_posix()
        baseline = current.parent.parent / BASELINE / "estimates.json"
        found.append((name, median_of(baseline) if baseline.exists() else None, median_of(current)))
    return found


def percent(before: float, after: float) -> float:
    return (after - before) / before * 100


def regressed(rows: list[Row], threshold: float) -> list[str]:
    """The benchmarks slower than the baseline by more than the threshold, or over their budget."""
    return [name for name, value, change in rows if value > budget(name) or (change is not None and change > threshold)]


def budget(name: str) -> float:
    """The absolute ceiling for a benchmark's median, or infinity when it has none."""
    matches = [prefix for prefix in BUDGETS if name.startswith(prefix)]
    return BUDGETS[max(matches, key=len)] if matches else float("inf")


def median_of(path: Path) -> float:
    return json.loads(path.read_text(encoding="utf-8"))["median"]["point_estimate"]


def write(rows: list[Row], threshold: float) -> None:
    """Write the summary as a Markdown table, and to the job summary on CI."""
    lines = [f"| Benchmark | Median | Change (fails over {threshold:g}%) |", "| --- | ---: | ---: |"]
    for name, value, change in rows:
        shown = "new" if change is None else f"{change:+.1f}%"
        if value > budget(name):
            shown += f" (over the {duration(budget(name))} budget)"
        lines.append(f"| `{name}` | {duration(value)} | {shown} |")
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

