#!/usr/bin/env bash
# Check whether all porting acceptance criteria are met.
#
# Priority order:
# 1. cargo test must pass (most important — never break tests)
# 2. hegel-rust test suite must pass
# 3. cargo coverage must meet threshold
# 4. No Python files remain (only checked if everything else passes)

set -uo pipefail

PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$PROJECT_DIR"

FAILURES=()

# Read hook input from stdin
HOOK_INPUT="$(cat)"

# --- Criterion 1: cargo test passes ---
check_cargo_test() {
    if ! timeout 600 cargo test --lib --quiet 2>/dev/null; then
        FAILURES+=("cargo test failed or timed out — fix test failures first!")
    fi
}

# --- Criterion 2: cargo build produces a binary ---
check_build() {
    if ! cargo build --release 2>/dev/null; then
        FAILURES+=("cargo build --release failed")
        return
    fi
    if [[ ! -x "$PROJECT_DIR/target/release/hegel" ]]; then
        FAILURES+=("Binary target/release/hegel not found after build")
    fi
}

# --- Criterion 3: hegel-rust test suite passes ---
check_hegel_rust_tests() {
    if ! timeout 600 "$PROJECT_DIR/scripts/run-hegel-rust-tests.sh" &>/dev/null; then
        FAILURES+=("hegel-rust test suite failed or timed out (10 min limit)")
    fi
}

# --- Criterion 4: cargo test coverage ---
check_coverage() {
    if ! command -v cargo-llvm-cov &>/dev/null; then
        FAILURES+=("cargo-llvm-cov not installed (run: cargo install cargo-llvm-cov)")
        return
    fi
    if ! timeout 600 cargo llvm-cov --fail-under-lines 30 &>/dev/null; then
        FAILURES+=("cargo test coverage is below 30% or timed out")
    fi
}

# --- Criterion 5: No Python files outside reference/ and scripts/ ---
check_no_python() {
    local python_files
    python_files=$(find "$PROJECT_DIR" \
        -name '*.py' \
        -not -path "$PROJECT_DIR/reference/*" \
        -not -path "$PROJECT_DIR/scripts/*" \
        -not -path "$PROJECT_DIR/.hegel-rust-tests/*" \
        -not -path "$PROJECT_DIR/target/*" \
        -not -path "$PROJECT_DIR/.git/*" \
        -not -path "$PROJECT_DIR/build/*" \
        -not -path "$PROJECT_DIR/sdk/*" \
        -not -path "$PROJECT_DIR/.github/*" \
        -not -path "*/.venv/*" \
        2>/dev/null || true)

    if [[ -n "$python_files" ]]; then
        local count
        count=$(echo "$python_files" | wc -l | tr -d ' ')
        FAILURES+=("$count Python files found outside reference/ and scripts/. REMEMBER: Your top priority is keeping ALL tests passing. Do NOT delete any Python file until its Rust replacement is fully working and validated by the existing test suite. Port incrementally — one module at a time.")
    fi
}

# --- Main ---

# Check tests first — these are the most important
check_cargo_test

# Only check further if tests pass
if [[ ${#FAILURES[@]} -eq 0 ]]; then
    check_build
fi

if [[ ${#FAILURES[@]} -eq 0 ]]; then
    check_hegel_rust_tests
fi

if [[ ${#FAILURES[@]} -eq 0 ]]; then
    check_coverage
fi

# Only check Python files if everything else passes
if [[ ${#FAILURES[@]} -eq 0 ]]; then
    check_no_python
fi

if [[ ${#FAILURES[@]} -eq 0 ]]; then
    echo '{"decision": "allow", "reason": "All porting criteria met."}'
else
    # Build failure message
    FAIL_MSG="Porting criteria not met:"
    for f in "${FAILURES[@]}"; do
        FAIL_MSG="$FAIL_MSG\n- $f"
    done
    FAIL_MSG="$FAIL_MSG\n\nKeep working."

    # Escape for JSON
    FAIL_MSG_ESCAPED=$(echo -e "$FAIL_MSG" | python3 -c 'import sys,json; print(json.dumps(sys.stdin.read()).strip("\""))')

    echo "{\"decision\": \"block\", \"reason\": \"$FAIL_MSG_ESCAPED\"}"
fi
