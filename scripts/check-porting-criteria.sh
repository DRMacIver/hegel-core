#!/usr/bin/env bash
# Check whether all porting acceptance criteria are met.
#
# This script is designed to be used as a Claude Code stop hook. It checks:
# 1. `cargo build --release` produces a hegel binary
# 2. `cargo test` passes with 100% line coverage
# 3. The hegel-rust test suite passes against our binary
# 4. No Python files remain outside reference/ and scripts/
#
# Exit codes:
#   0 - All criteria met (or emergency stop accepted)
#   1 - Criteria not met, stop blocked
#
# Emergency stop protocol:
#   If the agent's tool input contains "EMERGENCY_STOP", this script implements a
#   two-phase confirmation. The first emergency request is rejected with a prompt
#   to try harder. The second consecutive emergency request (with no git changes
#   in between) is accepted.
#
# Usage as a Claude Code stop hook (in settings.json):
#   {
#     "hooks": {
#       "Stop": [{
#         "type": "command",
#         "command": "./scripts/check-porting-criteria.sh"
#       }]
#     }
#   }

set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$PROJECT_DIR"

STOP_STATE_FILE="$PROJECT_DIR/.porting-stop-state"
TOOL_INPUT="${CLAUDE_TOOL_INPUT:-}"
FAILURES=()

# --- Emergency stop check ---
check_emergency_stop() {
    if echo "$TOOL_INPUT" | grep -qi "EMERGENCY_STOP"; then
        CURRENT_SHA="$(git rev-parse HEAD 2>/dev/null || echo 'unknown')"

        if [[ -f "$STOP_STATE_FILE" ]]; then
            PREVIOUS_SHA="$(cat "$STOP_STATE_FILE")"
            if [[ "$CURRENT_SHA" == "$PREVIOUS_SHA" ]]; then
                echo "Emergency stop accepted. No changes since last emergency request."
                echo "Review CUT.md for details on what could not be ported."
                rm -f "$STOP_STATE_FILE"
                exit 0
            else
                echo "Changes detected since your last emergency stop request."
                echo "If you're still stuck, request EMERGENCY_STOP again without making changes."
                echo "$CURRENT_SHA" > "$STOP_STATE_FILE"
                exit 1
            fi
        else
            echo "$CURRENT_SHA" > "$STOP_STATE_FILE"
            echo "Are you sure you need to stop? Have you:"
            echo "  - Checked the reference implementations in reference/?"
            echo "  - Tried a different approach to the blocking issue?"
            echo "  - Updated CUT.md with what you can't port and why?"
            echo ""
            echo "If you're truly stuck, request EMERGENCY_STOP again without making"
            echo "any changes. The stop will be accepted on the second request."
            exit 1
        fi
    fi

    # Clear emergency state on non-emergency stop attempts
    rm -f "$STOP_STATE_FILE"
}

# --- Criterion 1: cargo build produces a binary ---
check_build() {
    echo "Checking: cargo build --release..."
    if ! cargo build --release 2>/dev/null; then
        FAILURES+=("cargo build --release failed")
        return
    fi
    if [[ ! -x "$PROJECT_DIR/target/release/hegel" ]]; then
        FAILURES+=("Binary target/release/hegel not found after build")
    fi
    echo "  OK"
}

# --- Criterion 2: cargo test with 100% coverage ---
check_coverage() {
    echo "Checking: cargo test with coverage..."
    if ! command -v cargo-llvm-cov &>/dev/null; then
        FAILURES+=("cargo-llvm-cov not installed (run: cargo install cargo-llvm-cov)")
        return
    fi
    if ! cargo llvm-cov --fail-under-lines 100 2>&1; then
        FAILURES+=("Coverage is below 100%")
    fi
    echo "  OK"
}

# --- Criterion 3: hegel-rust test suite passes ---
check_hegel_rust_tests() {
    echo "Checking: hegel-rust test suite..."
    if ! "$PROJECT_DIR/scripts/run-hegel-rust-tests.sh" 2>&1; then
        FAILURES+=("hegel-rust test suite failed")
    fi
    echo "  OK"
}

# --- Criterion 4: No Python files outside reference/ and scripts/ ---
check_no_python() {
    echo "Checking: no Python files outside reference/ and scripts/..."
    PYTHON_FILES=$(find "$PROJECT_DIR" \
        -name '*.py' \
        -not -path "$PROJECT_DIR/reference/*" \
        -not -path "$PROJECT_DIR/scripts/*" \
        -not -path "$PROJECT_DIR/.hegel-rust-tests/*" \
        -not -path "$PROJECT_DIR/target/*" \
        -not -path "$PROJECT_DIR/.git/*" \
        -not -path "$PROJECT_DIR/.venv/*" \
        2>/dev/null || true)

    if [[ -n "$PYTHON_FILES" ]]; then
        FAILURES+=("Python files found outside reference/ and scripts/:")
        while IFS= read -r f; do
            FAILURES+=("  $f")
        done <<< "$PYTHON_FILES"
    fi
    echo "  OK"
}

# --- Main ---
echo "=== Checking porting acceptance criteria ==="
echo ""

# Check for emergency stop first
check_emergency_stop

# Run all checks
check_build
check_coverage
check_hegel_rust_tests
check_no_python

echo ""

if [[ ${#FAILURES[@]} -eq 0 ]]; then
    echo "=== All criteria met! Porting is complete. ==="
    exit 0
else
    echo "=== CRITERIA NOT MET ==="
    echo ""
    for f in "${FAILURES[@]}"; do
        echo "  - $f"
    done
    echo ""
    echo "The porting is not complete. Keep working on the remaining items."
    echo "If you believe you've ported everything possible, include EMERGENCY_STOP"
    echo "in your response and update CUT.md with what couldn't be ported."
    exit 1
fi
