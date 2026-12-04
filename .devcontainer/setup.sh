#!/usr/bin/env bash
set -euo pipefail

echo "==> Post-create setup for SharpLsp development..."

cargo install cargo-llvm-cov

# .NET tools
(cd src/sidecars && dotnet tool restore)

# VS Code extension dependencies
cd src/editors/vscode && npm ci && cd ../../..

echo "==> Setup complete."
