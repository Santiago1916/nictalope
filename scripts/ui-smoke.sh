#!/usr/bin/env bash
# Prueba de humo de la interfaz: abre la app real varias veces, cada una con un escenario (los ganchos
# NICTALOPE_DEMO_* de src/app.rs y sus vistas) y una captura de la ventana, y falla si la app se cae,
# entra en pánico o la captura sale vacía o de un solo color.
#
# Uso: scripts/ui-smoke.sh [--bin <binario>] [--out <carpeta>] [--only nombre,nombre] [--list]
#   --bin    binario a probar (por defecto target/debug/nictalope, que se compila si falta)
#   --out    dónde quedan los PNG, los logs y summary.md (por defecto target/ui-smoke)
#   --only   corre solo esos escenarios (ver --list)
# Variables: UI_SMOKE_DELAY_MS (cuándo se toma la captura, 6000), UI_SMOKE_TIMEOUT (segundos por
# escenario antes de darlo por colgado, 60), UI_SMOKE_JOBS (escenarios a la vez, 1; con más, cada
# ventana se abre corrida). Si existe $GITHUB_STEP_SUMMARY, se le agrega la tabla de resultados.
#
# Todo es aislado: config, estado, repo de demo y transcript sintético viven en un temporal; la carpeta
# de Claude de las métricas es la del temporal (no se lee ~/.claude) y el shell no carga tu .zshrc.
# Corre en Linux (con un servidor X: xvfb-run en la CI), macOS y Windows (Git Bash).
set -uo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN=""
OUT="$ROOT/target/ui-smoke"
ONLY=""
LIST=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --bin) BIN=$2; shift 2 ;;
        --out) OUT=$2; shift 2 ;;
        --only) ONLY=",$2,"; shift 2 ;;
        --list) LIST=1; shift ;;
        -h | --help) sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "opción desconocida: $1" >&2; exit 2 ;;
    esac
done

DELAY=${UI_SMOKE_DELAY_MS:-6000}
TIMEOUT=${UI_SMOKE_TIMEOUT:-60}
JOBS=${UI_SMOKE_JOBS:-1}
[[ "$JOBS" =~ ^[1-9][0-9]*$ ]] || { echo "ui-smoke: UI_SMOKE_JOBS tiene que ser un entero >= 1" >&2; exit 2; }
IS_WINDOWS=0
[[ "${OS:-}" == "Windows_NT" ]] && IS_WINDOWS=1
# En macOS `cmd+p` es ⌘P; en Linux y Windows `Combo::physical` lo traduce a Ctrl+Shift+P.
PALETTE_KEY=cmd+p
[[ "$(uname -s)" != "Darwin" ]] && PALETTE_KEY=ctrl+shift+p

# Git Bash convierte a su antojo los valores con `/` y `:` que se pasan a programas nativos
# (p. ej. "review:src/carrito.rs:2:…"): se desactiva y las rutas se pasan ya en formato Windows.
export MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' MSYS2_ENV_CONV_EXCL='*'
native() { if [[ $IS_WINDOWS == 1 ]] && command -v cygpath >/dev/null; then cygpath -w "$1"; else printf '%s' "$1"; fi; }

PY=""
for p in python3 python; do
    if command -v "$p" >/dev/null && "$p" -c 'import sys; sys.exit(sys.version_info < (3, 8))' 2>/dev/null; then PY=$p; break; fi
done
[[ -n "$PY" ]] || { echo "ui-smoke: hace falta python3 (solo la biblioteca estándar)" >&2; exit 2; }
SHOT_PY=$(native "$ROOT/scripts/ui-shot.py")

# ------------------------------------------------------------------ escenarios
# nombre | descripción | variables (separadas por `;`) | config extra, opcional (TOML que se agrega al
# config base solo en ese escenario, `\n` = salto de línea; sin repetir tablas del base). Todos teclean
# lo mismo en el panel, así la captura del arranque sirve de referencia: cada escenario tiene que
# cambiar la pantalla.
# Los paneles acoplados (Navegador, Notas, Métricas de sistema) se abren con los atajos ctrl+alt+… del
# [keys] del config base, todos en el mismo cuadro: varios `at:x:y` en un cuadro solo registran el último.
DOCK="NICTALOPE_DEMO_INPUT_MS=2500;NICTALOPE_DEMO_INPUT"
BROWSER_BOTTOM="[browser]\ndock = 'bottom'"
# La página fija de navegador-formulario (form.html, más abajo), en píxeles CSS: el nombre, Tab al
# correo, doble clic en «palabra» y Enviar, que abre un confirm(); la captura muestra el diálogo encima.
FORM_STEPS="page:140:42,text:Ana,key:tab,text:ana@ejemplo.dev,pagedbl:130:160,page:60:205"
# navegador-elemento: «Elegir» sobre la misma página, el puntero encima de Enviar (resaltado), clic y lo
# que hay que cambiar; la captura muestra la tarjeta con el elemento.
PICK_STEPS="pick,move:60:205,wait:700,page:60:205,wait:1500,text:Que sea azul"
ALL_PETS="[pet]\nkinds = ['buho', 'gato', 'zorro', 'fantasma', 'robot', 'perro', 'pinguino', 'rana', 'pulpo', 'capibara', 'ajolote', 'mapache', 'dragon', 'conejo', 'panda', 'tortuga', 'abeja']"
SCENARIOS=(
    "arranque|Arranque con un panel y texto|"
    "paleta|Paleta de comandos (⌘P)|NICTALOPE_DEMO_INPUT=$PALETTE_KEY;NICTALOPE_DEMO_INPUT_MS=2500"
    "ajustes-diseno|Ajustes: Diseño|NICTALOPE_DEMO_SETTINGS=design;NICTALOPE_DEMO_SETTINGS_MS=2500"
    "ajustes-distribucion|Ajustes: Distribución|NICTALOPE_DEMO_SETTINGS=layout;NICTALOPE_DEMO_SETTINGS_MS=2500"
    "bienvenida|Bienvenida: paso de diseño con vista previa|NICTALOPE_WELCOME=1;NICTALOPE_DEMO_WELCOME=design:hover=paper"
    "demo-permiso|Agente de demostración pidiendo permiso|NICTALOPE_TYPE=;NICTALOPE_WELCOME=1;NICTALOPE_DEMO_WELCOME=start:demo;NICTALOPE_SHOT_DELAY_MS=9500"
    "mascotas|Las 17 mascotas y su tarjeta (como con el cursor encima)|NICTALOPE_DEMO_PET_CARD=1|$ALL_PETS"
    "lector|Lector de la respuesta|NICTALOPE_DEMO_READER=@TRANSCRIPT@;NICTALOPE_DEMO_ACTION=reader;NICTALOPE_DEMO_ACTION_MS=3000"
    "metricas|Métricas de uso|NICTALOPE_DEMO_ACTION=metrics;NICTALOPE_DEMO_ACTION_MS=3000"
    "vuelo|Grabadora de vuelo|NICTALOPE_DEMO_FLIGHT=@TRANSCRIPT@;NICTALOPE_DEMO_ACTION=flight;NICTALOPE_DEMO_ACTION_MS=3000"
    "intentos-viejos|Limpiar intentos viejos: la confirmación con un worktree y una rama sueltos|NICTALOPE_DEMO_ATTEMPTS=sweep:0;NICTALOPE_DEMO_ATTEMPTS_MS=3000"
    "revision|Revisión del diff con un comentario|NICTALOPE_DEMO_ACTION=review:src/carrito.rs:3:¿Y si la lista viene vacía?;NICTALOPE_DEMO_ACTION_MS=3500"
    "commit|Revisión con el cuadro de commit, push y PR|NICTALOPE_DEMO_ACTION=ship;NICTALOPE_DEMO_ACTION_MS=3500"
    "del-pr|Del PR al agente: hilos, comentarios y un check en rojo (de ejemplo)|NICTALOPE_DEMO_ACTION=prfb;NICTALOPE_DEMO_ACTION_MS=3000"
    "tarea-nueva|El cuadro «Nueva tarea»|NICTALOPE_DEMO_ACTION=task;NICTALOPE_DEMO_ACTION_MS=3000"
    "tareas|Una tarea real en el sidebar con su tarjeta|NICTALOPE_DEMO_ACTION=task:Arreglar el carrito vacío;NICTALOPE_DEMO_ACTION_MS=2500"
    "split|Vista dividida con dos paneles|NICTALOPE_DEMO_ARRANGE=1;NICTALOPE_DEMO_SECOND=echo panel derecho"
    "navegador-notas|Navegador y después Notas (pestañas del inspector derecho)|$DOCK=ctrl+alt+b,ctrl+alt+n"
    "notas-navegador|Notas y después Navegador|$DOCK=ctrl+alt+n,ctrl+alt+b"
    "sys-notas|Métricas de sistema y Notas|$DOCK=ctrl+alt+m,ctrl+alt+n"
    "sys-navegador-notas|Métricas de sistema, Navegador y Notas|$DOCK=ctrl+alt+m,ctrl+alt+b,ctrl+alt+n"
    "abajo-notas|Navegador acoplado abajo y Notas|$DOCK=ctrl+alt+b,ctrl+alt+n|$BROWSER_BOTTOM"
    "abajo-sys|Navegador acoplado abajo y Métricas de sistema|$DOCK=ctrl+alt+b,ctrl+alt+m|$BROWSER_BOTTOM"
    "navegador-formulario|Navegador: clic, texto, Tab, doble clic y el confirm() de la página|NICTALOPE_DEMO_ACTION=browser:@FORM@;NICTALOPE_DEMO_ACTION_MS=1500;NICTALOPE_DEMO_BROWSER_MS=3500;NICTALOPE_DEMO_BROWSER=$FORM_STEPS;NICTALOPE_SHOT_DELAY_MS=9000"
    "navegador-elemento|Navegador: Elegir un elemento (resaltado, clic y la tarjeta para el agente)|NICTALOPE_DEMO_ACTION=browser:@FORM@;NICTALOPE_DEMO_ACTION_MS=1500;NICTALOPE_DEMO_BROWSER_MS=3500;NICTALOPE_DEMO_BROWSER=$PICK_STEPS;NICTALOPE_SHOT_DELAY_MS=10000"
)
if [[ $LIST == 1 ]]; then
    for s in "${SCENARIOS[@]}"; do IFS='|' read -r n d _ <<<"$s"; printf '%-22s %s\n' "$n" "$d"; done
    exit 0
fi

# ------------------------------------------------------------------ binario
if [[ -z "$BIN" ]]; then
    BIN="$ROOT/target/debug/nictalope"
    [[ $IS_WINDOWS == 1 ]] && BIN="$BIN.exe"
    if [[ ! -x "$BIN" ]]; then
        echo "ui-smoke: compilando $BIN"
        (cd "$ROOT" && cargo build) || exit 1
    fi
fi
[[ -x "$BIN" ]] || { echo "ui-smoke: no existe el binario $BIN" >&2; exit 2; }

# ------------------------------------------------------------------ entorno aislado
WORK=$(mktemp -d "${TMPDIR:-/tmp}/nictalope-ui-smoke.XXXXXX")
SLOTS=()
cleanup() {
    # Cada escenario corre en un subshell que, al recibir TERM, cierra su app antes de salir.
    local p
    for p in ${SLOTS[@]+"${SLOTS[@]}"}; do [[ -n "$p" ]] && kill "$p" 2>/dev/null; done
    wait 2>/dev/null
    rm -rf "$WORK"
}
trap cleanup EXIT
mkdir -p "$OUT" "$WORK/zdot" "$WORK/shots"
rm -f "$OUT"/*.png "$OUT"/*.log "$OUT"/summary.md

# Repo de demo con un cambio sin commitear (para la revisión) y un archivo nuevo.
REPO="$WORK/carrito"
REPO_GIT=$(native "$REPO")
mkdir -p "$REPO/src"
git -C "$REPO_GIT" init -q
git -C "$REPO_GIT" config core.autocrlf false
git -C "$REPO_GIT" config user.name "nictalope demo"
git -C "$REPO_GIT" config user.email "demo@example.invalid"
git -C "$REPO_GIT" config commit.gpgsign false
printf '# carrito\n\nDemo de nictalope.\n' >"$REPO/README.md"
printf 'pub fn total(items: &[u32]) -> u32 {\n    items.iter().sum()\n}\n' >"$REPO/src/carrito.rs"
git -C "$REPO_GIT" add -A && git -C "$REPO_GIT" commit -qm "carrito inicial"
# Un intento olvidado (worktree en `carrito-intentos` y su rama) y una rama de intento suelta.
git -C "$REPO_GIT" worktree add -q "$(native "$WORK/carrito-intentos/cupon-1")" -b intento/cupon-1
git -C "$REPO_GIT" branch intento/envio-2
printf 'const ENVIO: u32 = 5;\n\npub fn total(items: &[u32]) -> u32 {\n    items.iter().sum::<u32>() + ENVIO\n}\n' >"$REPO/src/carrito.rs"
printf 'pub fn aplicar_cupon(total: u32, pct: u32) -> u32 {\n    total - total * pct / 100\n}\n' >"$REPO/src/descuentos.rs"

# Transcript sintético en una carpeta de Claude propia (lector, grabadora de vuelo y métricas).
CLAUDE_DIR="$WORK/claude"
mkdir -p "$CLAUDE_DIR/projects/demo-carrito"
TRANSCRIPT="$CLAUDE_DIR/projects/demo-carrito/0b7c1a52-demo-0000-0000-000000000001.jsonl"
"$PY" "$SHOT_PY" transcript "$(native "$TRANSCRIPT")" "$(native "$REPO")" || exit 1

# Página fija de navegador-formulario: todo en posiciones absolutas, para que los clics de
# NICTALOPE_DEMO_BROWSER caigan en el mismo lugar en cualquier sistema. Muestra lo que le llega.
cat >"$WORK/form.html" <<'HTML'
<!doctype html>
<meta charset="utf-8">
<title>Formulario</title>
<style>
  body { margin: 0; font: 15px system-ui, sans-serif; background: #fff; color: #111; }
  label { position: absolute; left: 16px; font-size: 12px; color: #555; }
  input { position: absolute; left: 16px; width: 260px; height: 28px; font-size: 15px; box-sizing: border-box; }
  #w { position: absolute; left: 100px; top: 150px; }
  button { position: absolute; left: 16px; top: 190px; width: 120px; height: 30px; }
  #log { position: absolute; left: 16px; top: 232px; width: 290px; margin: 0; font: 12px ui-monospace, monospace; white-space: pre-wrap; }
</style>
<label style="top: 12px">Nombre</label><input id="n" style="top: 28px">
<label style="top: 68px">Correo</label><input id="c" style="top: 84px">
<span style="position: absolute; left: 16px; top: 150px">Doble clic:</span><span id="w">palabra</span>
<button id="b">Enviar</button>
<pre id="log"></pre>
<script>
  const log = [];
  const out = document.getElementById("log");
  const add = (s) => { log.push(s); out.textContent = log.slice(-8).join("\n"); };
  addEventListener("keydown", (e) => add("keydown " + e.key + (e.metaKey ? " ⌘" : "") + (e.ctrlKey ? " ctrl" : "")), true);
  addEventListener("dblclick", () => add("dblclick «" + getSelection() + "»"));
  document.getElementById("b").onclick = () => add("confirm → " + confirm("¿Enviar el formulario?"));
  window.__log = log;
</script>
HTML
FORM_URL="file://$WORK/form.html"
[[ $IS_WINDOWS == 1 ]] && command -v cygpath >/dev/null && FORM_URL="file:///$(cygpath -m "$WORK/form.html")"

# zsh sin el .zshrc del usuario (prompt corto y neutro).
printf "PROMPT='%%1~ %%# '\nunsetopt PROMPT_SP\n" >"$WORK/zdot/.zshrc"

CONFIG="$WORK/config.toml"
cat >"$CONFIG" <<EOF
theme = "nictalope"
[window]
width = 1280.0
height = 800.0
[updates]
check = false
[integrations.claude]
background = false
[integrations.cauce]
enabled = false
[metrics]
home = false
dirs = ['$(native "$CLAUDE_DIR")']
# Atajos de los escenarios de paneles acoplados: los de fábrica llevan ⌘, que fuera de macOS se vuelve
# Ctrl+Shift(+Alt) y no coincide con lo que inyecta NICTALOPE_DEMO_INPUT.
[keys]
browser = "ctrl+alt+b"
notes = "ctrl+alt+n"
system_metrics = "ctrl+alt+m"
[[profiles]]
name = "demo"
default = true
env = { ZDOTDIR = '$(native "$WORK/zdot")' }
EOF

# ------------------------------------------------------------------ correr un escenario
# Con UI_SMOKE_JOBS > 1 corren varios escenarios a la vez, cada uno en una ranura. La ventana se abre
# corrida según la ranura, porque en macOS y en X11 una ventana tapada del todo deja de pintarse y su
# captura no llegaría nunca. El arranque corre primero y solo: es la referencia de los demás.
RES="$WORK/res"
mkdir -p "$RES"
BASELINE=""
SLOT_IDX=()

# run_case <n.º> <ranura> <nombre> <descripción> <variables> <config extra>: corre un escenario en un
# subshell y deja en $RES/<n.º>.out las líneas de consola, en .row la fila de la tabla y, si falló, .fail.
run_case() {
    local idx=$1 slot=$2 name=$3 desc=$4 vars=$5 conf=$6
    local data="$WORK/data-$name" shot="$WORK/shots/$name.bmp" log="$OUT/$name.log" config=$CONFIG
    local pid=""
    trap '[[ -n "$pid" ]] && kill "$pid" 2>/dev/null; exit 143' TERM
    mkdir -p "$data"
    if [[ -n "$conf" ]]; then
        config="$WORK/config-$name.toml"
        { cat "$CONFIG"; printf '%b\n' "$conf"; } >"$config"
    fi
    local envs=(
        "NICTALOPE_CONFIG=$(native "$config")"
        "NICTALOPE_DATA_DIR=$(native "$data")"
        "NICTALOPE_CWD=$(native "$REPO")"
        "NICTALOPE_TYPE=echo hola desde nictalope\\n"
        "NICTALOPE_TYPE_DELAY_MS=1200"
        "NICTALOPE_SCREENSHOT=$(native "$shot")"
        "NICTALOPE_SHOT_DELAY_MS=$DELAY"
    )
    ((JOBS > 1)) && envs+=("NICTALOPE_WINDOW_POS=$((40 + slot * 160)),$((40 + slot * 90))")
    if [[ -n "$vars" ]]; then
        local v
        IFS=';' read -ra extra <<<"$vars"
        for v in "${extra[@]}"; do
            v=${v//@TRANSCRIPT@/$(native "$TRANSCRIPT")}
            envs+=("${v//@FORM@/$FORM_URL}")
        done
    fi

    local start=$SECONDS
    env "${envs[@]}" "$BIN" >"$log" 2>&1 &
    pid=$!
    local waited=0
    while kill -0 "$pid" 2>/dev/null && ((waited < TIMEOUT * 10)); do
        sleep 0.1
        waited=$((waited + 1))
    done
    local hung=0
    if kill -0 "$pid" 2>/dev/null; then
        hung=1
        # En Git Bash el PID es el del proceso de MSYS; el de Windows se mata aparte.
        [[ -r "/proc/$pid/winpid" ]] && taskkill /F /T /PID "$(cat "/proc/$pid/winpid")" >/dev/null 2>&1
        kill "$pid" 2>/dev/null
        sleep 1
        kill -9 "$pid" 2>/dev/null
    fi
    wait "$pid" 2>/dev/null
    local code=$?
    pid=""
    local secs=$((SECONDS - start))

    local why="" detail=""
    if [[ $hung == 1 ]]; then
        why="no se cerró en ${TIMEOUT} s (¿la captura nunca se tomó?)"
    elif [[ $code != 0 ]]; then
        why="salió con código $code"
    elif grep -q "panicked at" "$log"; then
        why="pánico: $(grep -m1 "panicked at" "$log")"
    elif [[ ! -s "$shot" ]]; then
        why="no se generó la captura"
    fi
    if [[ -z "$why" ]]; then
        local args=("$(native "$shot")" --png "$(native "$OUT/$name.png")")
        [[ -n "$BASELINE" ]] && args+=(--baseline "$(native "$BASELINE")")
        detail=$("$PY" "$SHOT_PY" check "${args[@]}")
        local check_rc=$?
        detail=${detail%$'\r'}
        [[ $check_rc == 0 ]] || why=${detail#FALLA }
    fi
    if [[ -z "$why" ]]; then
        printf '  ok     %-22s %3d s  %s\n' "$name" "$secs" "${detail#ok }" >"$RES/$idx.out"
        printf '%s\n' "| \`$name\` | $desc | ✅ | ${detail#ok } |" >"$RES/$idx.row"
    else
        {
            printf '  FALLA  %-22s %3d s  %s\n' "$name" "$secs" "$why"
            echo "    --- últimas líneas de $log ---"
            tail -n 15 "$log" | sed 's/^/    /'
        } >"$RES/$idx.out"
        printf '%s\n' "| \`$name\` | $desc | ❌ | ${why//|/\\|} |" >"$RES/$idx.row"
        : >"$RES/$idx.fail"
    fi
}

# reap <ranura>: espera al escenario de esa ranura, muestra su resultado y la deja libre.
reap() {
    local i=$1
    [[ -n "${SLOTS[i]:-}" ]] || return 0
    wait "${SLOTS[i]}" 2>/dev/null
    [[ -e "$RES/${SLOT_IDX[i]}.out" ]] && cat "$RES/${SLOT_IDX[i]}.out"
    SLOTS[i]=""
}

# free_slot: deja en FREE una ranura libre; si están todas ocupadas, espera a que termine un escenario.
free_slot() {
    local i
    while :; do
        for ((i = 0; i < JOBS; i++)); do
            if [[ -z "${SLOTS[i]:-}" ]] || ! kill -0 "${SLOTS[i]}" 2>/dev/null; then
                reap "$i"
                FREE=$i
                return
            fi
        done
        sleep 0.2
    done
}

wait_all() {
    local i
    for ((i = 0; i < JOBS; i++)); do reap "$i"; done
}

echo "ui-smoke: $BIN"
echo "ui-smoke: capturas en $OUT (captura a los $DELAY ms, $JOBS a la vez)"
COUNT=0
for s in "${SCENARIOS[@]}"; do
    IFS='|' read -r name desc vars conf <<<"$s"
    [[ -n "$ONLY" && "$ONLY" != *",$name,"* ]] && continue
    COUNT=$((COUNT + 1))
    free_slot
    run_case "$COUNT" "$FREE" "$name" "$desc" "$vars" "$conf" &
    SLOTS[FREE]=$!
    SLOT_IDX[FREE]=$COUNT
    if [[ "$name" == "arranque" ]]; then
        wait_all
        [[ -e "$RES/$COUNT.fail" ]] || BASELINE=$WORK/shots/arranque.bmp
    fi
done
wait_all

FAILS=0
ROWS=()
for ((i = 1; i <= COUNT; i++)); do
    if [[ ! -s "$RES/$i.row" ]]; then
        ROWS+=("| (escenario $i) | | ❌ | no dejó resultado |")
        FAILS=$((FAILS + 1))
        continue
    fi
    ROWS+=("$(cat "$RES/$i.row")")
    [[ -e "$RES/$i.fail" ]] && FAILS=$((FAILS + 1))
done

{
    echo "### Prueba de humo de la interfaz ($(uname -s))"
    echo
    echo "| Escenario | Qué muestra | Resultado | Detalle |"
    echo "|---|---|---|---|"
    printf "%s\n" ${ROWS[@]+"${ROWS[@]}"}
    echo
    if [[ $FAILS == 0 ]]; then echo "Todos los escenarios pasaron."; else echo "**$FAILS escenario(s) fallaron.**"; fi
} >"$OUT/summary.md"
[[ -n "${GITHUB_STEP_SUMMARY:-}" ]] && cat "$OUT/summary.md" >>"$GITHUB_STEP_SUMMARY"

if [[ $FAILS == 0 ]]; then
    echo "ui-smoke: ${#ROWS[@]} escenario(s) en verde"
else
    echo "ui-smoke: $FAILS de ${#ROWS[@]} escenario(s) fallaron" >&2
    exit 1
fi
