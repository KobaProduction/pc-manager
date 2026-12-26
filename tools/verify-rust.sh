#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

set --
case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) set -- +1.95.0-x86_64-pc-windows-msvc ;;
esac

python tools/test_rust_architecture.py
python tools/rust-quality.py --architecture
quality=tools/rust-quality/Cargo.toml
cargo "$@" fmt --manifest-path "$quality" -- --check
cargo "$@" test --locked --manifest-path "$quality"
python tools/rust-quality.py
cargo "$@" fmt --all -- --check
python tools/rust-quality.py --clippy
cargo "$@" test --locked --workspace
cargo "$@" build --locked --workspace
python tests/git_version_tests.py
python tests/test_home_assistant_client.py
