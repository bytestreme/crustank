#!/bin/zsh
set -eu
cd "$(dirname "$0")"
export VIRTUAL_ENV="$PWD/../.venv"
"$VIRTUAL_ENV/bin/maturin" develop --release --uv --quiet
echo "crustank module is ready in .venv"
