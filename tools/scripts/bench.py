# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Runs the criterion benchmarks and compares each median against the saved dev baseline."""

# === Imports === #

# Standard Library Imports
import argparse
import json
import os
import shutil
import subprocess
import sys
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


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Measure every benchmark, report its change from the baseline, and fail on a regression."""
    arguments = parse()
    command = ["cargo", "bench", "--locked", "--workspace", "--bench", "*", "--", "--save-baseline", CURRENT]
    if arguments.quick:
        command.append("--quick")
    if arguments.select:
        command.append(arguments.select)
    if subprocess.run(command).returncode != 0:
        return 1
    rows = compare()
    regressions = [name for name, _, change in rows if change is not None and change > arguments.threshold]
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
    parser.add_argument("--threshold", type=float, default=REGRESSION_PERCENT, help="Percent slowdown that fails the run")
    return parser.parse_args()


def compare() -> list[tuple[str, float, float | None]]:
    """Each benchmark measured in this run, its median in nanoseconds, and its change in percent."""
    rows = []
    for current in sorted(CRITERION.glob(f"**/{CURRENT}/estimates.json")):
        name = current.parent.parent.relative_to(CRITERION).as_posix()
        median = median_of(current)
        baseline = current.parent.parent / BASELINE / "estimates.json"
        change = (median - median_of(baseline)) / median_of(baseline) * 100 if baseline.exists() else None
        rows.append((name, median, change))
    return rows


def median_of(path: Path) -> float:
    return json.loads(path.read_text(encoding="utf-8"))["median"]["point_estimate"]


def write(rows: list[tuple[str, float, float | None]], threshold: float) -> None:
    """Write the summary as a Markdown table, and to the job summary on CI."""
    lines = [f"| Benchmark | Median | Change (fails over {threshold:g}%) |", "| --- | ---: | ---: |"]
    for name, median, change in rows:
        shown = "new" if change is None else f"{change:+.1f}%"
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

