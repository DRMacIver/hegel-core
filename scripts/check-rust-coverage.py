#!/usr/bin/env python3
"""Check Rust test coverage for hegel-core, with smart gap classification.

Runs cargo llvm-cov to generate an LCOV report, then parses it to find
uncovered lines. Classifies gaps as either allowable (structural syntax,
unreachable!(), PyO3 binding wrappers) or genuine (needs tests).

Adapted from reference/check-coverage.py for the hegel-core porting project.

Exit codes:
  0 — all uncovered lines are allowable
  1 — genuine uncovered code found (details printed)
  2 — coverage tooling failed
"""

from __future__ import annotations

import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

PROJECT_DIR = Path(__file__).resolve().parent.parent


@dataclass
class UncoveredLine:
    """An uncovered line in Rust source code."""

    file: Path
    line_number: int
    content: str

    def is_structural_syntax(self) -> bool:
        """Closing braces, semicolons, etc. that LLVM counts as regions."""
        stripped = self.content.strip()
        cleaned = re.sub(r"[})\];,\s]", "", stripped)
        return len(cleaned) == 0 and len(stripped) > 0

    def is_unreachable_or_todo(self) -> bool:
        """unreachable!() or todo!() placeholders — expected uncovered."""
        stripped = self.content.strip()
        if re.match(r"^todo!\s*\([^)]*\)\s*;?\s*$", stripped):
            return True
        if re.search(r"unreachable!\s*\([^)]*\)\s*[;,]?\s*$", stripped):
            return True
        return False

    def is_pyo3_binding(self) -> bool:
        """Lines in py_*.rs files — PyO3 wrappers excluded from coverage."""
        return bool(re.search(r"py_[^/]*\.rs$", str(self.file)))

    def category(self) -> str:
        """Classify this uncovered line. Returns 'allowed' or 'genuine'."""
        if self.is_structural_syntax():
            return "structural"
        if self.is_unreachable_or_todo():
            return "placeholder"
        if self.is_pyo3_binding():
            return "pyo3_binding"
        return "genuine"


def run_coverage() -> Path | None:
    """Run cargo llvm-cov and generate an LCOV report. Returns path or None."""
    lcov_path = PROJECT_DIR / "lcov.info"

    # Clean previous profdata
    result = subprocess.run(
        ["cargo", "llvm-cov", "clean", "--workspace"],
        capture_output=True, text=True, cwd=str(PROJECT_DIR),
    )
    if result.returncode != 0:
        print(f"Warning: clean failed: {result.stderr}", file=sys.stderr)

    # Run tests with coverage
    result = subprocess.run(
        ["cargo", "llvm-cov", "--no-report", "--lib"],
        capture_output=True, text=True, cwd=str(PROJECT_DIR),
    )
    if result.returncode != 0:
        print(f"ERROR: cargo llvm-cov tests failed:\n{result.stdout}\n{result.stderr}",
              file=sys.stderr)
        return None

    # Generate LCOV report
    result = subprocess.run(
        ["cargo", "llvm-cov", "report", "--lcov", f"--output-path={lcov_path}"],
        capture_output=True, text=True, cwd=str(PROJECT_DIR),
    )
    if result.returncode != 0:
        print(f"ERROR: LCOV generation failed:\n{result.stderr}", file=sys.stderr)
        return None

    if not lcov_path.exists():
        print("ERROR: lcov.info was not generated", file=sys.stderr)
        return None

    return lcov_path


def get_line_content(file_path: Path, line_number: int) -> str:
    """Get the content of a specific line from a file."""
    try:
        with file_path.open() as f:
            for i, line in enumerate(f, 1):
                if i == line_number:
                    return line.rstrip("\n")
    except OSError:
        pass
    return ""


def parse_lcov(lcov_path: Path) -> list[UncoveredLine]:
    """Parse LCOV file to find uncovered lines in Rust source."""
    uncovered: list[UncoveredLine] = []
    current_file: Path | None = None

    with lcov_path.open() as f:
        for line in f:
            line = line.strip()

            if line.startswith("SF:"):
                filepath = Path(line[3:])
                # Only check Rust source files in our project
                if filepath.suffix == ".rs" and "target/" not in str(filepath):
                    current_file = filepath
                else:
                    current_file = None

            elif line.startswith("DA:") and current_file is not None:
                match = re.match(r"DA:(\d+),(\d+)", line)
                if match:
                    line_number = int(match.group(1))
                    exec_count = int(match.group(2))
                    if exec_count == 0:
                        content = get_line_content(current_file, line_number)
                        uncovered.append(UncoveredLine(
                            file=current_file,
                            line_number=line_number,
                            content=content,
                        ))

            elif line == "end_of_record":
                current_file = None

    return uncovered


def format_report(uncovered: list[UncoveredLine]) -> tuple[bool, str]:
    """Categorize and format a coverage report. Returns (passed, report_text)."""
    structural = []
    placeholders = []
    pyo3 = []
    genuine = []

    for line in uncovered:
        cat = line.category()
        if cat == "structural":
            structural.append(line)
        elif cat == "placeholder":
            placeholders.append(line)
        elif cat == "pyo3_binding":
            pyo3.append(line)
        else:
            genuine.append(line)

    lines = []
    lines.append("Coverage Analysis Results")
    lines.append("=" * 40)
    lines.append(f"Uncovered closing braces (allowed): {len(structural)}")
    lines.append(f"Uncovered todo!/unreachable! (allowed): {len(placeholders)}")
    lines.append(f"Uncovered PyO3 bindings (excluded): {len(pyo3)}")
    lines.append(f"Uncovered code lines: {len(genuine)}")
    lines.append("")

    if not genuine:
        lines.append("All uncovered lines are allowable patterns.")
        lines.append("Coverage check PASSED!")
        return True, "\n".join(lines)

    lines.append("UNCOVERED CODE requiring tests:")
    lines.append("")

    # Group by file for readability
    by_file: dict[Path, list[UncoveredLine]] = {}
    for line in genuine:
        by_file.setdefault(line.file, []).append(line)

    for filepath, file_lines in sorted(by_file.items()):
        try:
            rel = filepath.relative_to(PROJECT_DIR)
        except ValueError:
            rel = filepath
        lines.append(f"  {rel}:")
        for line in file_lines:
            lines.append(f"    line {line.line_number}: {line.content.strip()}")
        lines.append("")

    lines.append("ACTION REQUIRED:")
    lines.append("  Add tests for the uncovered code above.")
    lines.append("  Coverage gaps often indicate design issues —")
    lines.append("  consider whether the code can be restructured")
    lines.append("  to be more testable rather than just adding tests.")
    lines.append("")
    lines.append("  If a line is genuinely unreachable, mark it with")
    lines.append("  unreachable!() so it's classified as allowed.")

    return False, "\n".join(lines)


def main() -> int:
    lcov_path = run_coverage()
    if lcov_path is None:
        return 2

    uncovered = parse_lcov(lcov_path)
    if not uncovered:
        print("100% line coverage achieved!")
        return 0

    passed, report = format_report(uncovered)
    print(report)
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
