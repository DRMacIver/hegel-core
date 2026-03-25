# Porting hegel-core from Python to Rust

This document describes the plan for incrementally porting hegel-core from Python to
Rust. The end state is a pure Rust binary with no Python code remaining (outside of
`reference/` and `scripts/`).

## Strategy Overview

The port follows a strangler fig pattern:

1. **Vendor Hypothesis internals** into this repository, removing the external dependency
2. **Add PyO3** so Rust code can be called from the existing Python server
3. **Incrementally port** modules from Python to Rust, replacing Python imports with Rust calls
4. **Remove Python** when everything is ported

The hegel-rust test suite is the primary acceptance criterion: if it passes against our
binary, the port is correct.

## Working Practices

- **Test early and often.** After porting each module, immediately write Rust tests for
  it AND run the existing test suites (Python and/or hegel-rust) to catch regressions.
  The further you diverge from a passing test suite, the harder debugging becomes.
  Never batch multiple modules before testing.
- **Commit early and often.** Each completed sub-task should be committed. Don't batch
  multiple logical changes into one commit.
- **Keep the hegel-rust test suite passing.** Run `scripts/run-hegel-rust-tests.sh` after
  each significant change. Regressions are much easier to debug when the last-known-good
  state is recent.
- **Write tests as you go.** Every ported Rust module should have corresponding Rust
  tests before moving on to the next module. Don't defer test writing to a later phase.
- **Update CUT.md** whenever you encounter a feature that cannot be ported, with a detailed
  explanation of why.

## Acceptance Criteria

1. `cargo test` has 100% line coverage (matching hegel-rust's coverage standard, using
   `cargo llvm-cov --fail-under-lines 100`)
2. `cargo build --release` produces a `hegel` binary
3. The hegel-rust test suite passes when run against that binary via
   `HEGEL_SERVER_COMMAND=./target/release/hegel`
4. No Python files remain in the project outside of `reference/` and `scripts/`

The script `scripts/check-porting-criteria.sh` enforces all of these.

## Prerequisites

Install these tools before starting:

```bash
rustup toolchain install stable
rustup component add llvm-tools-preview
cargo install cargo-llvm-cov
```

## Phase 0: Infrastructure (this phase - DONE)

Set up the Rust project skeleton, test harness, and CI infrastructure.

Files created:
- `Cargo.toml` - Rust project manifest
- `src/main.rs` - Minimal Rust binary stub
- `src/lib.rs` - Rust library root
- `scripts/run-hegel-rust-tests.sh` - Runs hegel-rust tests against our binary
- `scripts/check-porting-criteria.sh` - Validates all acceptance criteria
- `CUT.md` - Documents features that couldn't be ported
- This file

## Phase 1: Vendor Hypothesis Internals

**Goal:** Remove the `hypothesis` dependency by copying the needed source files into this
repository.

### What to vendor

hegel-core uses these Hypothesis modules (traced transitively):

**Conjecture engine (the core):**
- `hypothesis.internal.conjecture.engine` - ConjectureRunner, ExitReason
- `hypothesis.internal.conjecture.data` - ConjectureData, Status
- `hypothesis.internal.conjecture.choice` - Choice types and constraints
- `hypothesis.internal.conjecture.shrinker` - Shrinker, sort_key
- `hypothesis.internal.conjecture.shrinking.*` - All shrinking strategies
- `hypothesis.internal.conjecture.datatree` - DataTree, TreeRecordingObserver
- `hypothesis.internal.conjecture.providers` - PrimitiveProvider
- `hypothesis.internal.conjecture.floats` - float_to_lex, lex_to_float
- `hypothesis.internal.conjecture.utils` - calc_label_from_name, many
- `hypothesis.internal.conjecture.junkdrawer` - IntList, find_integer
- `hypothesis.internal.conjecture.pareto` - ParetoFront
- `hypothesis.internal.conjecture.optimiser` - Optimiser

**Strategies (used by schema.py):**
- `hypothesis.strategies` - just, sampled_from, one_of, none, integers, floats, text,
  characters, binary, from_regex, lists, dictionaries, tuples, emails, ip_addresses,
  dates, times, datetimes
- `hypothesis.provisional` - domains, urls

**Supporting infrastructure:**
- `hypothesis._settings` - Settings, HealthCheck, Verbosity
- `hypothesis.control` - BuildContext
- `hypothesis.database` - DirectoryBasedExampleDatabase
- `hypothesis.errors` - StopTest, UnsatisfiedAssumption, Flaky, etc.
- `hypothesis.internal.cache` - LRUCache
- `hypothesis.internal.floats` - float_to_int, int_to_float
- `hypothesis.internal.intervalsets` - IntervalSet (for character ranges)
- `hypothesis.internal.charmap` - character mappings
- `hypothesis.internal.filtering` - filter support
- `hypothesis.internal.entropy` - random seeding
- `hypothesis.internal.escalation` - InterestingOrigin
- `hypothesis.internal.healthcheck` - fail_health_check
- `hypothesis.internal.observability` - observation tracking
- Various utility modules

### Steps

1. Create `src/hegel/engine/` package
2. Copy the needed files from `reference/hypothesis/hypothesis-python/src/hypothesis/`
   into `src/hegel/engine/`, preserving the directory structure under a new top-level
   module name (e.g., `hegel.engine.conjecture.data` instead of
   `hypothesis.internal.conjecture.data`)
3. Rename all `hypothesis.*` imports to `hegel.engine.*` imports (use find-and-replace)
4. Remove any unused code from the vendored files (e.g., Django integration, numpy
   support, pytest plugins)
5. Remove `hypothesis` from `pyproject.toml` dependencies
6. Run the existing Python test suite to verify nothing is broken
7. Commit

### Notes

- The vendored code should be treated as a black box. Don't refactor it - just rename
  imports. The goal is to remove the external dependency, not to understand every line.
- Some modules will have imports we don't need. Comment those out rather than trying to
  trace every dependency.
- The `reference/hypothesis/` directory has the exact version to vendor from.

## Phase 2: Move the Outer Layer to Rust (CLI + Main Loop)

**Goal:** Make Rust the entry point. Rust handles CLI parsing, socket/stdio setup, and
the main server loop, calling into Python (via PyO3 embedding) for the core logic that
hasn't been ported yet.

This "outside-in" approach means we're porting from both ends simultaneously:
- **Outer layer (Rust):** CLI, transport, protocol, main server loop
- **Inner layer (Rust, later):** Engine, strategies, generation

During the transition, the Rust binary embeds a Python interpreter and calls into the
vendored Python code for anything not yet ported. As more modules move to Rust, fewer
Python calls are needed until Python is eliminated entirely.

### Why outside-in?

- The binary IS the deliverable. Getting it running in Rust early means we can test
  against hegel-rust throughout the process.
- The protocol layer is self-contained and well-suited for Rust.
- Having Rust call Python is simpler than having Python call Rust (no maturin/cdylib
  build complexity).

### Architecture during transition

```
Rust binary (main.rs)
  ├── CLI parsing (clap)
  ├── Socket/stdio transport setup
  ├── Protocol layer (pure Rust)
  │     ├── packet.rs
  │     ├── channel.rs
  │     └── connection.rs
  └── Server loop
        └── calls Python via PyO3 for:
              ├── ConjectureRunner (engine)
              ├── from_schema (strategies)
              └── HegelState (test orchestration)
```

### Rust modules to create

```
src/
  main.rs             # CLI entry point (clap), socket/stdio setup
  lib.rs              # Library root
  protocol/
    mod.rs            # Protocol module root
    packet.rs         # Packet struct, read_packet, write_packet
    channel.rs        # Channel, PendingRequest
    connection.rs     # Connection (reader thread, writer lock)
    error.rs          # ProtocolError, RequestError, ConnectionClosedError
  server.rs           # Main server loop (run_server_on_connection)
  python_bridge.rs    # PyO3 calls into vendored Python engine
```

### What to port in this phase

| Python file | Rust module | Key types |
|------------|-------------|-----------|
| `__main__.py` | `main.rs` | CLI, socket/stdio transport |
| `protocol/packet.py` | `protocol::packet` | `Packet`, `read_packet()`, `write_packet()` |
| `protocol/utils.py` | `protocol::error` | `ProtocolError`, `RequestError`, `ChannelId`, `MessageId` |
| `protocol/channel.py` | `protocol::channel` | `Channel`, `PendingRequest` |
| `protocol/connection.py` | `protocol::connection` | `Connection`, handshake |
| `server.py` (outer loop only) | `server.rs` | `run_server_on_connection` dispatch |

### Key implementation details

- **Wire format:** 20-byte header (magic `0x4845474C`, CRC32, channel ID, message ID,
  payload length) + variable payload + terminator byte `0x0A`
- **CRC32:** Use the `crc32fast` crate (same as hegel-rust uses)
- **CBOR:** Use the `ciborium` crate (same as hegel-rust uses)
- **Threading:** Connection has a reader thread and a writer lock. Use `std::thread` and
  `std::sync::Mutex`.
- **Channel queues:** Python uses `SimpleQueue`. Use `crossbeam-channel` or
  `std::sync::mpsc`.
- **Reply bit:** `1 << 31` in message ID
- **Close channel payload:** `[0xFE]` (invalid CBOR), message ID `(1 << 31) - 1`
- **CLI:** Replace `click` with `clap`. Same flags: `--stdio`, `--verbosity`, socket path arg.
- **Stdio transport:** Duplicate fds 0/1, redirect fd 1 to stderr (same as Python).

### Python bridge

Use PyO3 to embed CPython and call the vendored Python engine:

```rust
use pyo3::prelude::*;

fn call_python_test_function(/* args */) -> PyResult<()> {
    Python::with_gil(|py| {
        let engine = py.import("hegel.engine.conjecture.engine")?;
        // ... call ConjectureRunner etc.
        Ok(())
    })
}
```

### Dependency setup

Add to `Cargo.toml`:
```toml
[dependencies]
pyo3 = { version = "0.24", features = ["auto-initialize"] }
```

The `auto-initialize` feature starts an embedded Python interpreter. The vendored
Python code from Phase 1 must be on `PYTHONPATH`.

### Testing strategy for this phase

1. **Protocol unit tests (Rust):** Port `tests/test_packet.py` to Rust as you write
   `protocol::packet`. Test wire format round-trips, CRC32 validation, edge cases.
   Do the same for channel and connection.
2. **Integration smoke test:** Once the Rust binary can handle the handshake and a
   simple `run_test` (delegating to Python), run the hegel-rust test suite. Even a
   partial pass (e.g., basic integer tests) is a valuable checkpoint.
3. **Keep Python tests passing:** `uv run pytest tests` should continue to pass
   throughout. If you break a Python test, fix it before moving on.
4. **Verify you're testing the right binary.** Early on, deliberately break something
   (e.g., return wrong handshake version, corrupt a packet) and confirm the hegel-rust
   tests actually fail. If they pass despite a broken binary, you're not testing what
   you think you're testing. This is a critical first step before trusting test results.

## Phase 3: Port the Engine Core

**Goal:** Port ConjectureRunner, ConjectureData, and the shrinker to Rust.

This is the largest and most complex phase. The engine is ~10,000 lines of Python.

### Porting order (bottom-up)

1. **Choice types** (`choice.py` → `engine::choice`) - Constraint types for integers,
   floats, strings, bytes, booleans. Pure data, no complex logic.

2. **Float encoding** (`conjecture/floats.py` + `internal/floats.py` → `engine::floats`)
   - `float_to_lex()`, `lex_to_float()`, IEEE 754 utilities. Small, well-defined.

3. **Utility types** (`junkdrawer.py`, `utils.py` → `engine::utils`) - `IntList`,
   `find_integer()`, `calc_label_from_name()`, `many()`, `Sampler`.

4. **ConjectureData** (`data.py` → `engine::data`) - Core test case representation.
   Tracks choices, spans, status. ~1,350 lines.

5. **Providers** (`providers.py` → `engine::providers`) - Generates primitive values from
   choice sequences. Implements `draw_integer()`, `draw_float()`, `draw_string()`, etc.

6. **DataTree** (`datatree.py` → `engine::datatree`) - Records and replays execution
   trees. Used by ConjectureRunner for consistency checking.

7. **Shrinking strategies** (`shrinking/*.py` → `engine::shrinking::*`) - Individual
   strategies: integer, float, string, bytes, collection, ordering, choicetree. ~750
   lines total.

8. **Shrinker** (`shrinker.py` → `engine::shrinker`) - Main shrinking orchestrator.
   ~1,780 lines. Depends on all shrinking strategies.

9. **Pareto optimizer** (`pareto.py` → `engine::pareto`) - Multi-objective optimization.
   ~360 lines.

10. **ConjectureRunner** (`engine.py` → `engine::runner`) - Top-level test orchestrator.
    ~1,700 lines. Depends on everything above.

11. **Database** (`database.py` → `engine::database`) - `DirectoryBasedExampleDatabase`.
    Stores interesting examples on disk.

### Testing strategy for this phase

Port bottom-up and test each layer before building on it:

1. **Unit test each module as you port it.** Choice types, float encoding, and utility
   types should all have comprehensive Rust tests before you start on ConjectureData.
2. **Test ConjectureData in isolation.** Verify choice recording, span tracking, status
   transitions. Port relevant parts of `test_server.py` that exercise data directly.
3. **Test the shrinker.** This is the hardest part. Write targeted tests for each
   shrinking strategy (integer minimization, float simplification, etc.) before
   integrating with the full shrinker.
4. **Integration test with protocol.** Once ConjectureRunner works, wire it into the
   server (replacing the Python bridge) and run the hegel-rust test suite. Start with
   simple tests (booleans, integers) and expand.
5. **Run hegel-rust tests after each sub-module.** Even if you expect failures for
   unported features, the passing tests confirm you haven't broken anything.

### Key challenges

- **Python's dynamic typing → Rust's static types.** The choice/data system uses union
  types (`int | str | bool | float | bytes`). Use Rust enums.
- **Thread-local state.** Python uses `ContextVar`. Use `thread_local!` in Rust.
- **Python exceptions for control flow.** `StopTest` and `UnsatisfiedAssumption` are
  used as control flow. Use `Result` types or custom error enums in Rust.
- **Random number generation.** Python uses `random.Random`. Use `rand` crate with a
  seedable RNG (`StdRng` or `ChaCha8Rng`).
- **Arbitrary precision integers.** Python integers have no size limit. Determine max
  ranges actually used and use `i128`/`u128` or `num-bigint` if needed.

### PyO3 exposure

Expose the engine to Python so the server can use it:

```python
from hegel_core_rs.engine import ConjectureRunner, ConjectureData, Status
```

The test function callback will cross the Python-Rust boundary via PyO3.

## Phase 4: Port Schema/Strategy Layer

**Goal:** Port the `from_schema()` function and all strategy implementations to Rust.

### What to port

Each schema type in `schema.py` maps to a strategy. In Rust, these become generators
that produce values directly (no need for the full Hypothesis strategy framework - we
just need the `draw_*` methods on ConjectureData).

| Schema type | Hypothesis strategy | Rust implementation approach |
|------------|--------------------|-----------------------------|
| `const` | `st.just()` | Return constant value |
| `sampled_from` | `st.sampled_from()` | `draw_integer()` to pick index |
| `one_of` | `st.one_of()` | `draw_integer()` to pick variant |
| `null` | `st.none()` | Return null |
| `boolean` | `BooleansStrategy` | `draw_boolean(p)` |
| `integer` | `st.integers()` | `draw_integer(min, max)` |
| `float` | `st.floats()` | `draw_float(min, max, ...)` |
| `string` | `st.text()` | `draw_string(min_size, max_size, ...)` |
| `binary` | `st.binary()` | `draw_bytes(min_size, max_size)` |
| `regex` | `st.from_regex()` | Regex-to-generator (see note) |
| `list` | `st.lists()` | Collection with `draw()` per element |
| `dict` | `st.dictionaries()` | Key-value pairs via collection |
| `tuple` | `st.tuples()` | Draw each element |
| `email` | `st.emails()` | Email generation |
| `url` | `urls()` | URL generation |
| `domain` | `domains()` | Domain name generation |
| `ipv4`/`ipv6` | `st.ip_addresses()` | IP address generation |
| `date`/`time`/`datetime` | `st.dates()` etc. | Date/time generation |

### Key insight

We do NOT need to port the full Hypothesis strategy framework (composition, `map()`,
`filter()`, `flatmap()`, `SearchStrategy` base class, etc.). The server only uses
strategies via `data.draw(strategy)`, which internally calls `strategy.do_draw(data)`.

In Rust, each schema type handler can directly call `data.draw_integer()`,
`data.draw_string()`, etc. The strategy abstraction is not needed.

### Regex strategy

`st.from_regex()` is the most complex strategy to port. It parses Python regex syntax
and generates matching strings. Options:

1. Port the Hypothesis regex strategy (complex, Python regex-specific)
2. Use the `regex` crate's AST parser + custom generator (cleaner)
3. Mark as CUT if too complex and not needed by hegel-rust tests

Check which regex features hegel-rust actually uses before investing effort here.

### Cache

The Python code caches strategies by SHA1 hash of the JSON schema. In Rust, use a
`HashMap` with `serde_json::Value` keys or similar.

## Phase 5: Port the Server Inner Loop

**Goal:** Port the remaining Python parts of `server.py` to Rust: `HegelState`,
`_run_test`, and `Variables`.

By this point, Phase 2 already ported the outer server loop
(`run_server_on_connection` dispatch) and Phase 3-4 ported the engine and strategies.
This phase connects them: the Rust server loop now calls Rust engine code directly
instead of bridging to Python.

### What to port

- `HegelState` - Per-test-run state, handles client commands (generate, start_span,
  stop_span, target, mark_complete, collections, pools)
- `_run_test()` - Orchestrates a single test: creates ConjectureRunner, runs test cases,
  handles shrinking, replays interesting examples
- `Variables` class - Variable pool management for stateful testing

### Key details

- **ThreadPoolExecutor** → `rayon` or `std::thread::spawn` with channels
- **CBOR message handling** → same ciborium code from Phase 2
- **Health checks** → Map health check names to enum variants
- **Settings** → Build Rust settings struct from run_test message parameters
- **Database** → Use the Rust DirectoryBasedExampleDatabase from Phase 3
- **Error handling** → Map Python exceptions (Flaky, StopTest, etc.) to Rust error types

### Removing the Python bridge

Once this phase is complete, the Python bridge module (`python_bridge.rs`) can be
deleted and the `pyo3` dependency removed. The entire pipeline is now pure Rust.

## Phase 6: Port the Test Server

**Goal:** Port `test_server.py` to Rust.

The CLI (`__main__.py`) was already ported in Phase 2. This phase handles the test
server, which is activated via `HEGEL_PROTOCOL_TEST_MODE`.

### Test server (`test_server.py` → `test_server.rs`)

Port all error simulation modes:
- `stop_test_on_generate`
- `stop_test_on_mark_complete`
- `stop_test_on_collection_more`
- `stop_test_on_new_collection`
- `error_response`
- `empty_test`

Activated via `HEGEL_PROTOCOL_TEST_MODE` environment variable (same as Python).

## Phase 7: Port Tests and Remove Python

**Goal:** Port the Python test suite to Rust and remove all remaining Python code.

### Steps

1. Port each test file from `tests/` to Rust integration tests
2. Port the test client (`tests/client/`) to Rust
3. Remove `src/hegel/` entirely
4. Remove `pyproject.toml`, `uv.lock`, and Python tooling config
5. Update `justfile` for Rust commands
6. Update CI workflow for Rust
7. Update `CLAUDE.md`

### Test porting order

1. `test_packet.py` → `tests/test_packet.rs` (small, self-contained)
2. `test_utils.py` → `tests/test_utils.rs`
3. `test_connection.py` → `tests/test_connection.rs`
4. `test_schema.py` → `tests/test_schema.rs`
5. `test_server.py` → `tests/test_server.rs`
6. `test_test_server.py` → `tests/test_test_server.rs`
7. `test_main.py` → `tests/test_main.rs`
8. `test_conformance.py` → `tests/test_conformance.rs`

## Phase 8: Final Cleanup

1. Remove PyO3 dependency (no longer needed)
2. Switch `Cargo.toml` from `cdylib` to pure binary/library
3. Run `scripts/check-porting-criteria.sh` to verify all acceptance criteria
4. Run hegel-rust test suite one final time
5. Update documentation

## Dependency Map

### Rust crates needed

| Crate | Purpose | Phase |
|-------|---------|-------|
| `pyo3` | Python-Rust bridge (temporary) | 2-7 |
| `crc32fast` | CRC32 checksums for protocol | 2 |
| `ciborium` | CBOR encoding/decoding | 2 |
| `clap` | CLI argument parsing | 6 |
| `serde` + `serde_json` | JSON schema parsing | 4 |
| `rand` | Random number generation | 3 |
| `crossbeam-channel` | Thread-safe channels | 2 |
| `regex-syntax` | Regex AST parsing (for from_regex) | 4 |
| `chrono` | Date/time types (for date/time schemas) | 4 |
| `num-bigint` | Arbitrary precision integers (if needed) | 3 |

### Dev dependencies

| Crate | Purpose |
|-------|---------|
| `cargo-llvm-cov` | Code coverage |
| `assert_cmd` | CLI integration testing |
| `tempfile` | Temporary files in tests |

## Risk Areas and Potential CUT Items

These are features that may prove difficult or impossible to port exactly. If any
cannot be ported, document them in `CUT.md` with detailed reasoning.

### Medium risk

- **`from_regex` strategy:** Python regex syntax differs from Rust's `regex` crate.
  Some Python-specific regex features may not have Rust equivalents. Check what
  hegel-rust tests actually exercise.

- **Email/URL/domain generators:** These are "provisional" in Hypothesis and have
  complex generation logic. May need to simplify or use third-party crates.

- **Exact shrinking behavior:** The shrinker has many heuristics. The Rust port
  doesn't need to be byte-for-byte identical, but must produce valid shrunk examples
  that pass the hegel-rust tests.

### Low risk

- **Float edge cases:** IEEE 754 behavior differs subtly across platforms. The
  encoding/decoding should be straightforward but edge cases need testing.

- **Database format compatibility:** The database stores examples on disk. The Rust
  implementation can use a new format as long as it works correctly.

- **Unicode handling:** Python and Rust handle Unicode differently (Python uses UCS-4
  internally, Rust uses UTF-8). String generation must produce valid UTF-8 that
  matches the protocol's expectations.

### Not needed (explicitly excluded)

- Crosshair support
- hypothesis-urandom backend (only needed for Antithesis CI, not for core functionality -
  can be added later as a Rust feature)
- Django/numpy/pandas strategy integrations
- Pytest integration
- Hypothesis CLI tools
- Stateful testing internals (the server only orchestrates, the state machine logic is
  in the client libraries)
