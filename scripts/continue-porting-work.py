#!/usr/bin/env python3
"""Orchestrate incremental porting of hegel-core from Python to Rust.

Uses the Claude Agent SDK to manage a loop of: health check -> plan ->
work -> review -> repeat until all Python is replaced.

Requires: pip install claude-agent-sdk
"""

import argparse
import asyncio
import json
import re
import time
from dataclasses import dataclass, field
from pathlib import Path

from claude_agent_sdk import (
    AssistantMessage,
    ClaudeAgentOptions,
    ResultMessage,
    SystemMessage,
    TextBlock,
    ToolResultBlock,
    ToolUseBlock,
    UserMessage,
    query,
)

# ---------------------------------------------------------------------------
# Constants
# ---------------------------------------------------------------------------

PROJECT_DIR = Path(__file__).resolve().parent.parent
CONFORMANCE_SCRIPT = PROJECT_DIR / "scripts" / "run-hegel-rust-tests.sh"

ALL_TOOLS = ["Read", "Write", "Edit", "Bash", "Grep", "Glob"]
READ_ONLY_TOOLS = ["Read", "Bash", "Grep", "Glob"]

TIMEOUT_SECONDS = 900  # 15 minutes
TIMEOUT_GRACE = 300  # 5 more minutes after nudge

TIMEOUT_NUDGE = (
    "It looks like something has hung (>15 minutes). "
    "Please diagnose what's stuck and fix it, or wrap up your current work."
)


@dataclass
class AgentConfig:
    max_turns: int
    tools: list[str]


AGENT_CONFIGS = {
    "fix": AgentConfig(max_turns=30, tools=ALL_TOOLS),
    "planning": AgentConfig(max_turns=15, tools=READ_ONLY_TOOLS),
    "worker": AgentConfig(max_turns=80, tools=ALL_TOOLS),
    "review": AgentConfig(max_turns=15, tools=READ_ONLY_TOOLS),
    "final": AgentConfig(max_turns=20, tools=READ_ONLY_TOOLS),
}

# ---------------------------------------------------------------------------
# Data classes
# ---------------------------------------------------------------------------


@dataclass
class AgentResult:
    status: str  # "success", "error", "timeout", "max_turns"
    text: str
    cost_usd: float
    duration_seconds: float
    session_id: str | None


@dataclass
class PlanOutput:
    summary: str
    worker_prompt: str
    estimated_complexity: str


@dataclass
class ReviewOutput:
    verdict: str  # "pass" or "fail"
    issues: list[str]
    feedback_for_worker: str


@dataclass
class RunStats:
    total_cost_usd: float = 0.0
    iterations: int = 0
    agents_run: int = 0
    start_time: float = field(default_factory=time.time)


# ---------------------------------------------------------------------------
# System prompts
# ---------------------------------------------------------------------------

SYSTEM_FIX = """\
You are a specialist at fixing broken builds in a Python-to-Rust porting project.

The project (hegel-core) uses PyO3 to bridge Rust and Python. The Rust binary
delegates to an embedded Python server. Individual Python functions are being
replaced with Rust implementations exposed via PyO3.

You will be given specific test failures or git issues. Your job:
1. Diagnose the root cause.
2. Fix it with the MINIMUM change necessary.
3. Run the failing tests to confirm they pass.
4. Commit your fix with a descriptive message.

Do NOT refactor, port new functionality, or make changes beyond what is needed
to fix the immediate problem. The working directory is the project root.
"""

SYSTEM_PLANNING = """\
You are a technical planner for incremental Python-to-Rust porting of hegel-core.

Your job is to identify the SMALLEST possible next unit of work. Read
PORTING_INSTRUCTIONS.md thoroughly. Examine the codebase to understand what
Python functions still exist, what Rust implementations already exist, and
what PyO3 bindings are in place.

Principles for choosing work:
- Prefer leaf dependencies (functions with no imports from other unported modules).
- Prefer pure functions over stateful classes.
- Prefer functions already implemented in Rust but not yet exposed via PyO3.
- Each unit should be ONE function or ONE small group of related functions.
- The work must keep all tests passing at every step.

You must NOT write any code. Your output must be a single JSON block (wrapped
in ```json ... ```) with this schema:

{
  "summary": "One-line description of the work",
  "worker_prompt": "Detailed instructions for the worker agent...",
  "estimated_complexity": "small|medium|large"
}

The worker_prompt must be self-contained and extremely detailed: specify exact
file paths, function signatures to port, the PyO3 pattern to follow (look at
existing py_*.rs files), which tests to run, and what to commit.
"""

SYSTEM_WORKER = """\
You are implementing a specific porting task for hegel-core (Python to Rust
via PyO3). Follow the instructions you are given exactly. Do not take shortcuts.

The pattern for each function:
1. Write the Rust implementation with thorough unit tests (100% coverage).
2. Add a PyO3 binding in the appropriate py_*.rs file.
3. Register it in src/pymodule.rs.
4. In the Python module, add `try: from hegel_core_rs import X` with
   `except ImportError:` falling back to the Python implementation.
5. Run ALL test suites in order:
   a. cargo test --lib --quiet
   b. uv run pytest tests/ -k "not conformance" --tb=short -q
   c. ./scripts/run-hegel-rust-tests.sh
6. If any test fails, fix it before moving on.
7. Update PORTING_INSTRUCTIONS.md "Current state" section.
8. Commit with a descriptive message.

If the conformance tests (step 5c) fail but the quick tests (5a, 5b) pass,
you MUST first write a test that reproduces the conformance failure (preferably
a Rust test; a pytest is acceptable if Rust can't catch it), then fix the
underlying issue. This ensures the error class is caught going forward.

Rust test coverage must be 100% for non-binding code. Run:
  python3 scripts/check-rust-coverage.py
This will show you exactly which lines are uncovered and classify them.
Only "genuine" uncovered lines need tests — structural syntax (closing
braces) and unreachable!() placeholders are allowed.

When fixing coverage gaps:
- Coverage gaps often reveal design issues. Consider restructuring code
  to be more testable rather than just wrapping it in a test.
- Use distinctive test data (e.g., 42 not 1, "test-value" not "x") so
  tests are clearly separate from production values.
- Name tests descriptively — explain what behavior they verify, not just
  what function they call.
- Do NOT suppress coverage or add meaningless tests just to hit numbers.

IMPORTANT: Do NOT claim code is "unreachable" or "effectively unreachable"
unless you have actually proven it. The Python implementation has 100%
coverage, so if the Python code is reachable, the Rust code is too. If
you're not sure how to test something, look at the Hypothesis test suite
in reference/hypothesis/ — it almost certainly has tests for the same
code path. Port or adapt those tests.

Do NOT delete Python code until Rust passes all the same tests.
Do NOT take shortcuts with the shrinker.
Do NOT skip features or leave TODOs.
The working directory is the project root.
"""

SYSTEM_REVIEW = """\
You are reviewing a porting increment for hegel-core. You will be given:
1. The original plan (what was supposed to be done).
2. The git diff of changes made.
3. The git log of commits.

Check all of the following:
- Does the diff match what the plan asked for? No more, no less.
- Are there any shortcuts (e.g., skipped error handling, missing edge cases)?
- Is the PyO3 binding pattern correct (try/except in Python, registered in pymodule.rs)?
- Are Rust unit tests thorough? Run `python3 scripts/check-rust-coverage.py`
  to check — it classifies gaps and tells you exactly what's uncovered.
- Was PORTING_INSTRUCTIONS.md updated?
- Run the test suites yourself to verify they pass.

Your output must be a single JSON block (wrapped in ```json ... ```) with:

{
  "verdict": "pass" or "fail",
  "issues": ["list of issues found"],
  "feedback_for_worker": "If verdict is fail, detailed instructions for what to fix"
}

Be strict about shortcuts and missing tests. In particular, REJECT any change
that claims code is "unreachable" or "effectively unreachable" without proof.
The Python implementation has 100% coverage — if the Python path is reachable,
the Rust path is too. The Hypothesis test suite in reference/hypothesis/ has
tests for these code paths.

Minor style issues are suggestions, not failures.
"""

SYSTEM_FINAL = """\
You are doing a comprehensive final review of the hegel-core porting project.

Check:
1. Are there ANY Python files remaining in src/ (excluding __pycache__)?
2. Do all test suites pass (cargo test, pytest, conformance)?
3. Is Rust test coverage 100% for non-binding code?
4. Are there any remaining TODO/FIXME/HACK comments in Rust code?
5. Does PORTING_INSTRUCTIONS.md accurately reflect the final state?
6. Is the binary fully functional without Python?

If there is remaining work, describe it clearly and specifically. If everything
is complete, say so.
"""


# ---------------------------------------------------------------------------
# Transcript helpers
# ---------------------------------------------------------------------------


def _format_tool_input(name: str, inp: dict) -> str:
    # Write content is the only thing worth summarising rather than
    # printing in full — it can be thousands of lines of generated code.
    if name == "Write":
        path = inp.get("file_path", "")
        content = inp.get("content", "")
        return f"{path} ({len(content)} chars)\n{_truncate_output(content, 60)}"
    # Everything else: print the full JSON so nothing is lost.
    return json.dumps(inp, indent=2)


def _truncate_output(text: str, max_lines: int = 30) -> str:
    lines = text.split("\n")
    if len(lines) <= max_lines:
        return text
    keep = max_lines // 2
    omitted = len(lines) - max_lines
    return "\n".join(
        lines[:keep] + [f"  ... ({omitted} lines omitted) ..."] + lines[-keep:]
    )


# ---------------------------------------------------------------------------
# Agent runner
# ---------------------------------------------------------------------------


def log(tag: str, message: str) -> None:
    print(f"  [{tag}] {message}", flush=True)


def phase_header(phase_num: int, total: int, name: str) -> None:
    print(f"\n[PHASE {phase_num}/{total}] {name}", flush=True)


async def _drain_query(prompt, options, role_tag):
    """Run query() and collect results. Prints full transcript to stdout."""
    text_parts: list[str] = []
    session_id = None
    cost = 0.0
    status = "success"

    try:
        async for msg in query(prompt=prompt, options=options):
            if isinstance(msg, SystemMessage):
                pass

            elif isinstance(msg, UserMessage):
                if isinstance(msg.content, str) and msg.content:
                    print(f"  [{role_tag}] USER: {msg.content[:300]}", flush=True)

            elif isinstance(msg, AssistantMessage):
                for block in msg.content:
                    if isinstance(block, TextBlock):
                        text_parts.append(block.text)
                        for line in block.text.split("\n"):
                            print(f"  [{role_tag}] {line}", flush=True)

                    elif isinstance(block, ToolUseBlock):
                        formatted = _format_tool_input(block.name, block.input)
                        print(
                            f"  [{role_tag}] TOOL {block.name}: {formatted}",
                            flush=True,
                        )

                    elif isinstance(block, ToolResultBlock):
                        raw = block.content
                        if raw is None:
                            text = "(no output)"
                        elif isinstance(raw, str):
                            text = raw
                        elif isinstance(raw, list):
                            parts = []
                            for item in raw:
                                if isinstance(item, dict) and "text" in item:
                                    parts.append(item["text"])
                                else:
                                    parts.append(str(item))
                            text = "\n".join(parts)
                        else:
                            text = str(raw)

                        text = _truncate_output(text)
                        if block.is_error:
                            print(
                                f"  [{role_tag}] TOOL ERROR: {text[:200]}",
                                flush=True,
                            )
                        else:
                            for line in text.split("\n"):
                                print(f"  [{role_tag}]   > {line}", flush=True)

            elif isinstance(msg, ResultMessage):
                session_id = msg.session_id
                cost = msg.total_cost_usd or 0.0
                if msg.result:
                    text_parts.append(msg.result)
                if msg.stop_reason and "max_turns" in str(msg.stop_reason):
                    status = "max_turns"
    except Exception as e:
        # The underlying process may have been killed (e.g., by timeout
        # cancellation). Return whatever we collected so far.
        log(role_tag, f"Stream interrupted: {e}")
        status = "error"

    return "".join(text_parts), session_id, cost, status


async def run_agent(
    role: str,
    prompt: str,
    system_prompt: str,
    stats: RunStats,
    resume_session: str | None = None,
) -> AgentResult:
    config = AGENT_CONFIGS[role]
    role_tag = role.upper()
    opts = ClaudeAgentOptions(
        system_prompt=system_prompt,
        max_turns=config.max_turns,
        allowed_tools=config.tools,
        permission_mode="bypassPermissions",
        cwd=str(PROJECT_DIR),
        resume=resume_session,
    )

    start = time.time()
    log(role_tag, "Starting...")
    print(f"  [{role_tag}] PROMPT: {prompt}", flush=True)
    stats.agents_run += 1

    try:
        text, session_id, cost, status = await asyncio.wait_for(
            _drain_query(prompt, opts, role_tag),
            timeout=TIMEOUT_SECONDS,
        )
    except (asyncio.TimeoutError, Exception) as e:
        is_timeout = isinstance(e, asyncio.TimeoutError)
        if is_timeout:
            log(role_tag, "TIMEOUT (>15 min). Sending nudge...")
        else:
            log(role_tag, f"Agent error: {e}. Sending nudge...")

        # The timed-out/crashed query killed the underlying process.
        # Start a fresh session with the nudge message.
        try:
            text, session_id, cost, status = await asyncio.wait_for(
                _drain_query(
                    TIMEOUT_NUDGE,
                    ClaudeAgentOptions(
                        system_prompt=system_prompt,
                        max_turns=10,
                        allowed_tools=config.tools,
                        permission_mode="bypassPermissions",
                        cwd=str(PROJECT_DIR),
                    ),
                    role_tag,
                ),
                timeout=TIMEOUT_GRACE,
            )
            status = "timeout_recovered"
        except Exception as nudge_err:
            log(role_tag, f"Nudge also failed: {nudge_err}. Aborting.")
            return AgentResult(
                status="timeout",
                text="",
                cost_usd=0.0,
                duration_seconds=time.time() - start,
                session_id=None,
            )

    duration = time.time() - start
    stats.total_cost_usd += cost
    log(role_tag, f"Done ({duration:.0f}s, ${cost:.2f})")

    return AgentResult(
        status=status,
        text=text,
        cost_usd=cost,
        duration_seconds=duration,
        session_id=session_id,
    )


# ---------------------------------------------------------------------------
# JSON extraction
# ---------------------------------------------------------------------------


def extract_json_block(text: str) -> dict | None:
    pattern = r"```json\s*\n(.*?)\n\s*```"
    matches = re.findall(pattern, text, re.DOTALL)
    if not matches:
        return None
    try:
        return json.loads(matches[-1])
    except json.JSONDecodeError:
        return None


def parse_plan_output(text: str) -> PlanOutput | None:
    data = extract_json_block(text)
    if not data:
        return None
    try:
        return PlanOutput(
            summary=data["summary"],
            worker_prompt=data["worker_prompt"],
            estimated_complexity=data.get("estimated_complexity", "medium"),
        )
    except (KeyError, TypeError):
        return None


def parse_review_output(text: str) -> ReviewOutput | None:
    data = extract_json_block(text)
    if not data:
        return None
    try:
        return ReviewOutput(
            verdict=data["verdict"],
            issues=data.get("issues", []),
            feedback_for_worker=data.get("feedback_for_worker", ""),
        )
    except (KeyError, TypeError):
        return None


# ---------------------------------------------------------------------------
# Test and git utilities
# ---------------------------------------------------------------------------


async def run_command(cmd: list[str], timeout: int = 300) -> tuple[int, str, str]:
    proc = await asyncio.create_subprocess_exec(
        *cmd,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
        cwd=str(PROJECT_DIR),
    )
    try:
        stdout, stderr = await asyncio.wait_for(proc.communicate(), timeout=timeout)
    except asyncio.TimeoutError:
        proc.kill()
        return -1, "", "Timed out"
    rc = proc.returncode if proc.returncode is not None else -1
    return rc, stdout.decode(), stderr.decode()


async def run_tests(full: bool = False) -> tuple[bool, str]:
    details: list[str] = []

    start = time.time()
    rc, out, err = await run_command(["cargo", "test", "--lib", "--quiet"], timeout=120)
    elapsed = time.time() - start
    if rc != 0:
        details.append(f"cargo test FAILED ({elapsed:.1f}s):\n{out}\n{err}")
        log("TEST", f"cargo test: FAIL ({elapsed:.1f}s)")
        return False, "\n".join(details)
    log("TEST", f"cargo test: PASS ({elapsed:.1f}s)")

    start = time.time()
    rc, out, err = await run_command(
        ["uv", "run", "pytest", "tests/", "-k", "not conformance", "--tb=short", "-q"],
        timeout=300,
    )
    elapsed = time.time() - start
    if rc != 0:
        details.append(f"pytest FAILED ({elapsed:.1f}s):\n{out}\n{err}")
        log("TEST", f"pytest: FAIL ({elapsed:.1f}s)")
        return False, "\n".join(details)
    log("TEST", f"pytest: PASS ({elapsed:.1f}s)")

    if full:
        start = time.time()
        rc, out, err = await run_command([str(CONFORMANCE_SCRIPT)], timeout=600)
        elapsed = time.time() - start
        if rc != 0:
            details.append(f"conformance FAILED ({elapsed:.1f}s):\n{out}\n{err}")
            log("TEST", f"conformance: FAIL ({elapsed:.1f}s)")
            return False, "\n".join(details)
        log("TEST", f"conformance: PASS ({elapsed:.1f}s)")

    return True, ""


async def check_coverage() -> tuple[bool, str]:
    """Run the smart coverage checker that classifies gaps."""
    rc, out, err = await run_command(
        ["python3", str(PROJECT_DIR / "scripts" / "check-rust-coverage.py")],
        timeout=300,
    )
    if rc == 0:
        return True, ""
    if rc == 1:
        # Genuine uncovered lines found — return the detailed report
        return False, out
    # rc == 2 or other — tooling failure
    return False, f"Coverage check failed:\n{out}\n{err}"


async def check_git_clean() -> tuple[bool, str]:
    _, out, _ = await run_command(["git", "status", "--porcelain"])
    if out.strip():
        return False, f"Uncommitted changes:\n{out}"
    return True, ""


async def git_rev() -> str:
    _, out, _ = await run_command(["git", "rev-parse", "HEAD"])
    return out.strip()


async def git_diff_since(sha: str) -> str:
    _, out, _ = await run_command(["git", "diff", f"{sha}..HEAD"])
    return out


async def git_log_since(sha: str) -> str:
    _, out, _ = await run_command(["git", "log", "--oneline", f"{sha}..HEAD"])
    return out


def count_python_files() -> int:
    count = 0
    src = PROJECT_DIR / "src"
    if not src.exists():
        return 0
    for p in src.rglob("*.py"):
        if "__pycache__" in str(p):
            continue
        count += 1
    return count


# ---------------------------------------------------------------------------
# Phase implementations
# ---------------------------------------------------------------------------


async def phase_health_check(stats: RunStats) -> None:
    phase_header(1, 5, "Health Check")

    for attempt in range(5):
        passed, details = await run_tests(full=False)
        git_ok, git_details = await check_git_clean()

        if passed and git_ok:
            log("GIT", "Clean")
            return

        if not passed:
            log("FIX", f"Tests failing (attempt {attempt + 1}/5). Running fix agent...")
            await run_agent(
                "fix",
                f"The following tests are failing. Please diagnose and fix:\n\n"
                f"{details}\n\nRun the tests after fixing to confirm they pass. "
                f"Commit your fix.",
                SYSTEM_FIX, stats,
            )

        if not git_ok:
            log("FIX", f"Uncommitted changes (attempt {attempt + 1}/5). Running fix agent...")
            await run_agent(
                "fix",
                f"There are uncommitted changes in the repository:\n\n"
                f"{git_details}\n\nPlease review these changes, run tests, and "
                f"commit them with an appropriate message.",
                SYSTEM_FIX, stats,
            )

    raise RuntimeError("Health check failed after 5 attempts")


async def phase_planning(stats: RunStats) -> PlanOutput:
    phase_header(2, 5, "Planning")

    porting_instructions = (PROJECT_DIR / "PORTING_INSTRUCTIONS.md").read_text()
    py_count = count_python_files()

    prompt = (
        f"There are currently {py_count} Python files remaining in src/.\n\n"
        f"Here are the current porting instructions:\n\n"
        f"{porting_instructions}\n\n"
        f"Examine the codebase and identify the next small unit of work. "
        f"Output your plan as a JSON block."
    )

    for attempt in range(3):
        result = await run_agent("planning", prompt, SYSTEM_PLANNING, stats)
        plan = parse_plan_output(result.text)
        if plan:
            log("PLAN", plan.summary)
            return plan

        log("PLANNING", f"Failed to parse JSON output (attempt {attempt + 1}/3)")
        if result.session_id:
            result = await run_agent(
                "planning",
                "Your previous response did not contain a valid JSON block. "
                "Please output your plan as a ```json ... ``` block with the "
                "required schema: summary, worker_prompt, estimated_complexity.",
                SYSTEM_PLANNING, stats,
                resume_session=result.session_id,
            )
            plan = parse_plan_output(result.text)
            if plan:
                log("PLAN", plan.summary)
                return plan

    raise RuntimeError("Planning failed after 3 attempts to get valid JSON")


async def phase_work(plan: PlanOutput, stats: RunStats) -> tuple[str, str | None]:
    phase_header(3, 5, "Work")

    before_sha = await git_rev()
    result = await run_agent("worker", plan.worker_prompt, SYSTEM_WORKER, stats)
    worker_session_id = result.session_id

    passed, details = await run_tests(full=True)
    if not passed:
        log("WORK", "Tests failing after worker. Sending fix instructions...")
        if worker_session_id:
            result = await run_agent(
                "worker",
                f"The tests are failing after your changes:\n\n{details}\n\n"
                f"If the conformance tests failed but cargo test and pytest "
                f"passed, you MUST first write a test that reproduces the "
                f"conformance failure, then fix the underlying issue.\n\n"
                f"Fix the failures and commit.",
                SYSTEM_WORKER, stats,
                resume_session=worker_session_id,
            )
            worker_session_id = result.session_id

    cov_ok, cov_details = await check_coverage()
    if not cov_ok:
        log("COVERAGE", "Below 100%. Sending coverage instructions...")
        if worker_session_id:
            result = await run_agent(
                "worker",
                f"Rust test coverage is below 100%:\n\n{cov_details}\n\n"
                f"Add tests to cover the missing lines. Remember to exclude "
                f"py_*.rs binding files. Commit when done.",
                SYSTEM_WORKER, stats,
                resume_session=worker_session_id,
            )
            worker_session_id = result.session_id

    git_ok, git_details = await check_git_clean()
    if not git_ok:
        log("WORK", "Uncommitted changes after worker. Asking to commit...")
        if worker_session_id:
            result = await run_agent(
                "worker",
                f"You have uncommitted changes:\n{git_details}\nPlease commit them.",
                SYSTEM_WORKER, stats,
                resume_session=worker_session_id,
            )
            worker_session_id = result.session_id

    return before_sha, worker_session_id


async def phase_review(
    plan: PlanOutput,
    before_sha: str,
    worker_session_id: str | None,
    stats: RunStats,
) -> ReviewOutput:
    phase_header(4, 5, "Review")

    diff = await git_diff_since(before_sha)
    log_text = await git_log_since(before_sha)

    review_prompt = (
        f"## Original Plan\n\n{plan.summary}\n\n"
        f"Worker was told:\n{plan.worker_prompt}\n\n"
        f"## Git Log\n\n```\n{log_text}\n```\n\n"
        f"## Git Diff\n\n```diff\n{diff[:50000]}\n```\n\n"
        f"Review this work and output your verdict as a JSON block."
    )

    for attempt in range(3):
        result = await run_agent("review", review_prompt, SYSTEM_REVIEW, stats)
        review = parse_review_output(result.text)

        if not review:
            log("REVIEW", f"Failed to parse JSON (attempt {attempt + 1}/3)")
            continue

        if review.verdict == "pass":
            log("REVIEW", "PASS")
            return review

        log("REVIEW", f"FAIL: {'; '.join(review.issues)}")

        if worker_session_id:
            log("REVIEW", "Sending feedback to worker...")
            worker_result = await run_agent(
                "worker",
                f"The reviewer rejected your work:\n\n{review.feedback_for_worker}\n\n"
                f"Please fix these issues and commit.",
                SYSTEM_WORKER, stats,
                resume_session=worker_session_id,
            )
            worker_session_id = worker_result.session_id

            diff = await git_diff_since(before_sha)
            log_text = await git_log_since(before_sha)
            review_prompt = (
                f"## Original Plan\n\n{plan.summary}\n\n"
                f"Worker was told:\n{plan.worker_prompt}\n\n"
                f"## Previous Review Issues\n\n{'; '.join(review.issues)}\n\n"
                f"## Updated Git Log\n\n```\n{log_text}\n```\n\n"
                f"## Updated Git Diff\n\n```diff\n{diff[:50000]}\n```\n\n"
                f"Review the updated work and output your verdict as a JSON block."
            )

    return ReviewOutput(
        verdict="fail", issues=["Exhausted review retries"], feedback_for_worker=""
    )


async def phase_completion_check(stats: RunStats) -> bool:
    phase_header(5, 5, "Completion Check")

    py_count = count_python_files()
    log("CHECK", f"{py_count} Python files remaining in src/")

    if py_count > 0:
        return False

    log("FINAL", "All Python removed! Running final review...")
    result = await run_agent(
        "final",
        "All Python files have been removed from src/. Please do a comprehensive "
        "final review: run all tests, check coverage, verify the binary works "
        "without Python, and check for any outstanding issues.",
        SYSTEM_FINAL, stats,
    )

    text_lower = result.text.lower()
    if "remaining work" in text_lower or "outstanding" in text_lower or "todo" in text_lower:
        log("FINAL", "Final review found outstanding work. Continuing...")
        return False

    log("FINAL", "Final review passed!")
    return True


# ---------------------------------------------------------------------------
# Main loop
# ---------------------------------------------------------------------------


async def main_loop(cost_limit: float, max_iterations: int, dry_run: bool) -> None:
    stats = RunStats()

    while stats.iterations < max_iterations:
        stats.iterations += 1
        elapsed = time.time() - stats.start_time
        elapsed_str = f"{int(elapsed // 60)}m{int(elapsed % 60):02d}s"

        print(f"\n{'=' * 60}", flush=True)
        print(
            f"ITERATION {stats.iterations} | "
            f"Cost: ${stats.total_cost_usd:.2f} | "
            f"Elapsed: {elapsed_str}",
            flush=True,
        )
        print(f"{'=' * 60}", flush=True)

        if stats.total_cost_usd >= cost_limit:
            print(f"\nCost limit ${cost_limit:.2f} reached. Stopping.")
            break
        if stats.total_cost_usd >= cost_limit * 0.8:
            log("COST", f"Warning: ${stats.total_cost_usd:.2f} / ${cost_limit:.2f} (80%+)")

        await phase_health_check(stats)

        if await phase_completion_check(stats):
            print("\nPORTING COMPLETE!")
            break

        plan = await phase_planning(stats)

        if dry_run:
            print(f"\n[DRY RUN] Would execute plan: {plan.summary}")
            print(f"\nWorker prompt:\n{plan.worker_prompt}")
            break

        before_sha, worker_session_id = await phase_work(plan, stats)
        await phase_review(plan, before_sha, worker_session_id, stats)

    elapsed = time.time() - stats.start_time
    elapsed_str = f"{int(elapsed // 60)}m{int(elapsed % 60):02d}s"
    print(f"\nFinished after {stats.iterations} iterations")
    print(f"Total cost: ${stats.total_cost_usd:.2f}")
    print(f"Total agents run: {stats.agents_run}")
    print(f"Total time: {elapsed_str}")


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def main():
    parser = argparse.ArgumentParser(
        description="Orchestrate incremental porting of hegel-core from Python to Rust"
    )
    parser.add_argument(
        "--cost-limit", type=float, default=50.0,
        help="Maximum total spend in USD (default: $50)",
    )
    parser.add_argument(
        "--max-iterations", type=int, default=100,
        help="Maximum number of plan-work-review iterations",
    )
    parser.add_argument(
        "--dry-run", action="store_true",
        help="Run planning only, don't execute work",
    )
    args = parser.parse_args()

    asyncio.run(main_loop(
        cost_limit=args.cost_limit,
        max_iterations=args.max_iterations,
        dry_run=args.dry_run,
    ))


if __name__ == "__main__":
    main()
