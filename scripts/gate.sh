#!/usr/bin/env bash
# ObNote local regression gate — run before every push.
#
#   scripts/gate.sh            fmt + build (-D warnings) + test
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

step "cargo fmt --check"
if ! cargo fmt --check; then
    echo "GATE FAIL: formatting. Run 'cargo fmt' and re-run." >&2
    exit 1
fi

step "cargo build (RUSTFLAGS=-D warnings)"
RUSTFLAGS="-D warnings" cargo build

step "cargo test (RUSTFLAGS=-D warnings)"
RUSTFLAGS="-D warnings" cargo test

if [[ "${1:-}" == "--clippy" ]]; then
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
