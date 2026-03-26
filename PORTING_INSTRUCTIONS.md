# Porting hegel-core from Python to Rust

## The one rule: This is always a working hegel-core

There is one hegel-core binary. It is a complete, working
implementation of the hegel protocol at all times. Every commit must
pass:

1. `uv run pytest tests/ -k "not conformance"` (147+ Python tests)
2. The hegel-rust conformance suite against our binary
3. `cargo test`

If any of these break, stop everything and fix them first.

## How the binary works today

The Rust binary is a thin entry point that delegates to Python via
PyO3. Rust handles CLI parsing, socket/stdio setup, and the test
server (for protocol error simulation). Everything else — the full
server including test execution, shrinking, database persistence — runs
as Python code inside the embedded interpreter.

Some Python modules have had individual functions replaced with Rust
implementations via PyO3 bindings (e.g., IntervalSet, float_to_lex,
calc_label_from_name). The Python modules use `try: from hegel_core_rs
import X` / `except ImportError:` so they work both through the binary
(using Rust) and in direct pytest runs (using the Python fallback).

## How to make progress

Work proceeds in two directions simultaneously:

### Bottom-up: Replace Python internals with Rust

1. Pick ONE Python function or class
2. Write the Rust implementation with thorough unit tests
3. Expose it via PyO3
4. Change the Python module to try importing from `hegel_core_rs`
   with a Python fallback
5. Run ALL tests — they must all pass
6. Commit

### Top-down: Replace Python calls from the Rust entry point

As Rust implementations mature, replace places where Rust calls into
Python with direct Rust calls. For example, once the protocol layer
is fully in Rust, the entry point can create a Rust Connection instead
of a Python one.

### Cleanup: Remove dead PyO3 bindings

When a Rust-to-Python bridge is no longer needed (because both sides
are now Rust), delete the PyO3 binding and the Python fallback code.

## What to port next

Pick the smallest thing you can. Prefer pure functions over stateful
classes. Prefer leaf dependencies over things with many imports.
Candidates:

- More functions from `internal/floats.py` (next_up, next_down, etc.)
- More functions from `conjecture/junkdrawer.py` (find_integer, etc.)
- Data structures from `conjecture/choice.py` (constraint types)

The Hypothesis engine internals (ConjectureData, ConjectureRunner,
shrinker) are deeply interconnected. Port them in tiny pieces — one
method at a time if needed.

## What NOT to do

- **Do NOT build a separate Rust server.** There is one server. It
  calls Python. Replace its internals piece by piece.
- **Do NOT feature-flag anything.** No `HEGEL_USE_RUST` env vars. If
  code isn't ready to be the default path, it isn't ready.
- **Do NOT skip features "for later".** If you're tempted to skip
  shrinking or database support, you're moving too fast. Take a
  smaller step.
- **Do NOT delete Python code until Rust passes all the same tests.**
- **Do NOT take shortcuts with the shrinker.** A previous attempt
  failed specifically because of this.

## Current state

### Python modules with Rust replacements (via PyO3 try/except):
- `IntervalSet` — `hegel_hypothesis.internal.intervalsets`
- `float_to_lex`, `lex_to_float` — `hegel_hypothesis.internal.conjecture.floats`
- `sign_aware_lte`, `clamp`, `is_negative`, `next_up`, `next_down`, `float_to_int`, `int_to_float`, `count_between_floats` — `hegel_hypothesis.internal.floats`
- `calc_label_from_name`, `combine_labels`, `_calc_p_continue` — `hegel_hypothesis.internal.conjecture.utils`
- `DirectoryBasedExampleDatabase` — `hegel.server` (database import)
- `bits_to_bytes`, `find_integer`, `binary_search` — `hegel_hypothesis.internal.conjecture.junkdrawer`
- `zigzag_index`, `zigzag_value` — `hegel_hypothesis.internal.conjecture.choice`
- `_size_to_index`, `_index_to_size` — `hegel_hypothesis.internal.conjecture.choice`

### Rust engine modules (library code with unit tests):
- `engine/floats` — IEEE 754, lex encoding (12 tests)
- `engine/utils` — labels, p_continue (3 tests)
- `engine/choice` — choice types, constraints, zigzag (13 tests)
- `engine/junkdrawer` — find_integer, LazySequenceCopy (13 tests)
- `engine/intervalsets` — interval sets (9 tests)
- `engine/data` — ConjectureData, Status, Spans (9 tests)
- `engine/shrinking/*` — integer, float, ordering, collection (30 tests)
- `engine/providers` — HypothesisProvider (14 tests)
- `engine/database` — DirectoryBasedExampleDatabase (6 tests)
- `engine/schema` — generate_from_schema (9 tests)
- `engine/pareto` — ParetoFront (5 tests)
- `engine/datatree` — DataTree structures (3 tests)
- `engine/shrinker` — Shrinker core (6 tests)
- `engine/runner` — ConjectureRunner skeleton (3 tests)

### Reference code:
- `reference/rust-server-draft/` — Draft that passed 322/466 tests.
  Reference only — do not use as a starting point.
- `reference/hegel-rust/` — The hegel-rust client library and test suite
- `reference/hypothesis/` — The Hypothesis source code

## Acceptance criteria

1. `cargo build --release` produces a `hegel` binary
2. The hegel-rust test suite passes against that binary
3. No Python files remain outside `reference/` and `scripts/`
4. `cargo test` has thorough coverage
