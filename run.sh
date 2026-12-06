#!/usr/bin/env bash
# Update, build and run Mycel.
#   ./run.sh          the app
#   ./run.sh bench    the benchmark (extra options are passed on, e.g. --seconds 10)
#   ./run.sh test     the tests
set -euo pipefail
cd "$(dirname "$0")"

if ! command -v cargo >/dev/null; then
    echo "Rust isn't installed. On CachyOS: sudo pacman -S rustup && rustup default stable"
    exit 1
fi

if git rev-parse --git-dir >/dev/null 2>&1 && [ -z "$(git status --porcelain)" ]; then
    git pull --ff-only --quiet || echo "(couldn't pull, building what's here)"
fi

export MYCEL_COMMIT="$(git rev-parse --short HEAD 2>/dev/null || echo local)"
mode="${1:-app}"
[ $# -gt 0 ] && shift

case "$mode" in
    bench) cargo build --release -p mycel-bench && exec ./target/release/mycel-bench "$@" ;;
    test) exec cargo test --release --workspace ;;
    *) cargo build --release -p mycel-app && exec ./target/release/mycel "$@" ;;
esac
