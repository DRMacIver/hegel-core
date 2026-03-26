# Porting hegel-core from Python to Rust

## CRITICAL RULE: Keep ALL tests passing at ALL times

**Every single commit must leave the system fully working.** This means:

1. `uv run pytest tests/ -k "not conformance"` must pass (147+ tests)
2. The hegel-rust test suite must pass when run against our binary
3. `cargo test` must pass

If any of these break, STOP and fix them before doing anything else.
Never move forward with broken tests.

**Never delete Python code until its Rust replacement passes all the
same tests.** The Python code IS the specification. The Rust code must
reproduce its behavior exactly, as verified by the existing tests.

## Strategy: Incremental module-by-module replacement

The port follows a strangler fig pattern where the system works at
every step:

1. Pick ONE Python module to port
2. Write the Rust implementation
3. Expose it to Python via PyO3 with the EXACT same interface
4. Change the Python import to use the Rust version
5. Run ALL tests (Python + hegel-rust). They must ALL pass.
6. Commit
7. Only THEN delete the Python module (and run tests again)
8. Commit

**You MUST do this one module at a time.** Do not batch multiple
modules. Do not skip the testing step. Do not delete code optimistically.

## Granularity: port individual functions/classes, not whole modules

Don't try to port "the shrinker" (1,778 lines) in one step. Instead,
port `sort_key` (6 lines), validate it, then port `ShrinkPass`, validate
it, then port individual shrink pass methods one at a time.

The default unit of work is ONE function or ONE class. Sometimes you'll
need to port several together (e.g., mutually dependent functions), but
always prefer the smallest self-contained piece.

## What NOT to do

- **Do NOT delete all Python code and rewrite from scratch.** This was
  tried and it resulted in 144 test failures because the Rust version
  lacked shrinking, database persistence, and correct distribution.
- **Do NOT write a "simplified" Rust server.** The Python server has
  carefully tuned behavior (shrinking heuristics, value distribution,
  protocol edge cases). Simplifying any of this causes test failures.
- **Do NOT skip the PyO3 binding step.** The PyO3 bindings let you
  validate the Rust implementation against the existing Python tests
  before removing the Python code.
- **Do NOT take shortcuts with the shrinker.** A previous porting
  attempt failed specifically because of shrinker shortcuts.
- **Do NOT skip hegel-rust tests.** Every test in the hegel-rust suite
  passes against the Python hegel-core. Your Rust code must pass ALL
  of them too. You do not get to skip tests or claim they are
  "pre-existing bugs" — they are not.

## Current state

The binary defaults to the Python server via PyO3. All existing tests
pass. Rust engine foundations are ported as library modules with unit
tests but are NOT yet wired into the server path (except the database).

### Modules already ported to Rust (with unit tests):
- `engine/floats` — IEEE 754, lex encoding (12 tests)
- `engine/utils` — labels, p_continue (3 tests)
- `engine/choice` — choice types, constraints, zigzag (13 tests)
- `engine/junkdrawer` — find_integer, LazySequenceCopy (13 tests)
- `engine/intervalsets` — interval sets (9 tests)
- `engine/data` — ConjectureData, Status, Spans (9 tests)
- `engine/shrinking/*` — integer, float, ordering, collection (30 tests)
- `engine/providers` — HypothesisProvider (14 tests)
- `engine/database` — DirectoryBasedExampleDatabase (6 tests, PyO3-bound)
- `engine/schema` — generate_from_schema (9 tests)
- `engine/pareto` — ParetoFront (5 tests)
- `engine/datatree` — DataTree structures (3 tests)
- `engine/shrinker` — Shrinker core (6 tests)
- `engine/runner` — ConjectureRunner skeleton (3 tests)

### Reference code available:
- `reference/rust-server-draft/` — Draft Rust server that passed 322/466
  hegel-rust tests. Useful as a reference for protocol handling and
  schema generation, but NOT a faithful port (lacks shrinking).
- `reference/hegel-rust/` — The hegel-rust client library and test suite
- `reference/hypothesis/` — The Hypothesis source code

### What needs to happen next:
1. Pick the next module to move into the server path
2. Expose it via PyO3 bindings
3. Swap the Python import
4. Verify ALL tests pass
5. Delete the Python module
6. Repeat until no Python remains

## Module porting order (recommended)

Start with modules that have the fewest transitive dependencies:

1. **IntervalSet** — already has PyO3 bindings, swap and test
2. **Float utilities** — pure functions, easy to validate
3. **Choice types** — data structures with clear interface
4. **Utils** (calc_label_from_name, Sampler, many) — used by server
5. **Providers** (HypothesisProvider) — value generation
6. **ConjectureData** — core test case representation
7. **Database** — already PyO3-bound, validate thoroughly
8. **Shrinker** — MOST CRITICAL, needs extreme care
9. **ConjectureRunner** — ties everything together
10. **Server** (HegelState, _run_test) — final step
11. **CLI** (main.rs) — remove PyO3, pure Rust

## Acceptance criteria

1. `cargo test` has 100% line coverage
2. `cargo build --release` produces a `hegel` binary
3. The hegel-rust test suite passes against that binary
4. No Python files remain outside `reference/` and `scripts/`
