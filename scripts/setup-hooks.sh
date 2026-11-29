#!/usr/bin/env bash
# Activa los hooks del repo (validación de mensajes de commit).
set -euo pipefail
cd "$(dirname "$0")/.."
git config core.hooksPath scripts/hooks
echo "✓ hooks activados (scripts/hooks)"
