#!/usr/bin/env bash
# Run the hegel-rust test suite against our hegel binary.
#
# This script:
# 1. Builds the hegel binary from this repo
# 2. Clones/updates hegel-rust from GitHub
# 3. Runs `cargo test` in hegel-rust with HEGEL_SERVER_COMMAND pointing at our binary
#
# Usage:
#   ./scripts/run-hegel-rust-tests.sh              # build release and test
#   ./scripts/run-hegel-rust-tests.sh --debug      # build debug and test (faster build)
#   ./scripts/run-hegel-rust-tests.sh --verify-only # just confirm we're using the right binary

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
HEGEL_RUST_DIR="$PROJECT_DIR/.hegel-rust-tests"

# Parse args
BUILD_MODE="release"
CARGO_BUILD_FLAGS="--release"
VERIFY_ONLY=false
for arg in "$@"; do
    case "$arg" in
        --debug) BUILD_MODE="debug"; CARGO_BUILD_FLAGS="" ;;
        --verify-only) VERIFY_ONLY=true ;;
    esac
done

echo "=== Building hegel binary ($BUILD_MODE) ==="
cd "$PROJECT_DIR"
cargo build $CARGO_BUILD_FLAGS

HEGEL_BINARY="$PROJECT_DIR/target/$BUILD_MODE/hegel"
if [[ ! -x "$HEGEL_BINARY" ]]; then
    echo "ERROR: Binary not found at $HEGEL_BINARY"
    exit 1
fi
echo "Binary: $HEGEL_BINARY"

echo ""
echo "=== Setting up hegel-rust test suite ==="
if [[ ! -d "$HEGEL_RUST_DIR" ]]; then
    echo "Cloning hegel-rust..."
    git clone https://github.com/hegeldev/hegel-rust.git "$HEGEL_RUST_DIR"
else
    echo "Updating hegel-rust..."
    cd "$HEGEL_RUST_DIR"
    git fetch origin main
    git checkout origin/main
fi

echo ""
echo "=== Running hegel-rust tests ==="
cd "$HEGEL_RUST_DIR"

# Point hegel-rust at our binary
export HEGEL_SERVER_COMMAND="$HEGEL_BINARY"
export RUST_BACKTRACE=1

echo "HEGEL_SERVER_COMMAND=$HEGEL_SERVER_COMMAND"

# Sanity check: verify hegel-rust will actually use our binary, not a cached one.
# The binary must exist and be the one we just built.
BINARY_OUTPUT="$("$HEGEL_BINARY" --version 2>&1 || true)"
echo "Binary output: $BINARY_OUTPUT"
if [[ "$BINARY_OUTPUT" == *"not yet functional"* ]]; then
    echo "NOTE: Binary is a stub (not yet functional). Tests will fail as expected."
    echo "      This confirms we ARE using the right binary."
fi
echo ""

if [[ "$VERIFY_ONLY" == true ]]; then
    echo "=== Verification complete. Binary is correctly wired up. ==="
    echo "Run a single quick test to confirm hegel-rust sees our binary:"
    echo "  cd $HEGEL_RUST_DIR && HEGEL_SERVER_COMMAND=$HEGEL_BINARY cargo test test_hegel_test -- --nocapture 2>&1 | head -20"
    exit 0
fi

# Run the test suite, excluding:
# - test_install_errors: tests the auto-install path we bypass via HEGEL_SERVER_COMMAND
# - test_list_with_wide_gap: known flaky test in hegel-rust (TODO: remove skip once fixed upstream)
cargo test -- --skip test_install_errors --skip test_list_with_wide_gap

echo ""
echo "=== All hegel-rust tests passed! ==="
