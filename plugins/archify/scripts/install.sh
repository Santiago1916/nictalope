#!/bin/sh
# Instala el skill de Archify en el proyecto (nunca con --global: no toca la configuración global
# del agente). Lo llama la acción «Archify: instalar en este proyecto» del plugin.
#
# Uso: install.sh <agente de nictalope> [--pr]
#   <agente>: el que detectó nictalope en el panel (claude, codex, opencode, cursor, copilot);
#             vacío o desconocido: pregunta.
#   --pr:     instala archify-pr (el compañero para recorrer PRs) en vez de archify.
export ARCHIFY_UPDATE_CHECK_DISABLED=1 ARCHIFY_UPDATE_NOTICE_DISABLED=1

agent="$1"
skill="archify"
[ "$2" = "--pr" ] && skill="archify-pr"

case "$agent" in
  claude) target=claude-code ;;
  codex) target=codex ;;
  opencode) target=opencode ;;
  cursor) target=cursor ;;
  copilot) target=github-copilot ;;
  *) target="" ;;
esac

if [ -z "$target" ]; then
  echo "El panel enfocado no tiene un agente que Archify conozca${agent:+ ($agent)}."
  echo "¿Para qué agente lo instalo?"
  echo "  1) Claude Code   2) Codex   3) opencode   4) Cursor   5) GitHub Copilot"
  printf 'Elige (1-5, Enter cancela): '
  read -r n || n=""
  case "$n" in
    1) target=claude-code ;;
    2) target=codex ;;
    3) target=opencode ;;
    4) target=cursor ;;
    5) target=github-copilot ;;
    *) echo "Cancelado: no se instaló nada."; exit 0 ;;
  esac
fi

if ! command -v npx >/dev/null 2>&1; then
  echo "✗ Archify se instala con npx, que viene con Node.js, y npx no está en el PATH."
  echo "  Instala Node 18 o más nuevo (https://nodejs.org, o «brew install node» en macOS) y vuelve a intentarlo."
  exit 1
fi

root=$(git rev-parse --show-toplevel 2>/dev/null || pwd)
cd "$root" || exit 1

set -- npx -y skills@latest add https://archify.si --skill "$skill" --agent "$target" --copy --yes
echo "Archify: instalar el skill «$skill» para $target, solo en este proyecto."
echo "  Carpeta: $root"
echo "  Comando: $*"
printf '¿Instalar? [s/N] '
read -r ok || ok=""
case "$ok" in
  s|S|si|sí|Si|Sí|y|Y|yes) ;;
  *) echo "Cancelado: no se instaló nada."; exit 0 ;;
esac

"$@" || { echo "✗ La instalación falló (el motivo está arriba)."; exit 1; }

for d in .claude/skills .agents/skills .opencode/skills .cursor/skills .github/skills; do
  if [ -f "$d/$skill/bin/archify.mjs" ]; then
    node "$d/$skill/bin/archify.mjs" doctor >/dev/null 2>&1 && echo "✓ Archify listo en $root/$d/$skill"
    break
  fi
done
echo "Si el agente ya estaba abierto, ciérralo y vuelve a abrirlo para que vea el skill."
