#!/usr/bin/env bash
# ObNote local regression gate — run before every push.
#
#   scripts/gate.sh            fmt + build (-D warnings) + test + bench budgets
#   scripts/gate.sh --skip-bench
#                              skip the performance-budget step
#   scripts/gate.sh --clippy   also run clippy (report-only for now:
#                              87 pre-existing warnings, see audit P0;
#                              becomes gating once the backlog is 0)
#
# Fails fast on the first red step. Mirrors .github/workflows/ci.yml
# so a green gate here means CI should be green too.
set -euo pipefail
cd "$(dirname "$0")/.."

export PATH="$HOME/.cargo/bin:$PATH"

step() { printf '\n==> %s\n' "$1"; }
now() { date +%s; }
T0=$(now)

step "contract drift check (docs/contract.json -> generated surfaces)"
if ! command -v python3 >/dev/null 2>&1; then
    echo "GATE FAIL: python3 not found (needed for scripts/gen-contract.py --check)." >&2
    exit 1
fi
if ! python3 scripts/gen-contract.py --check; then
    echo "GATE FAIL: contract generated files drifted. Run 'python3 scripts/gen-contract.py' and commit the result." >&2
    exit 1
fi

step "cargo fmt --check"
if ! cargo fmt --check; then
    echo "GATE FAIL: formatting. Run 'cargo fmt' and re-run." >&2
    exit 1
fi

step "cargo build (RUSTFLAGS=-D warnings)"
RUSTFLAGS="-D warnings" cargo build

step "cargo test (RUSTFLAGS=-D warnings)"
RUSTFLAGS="-D warnings" cargo test

# Performance budgets (docs/benchmarks.md): ignored bench test,
# debug budgets here; CI also runs the release budgets on ubuntu.
# Over-budget prints which item and by how much, then gate is red.
SKIP_BENCH=0
for arg in "$@"; do
    [[ "$arg" == "--skip-bench" ]] && SKIP_BENCH=1
done
if [[ "$SKIP_BENCH" == "0" ]]; then
    step "bench budgets (cargo test bench_budgets -- --ignored)"
    if ! cargo test bench_budgets -- --ignored --nocapture; then
        echo "GATE FAIL: performance budget exceeded (see above)." >&2
        exit 1
    fi
else
    echo
    echo "==> bench budgets skipped (--skip-bench)"
fi

if [[ " $* " == *" --clippy "* ]]; then
    step "cargo clippy --all-targets (report-only)"
    cargo clippy --all-targets || true
fi

# target/ governance: warn, never delete anything automatically.
if [[ -d target ]]; then
    SIZE_MB=$(du -sm target 2>/dev/null | cut -f1 || echo 0)
    SIZE_GB=$(( SIZE_MB / 1024 ))
    echo
    echo "target/ size: ${SIZE_GB}G"
    if [[ "${SIZE_GB:-0}" -ge 10 ]]; then
        cat <<'EOF'
WARNING: target/ is large. Safe cleanup (only rebuild artifacts,
no source or vault data):
  cargo clean            # full clean, next build is cold
  rm -rf target/release  # or just the profile you don't use
Optional speedups: install sccache and set RUSTC_WRAPPER=sccache,
or point CARGO_TARGET_DIR at a larger disk.
EOF
    fi
fi

echo
echo "GATE PASS in $(( $(now) - T0 ))s"
