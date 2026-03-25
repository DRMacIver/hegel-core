#!/usr/bin/env bash
# Check whether all porting acceptance criteria are met.
#
# This script is designed to be used as a Claude Code stop hook. It outputs
# JSON to block stopping when criteria aren't met.
#
# Acceptance criteria:
# 1. `cargo build --release` produces a hegel binary
# 2. `cargo test` passes with 100% line coverage
# 3. The hegel-rust test suite passes against our binary
# 4. No Python files remain outside reference/ and scripts/
#
# Emergency stop protocol:
#   If the agent's last message contains "EMERGENCY_STOP", this script
#   implements a two-phase confirmation. First request: rejected. Second
#   consecutive request with no git changes in between: accepted.

set -uo pipefail

PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$PROJECT_DIR"

STOP_STATE_FILE="$PROJECT_DIR/.porting-stop-state"
FAILURES=()

# Read hook input from stdin
HOOK_INPUT="$(cat)"

# --- Emergency stop check ---
check_emergency_stop() {
    if echo "$HOOK_INPUT" | grep -qi "EMERGENCY_STOP"; then
        CURRENT_SHA="$(git rev-parse HEAD 2>/dev/null || echo 'unknown')"

        if [[ -f "$STOP_STATE_FILE" ]]; then
            PREVIOUS_SHA="$(cat "$STOP_STATE_FILE")"
            if [[ "$CURRENT_SHA" == "$PREVIOUS_SHA" ]]; then
                rm -f "$STOP_STATE_FILE"
                echo '{"decision": "allow", "reason": "Emergency stop accepted. No changes since last request. Review CUT.md."}'
                exit 0
            else
                echo "$CURRENT_SHA" > "$STOP_STATE_FILE"
                echo '{"decision": "block", "reason": "Changes detected since last EMERGENCY_STOP. Request again without making changes."}'
                exit 0
            fi
        else
            echo "$CURRENT_SHA" > "$STOP_STATE_FILE"
            echo '{"decision": "block", "reason": "Are you sure? Try harder first. Check reference/, try different approaches, update CUT.md. Request EMERGENCY_STOP again with no changes to confirm."}'
            exit 0
        fi
    fi

    # Clear emergency state on non-emergency stop attempts
    rm -f "$STOP_STATE_FILE"
}

# --- Criterion 1: cargo build produces a binary ---
check_build() {
    if ! cargo build --release 2>/dev/null; then
        FAILURES+=("cargo build --release failed")
        return
    fi
    if [[ ! -x "$PROJECT_DIR/target/release/hegel" ]]; then
        FAILURES+=("Binary target/release/hegel not found after build")
    fi
}

# --- Criterion 2: cargo test with 100% coverage ---
check_coverage() {
    if ! command -v cargo-llvm-cov &>/dev/null; then
        FAILURES+=("cargo-llvm-cov not installed (run: cargo install cargo-llvm-cov)")
        return
    fi
    if ! cargo llvm-cov --fail-under-lines 100 &>/dev/null; then
        FAILURES+=("cargo test coverage is below 100%")
    fi
}

# --- Criterion 3: hegel-rust test suite passes ---
check_hegel_rust_tests() {
    if ! "$PROJECT_DIR/scripts/run-hegel-rust-tests.sh" &>/dev/null; then
        FAILURES+=("hegel-rust test suite failed")
    fi
}

# --- Criterion 4: No Python files outside reference/ and scripts/ ---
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
        -not -path "*/.venv/*" \
        2>/dev/null || true)

    if [[ -n "$python_files" ]]; then
        local count
        count=$(echo "$python_files" | wc -l | tr -d ' ')
        FAILURES+=("$count Python files found outside reference/ and scripts/")
    fi
}

# --- Main ---

# Check for emergency stop first
check_emergency_stop

# Run fast checks first; skip slow ones if we already have failures
check_no_python
check_build

# Only run expensive checks if fast checks pass
if [[ ${#FAILURES[@]} -eq 0 ]]; then
    check_coverage
fi

if [[ ${#FAILURES[@]} -eq 0 ]]; then
    check_hegel_rust_tests
fi

if [[ ${#FAILURES[@]} -eq 0 ]]; then
    echo '{"decision": "allow", "reason": "All porting criteria met."}'
else
    # Build failure message
    FAIL_MSG="Porting criteria not met:"
    for f in "${FAILURES[@]}"; do
        FAIL_MSG="$FAIL_MSG\n- $f"
    done
    FAIL_MSG="$FAIL_MSG\n\nKeep working. Include EMERGENCY_STOP if truly stuck."

    # Escape for JSON (newlines → \n, quotes → \")
    FAIL_MSG_ESCAPED=$(echo -e "$FAIL_MSG" | python3 -c 'import sys,json; print(json.dumps(sys.stdin.read()).strip("\""))')

    echo "{\"decision\": \"block\", \"reason\": \"$FAIL_MSG_ESCAPED\"}"
fi
