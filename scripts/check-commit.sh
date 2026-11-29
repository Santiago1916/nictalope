#!/usr/bin/env bash
# Valida un mensaje de commit (o título de PR) con Conventional Commits.
# Uso: scripts/check-commit.sh "feat(pet): add fox"   o   scripts/check-commit.sh -f .git/COMMIT_EDITMSG
set -euo pipefail
if [[ "${1:-}" == "-f" ]]; then msg=$(head -n1 "$2"); else msg="${1:-}"; fi
types='feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert'
re="^(${types})(\([a-z0-9-]+\))?!?: .{3,72}$"
if [[ "$msg" =~ ^(Merge|Revert\ \") ]]; then exit 0; fi
# GitHub agrega " (#123)" al fusionar con squash: no cuenta para el largo del resumen.
if [[ "$msg" =~ ^(.*)\ \(#[0-9]+\)$ ]]; then msg="${BASH_REMATCH[1]}"; fi
if [[ ! "$msg" =~ $re ]]; then
  echo "✗ Mensaje inválido: \"$msg\"" >&2
  echo "  Formato: <tipo>(<alcance opcional>): <resumen en imperativo, 3-72 caracteres>" >&2
  echo "  Tipos: ${types//|/, }" >&2
  echo "  Ejemplo: feat(pet): add a fox that reacts to agents" >&2
  exit 1
fi
if [[ -n "${2:-}" && "${1:-}" == "-f" ]] && grep -qiE '^(co-authored-by: .*(claude|copilot|anthropic|openai)|.*generated with \[?claude)' "$2"; then
  echo "✗ Este proyecto no usa trailers de autoría de herramientas de IA." >&2
  exit 1
fi
