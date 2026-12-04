# Rendimiento y memoria

Notas de referencia sobre el consumo de CPU y memoria de `nictalope` con el binario de `release`
(`cargo build --release`), qué se optimizó y cómo repetir las mediciones en una carpeta temporal
aislada (sin tocar `~/.config/nictalope` ni `~/.claude`).

## Resumen de mediciones (macOS arm64, binario `release`)

### 1. CPU en reposo (`ps -o %cpu=` cada 2 s durante 60 s)

Ventana visible, sin agentes trabajando y con todos los paneles quietos en el prompt del shell
(`-NSAppSleepDisabled YES` para que App Nap no oculte repintados):

| Escenario | `%cpu` medio (antes) | `%cpu` mediano (antes) | CPU acumulada 60 s (antes) | `%cpu` medio (después) | `%cpu` mediano (después) | CPU acumulada 60 s (después) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 panel en reposo | 1,34 % | 0,35 % | 0,88 s (1,47 %) | **0,17 %** | **0,0 %** | **0,41 s (0,68 %)** |
| 10 paneles en reposo | 4,85 % | 4,40 % | 3,06 s (5,10 %) | **0,22 %** | **0,0 %** | **0,35 s (0,58 %)** |

**Qué lo causaba y qué cambió:**
- La mascota activa pedía `request_repaint_after` a 12 FPS de forma continua aunque estuviera
  durmiendo, sin foco o sin actividad reciente; ahora descansa a 0 FPS tras unos segundos de
  inactividad y solo programa un despertar puntual para pasar a `Sleeping`.
- `sessions` despertaba la interfaz cada 1,5 s aunque ningún proceso ni el RSS redondeado en MB
  hubieran cambiado, y `stuck_tick` pedía repintado cada 2 s aun con su propio hilo monitor.
- `secrets_guard::Screen` cachea ahora las celdas tapadas por panel según `(changes, scroll, cols, rows)`
  en vez de recorrer toda la grilla en cada cuadro, y `git_sync` evita `canonicalize` por cuadro y
  omite `lsof` cuando los paneles solo tienen el shell sin procesos hijos.

### 2. Memoria con muchos paneles (`yes | head -c 200000000` por panel + 5 min quietos)

Cada panel imprime 200 MB (hasta 4 GB totales con 20 paneles divididos con `nictalope split`) y luego
queda en el shell durante 5 minutos, midiendo RSS con `ps -o rss= -p <pid>`:

| Paneles | Salida total | RSS a los 10 s (antes / después) | Pico en ráfaga (antes / después) | RSS a los 5 min (antes / después) | ¿Crece sin parar? |
| ---: | ---: | ---: | ---: | ---: | --- |
| 1 | 200 MB | 115,7 / 197,4 MiB | 116,9 / 261,1 MiB | 64,1 / 102,1 MiB | **No**: baja al terminar la ráfaga y queda plano |
| 10 | 2,0 GB | 137,3 / 160,1 MiB | 144,5 / 182,7 MiB | 84,5 / 130,4 MiB | **No**: baja ~30–50 MiB y queda plano |
| 20 | 4,0 GB | 163,7 / 176,0 MiB | 174,8 / 193,3 MiB | 152,4 / **143,7 MiB** | **No**: baja ~50 MiB y queda estable 5 min |

*(Nota: el RSS físico reportado por macOS varía decenas de MiB según la presión de memoria del
sistema sobre páginas limpias mapeadas de fuentes y bibliotecas del sistema; en todos los casos la
curva entre `t = 90 s` y `t = 300 s` permanece plana en ±1 MiB).*

**Comportamiento de la grilla y limpieza:**
- La grilla de `alacritty_terminal` acota el historial a `scrollback` (5 000 líneas por defecto,
  `columnas × 24 B` por celda): 1 panel ancho ocupa más columnas por fila que 20 paneles divididos.
- Al cerrar paneles (`close_pane`) ahora se liberan todas las estructuras por `PaneId` (`scroll_acc`,
  `drafts`, `guard.held`, `guard.screen`, `checkpoints`, `a11y`, `review_kept`, `hints` y
  `search_pane`), y se acotan los búferes laterales de `shell_marks`, `agy_osc` y `record`.

### 3. Sesiones largas (transcript sintético de 75 MB JSONL + refresco en vivo)

Transcript sintético de **75,0 MiB** (8 228 líneas, 2 057 turnos con bloques `tool_result` de ~32 KB y
nuevas líneas agregadas cada segundo mientras la vista está abierta, ventana abierta 12 s):

| Vista | CPU 12 s (antes) | RSS pico (antes) | CPU 12 s (después) | RSS pico (después) | Mejora clave |
| --- | ---: | ---: | ---: | ---: | --- |
| `metrics` | 0,69 s | 175,6 MiB | 0,69 s | **141,3–141,9 MiB** | Filtro crudo de `"usage":` antes de UTF-8/`serde_json` y guardado diferido del índice |
| `reader` | 0,82 s | 130,4 MiB | **0,73–0,76 s** | **128,5 MiB** *(147,1 MiB tras #63)* | Cola de 8 MB sin `drain`, lectura incremental `offset..len` y salto en streaming de `tool_result` |
| `flight` | 0,75 s | 150,3 MiB | 0,82 s | **151,3 MiB** | Parseo en una pasada con `Visitor` en streaming, refresco incremental y caché de `(Timeline, Summary)` |

### 4. Hilos en segundo plano revisados

- **`stuck`**: acotados `seen` y `pending` en turnos largos, y `clip()` recorta alrededor del corte en
  O(`max`) en vez de escanear cientos de KB con `secrets_guard::find`.
- **`git_info`**: deduplicación de `find_repo` y `branch_cost` cuando varios paneles comparten carpeta
  o rama, y poda de `PrCache`. Los puertos se reusan 15 s aunque cambien los PID hijos (un `sleep`,
  un compilador o `git` cambiaban la lista en cada vuelta y forzaban un `lsof` nuevo); solo un PID que
  sigue vivo en la vuelta siguiente y nunca se consultó (un servidor que arrancó) pide otro antes.
  Los PR salen de un solo `gh pr list` por repo con su CI (`statusCheckRollup`), en vez de un
  `gh pr view` por rama más un `gh pr list` aparte.
- **Monitor de procesos**: `sync_targets` (con un `tcgetpgrp` por panel) le pasa la lista a 4 Hz como
  mucho, o en el acto si se abre o cierra un panel, en vez de en cada cuadro.
- **`cauce` y `plugin_files`**: desalojo inmediato de repositorios y archivos cerrados/borrados;
  `cauce` comprueba sellos de `planning/` para no lanzar 5 procesos `node` cada 30 s sin cambios.
- **`schedule`, `workflows` e `ide`**: lectura por cola (`seek`) en `schedule-log.jsonl` e historial de
  shell (`64 KiB`), lectura incremental en instancias seguidoras y tope `MAX_FILE` en `openFile`.

### 5. Pintado de TUIs con bordes y bloques Unicode (`Pane::paint`)

Grilla `120×40` (4 800 celdas) llena de cajas `╭─┬─╮` / `├─┼─┤` / `╰─┴─╯`, barras `▀▄█▌▐░▒▓`, flechas
`←↑→↓` y texto con tildes usando las fuentes reales del sistema (`SFNSMono` + respaldos, 1 000 cuadros
en `release`), y app completa (`1280×800`, grilla `125×38`, `-NSAppSleepDisabled YES`) redibujando toda
la pantalla alterna (`\x1b[?1049h` + `\x1b[H`) a 30 Hz durante 20 s:

| Microbenchmark (`120×40`, 1 000 cuadros) | `painter.text` / cuadro (antes → después) | `Pane::paint` medio / mediano (antes) | `Pane::paint` medio / mediano (después) | `paint` + teselado `egui` medio / mediano (antes → después) |
| --- | ---: | ---: | ---: | ---: |
| TUI con filas estables (caché `Galley` activa) | 4 272 → **168** (−96,1 %) | 770,0 / 750,1 µs | **137,0 / 132,8 µs** (−82,2 %) | 992,4 / 978,8 µs → **201,9 / 195,1 µs** (−79,7 %) |
| TUI mutando el 100 % de las barras cada cuadro | 4 272 → **168** (−96,1 %) | 794,7 / 736,3 µs | **745,6 / 746,1 µs** | 1 024,6 / 947,1 µs → **845,0 / 843,7 µs** (−17,5 %) |

*(En ambos casos `egui` genera exactamente los mismos **18 112 vértices** en GPU; cuando todas las
barras cambian de texto cada 33 ms, `harfrust` vuelve a shapear las corridas modificadas y aun así el
cuadro completo baja un 17,5 %, mientras que las filas estables —bordes, tablas de `htop`/`btop`,
`lazygit`, `tmux` o paneles de agentes— pasan de ~770 µs a ~137 µs, **5,6× más rápido**).*

| App real a 30 Hz (20 s, `125×38`) | `%cpu` medio (antes) | `%cpu` mediano (antes) | CPU acumulada 20 s (antes) | `%cpu` medio (después) | `%cpu` mediano (después) | CPU acumulada 20 s (después) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 panel TUI animando todas las filas a 30 Hz | 15,21 % | 14,98 % | 3,16 s (15,80 %) | **14,45 %** | **13,95 %** | **3,07 s (15,35 %)** |

**Qué lo causaba y qué cambió:**
- `Pane::paint` solo unía en una corrida los caracteres `c.is_ascii()`, de modo que cada celda con
  bordes o bloques Unicode (`─│╭╮╰╯├┤┬┴┼`, `▀▄█▌▐░▒▓`, flechas o tildes) disparaba una llamada
  `painter.text` independiente (~4 272 por cuadro en `120×40`).
- `RunGrouper` agrupa ahora por fila y mismo `fg` los caracteres Unicode de ancho 1 cuyo avance en la
  fuente coincide con `cell.x` (`|glyph_width - cell.x| <= 0,1`, memorizado por panel en una caché
  acotada de 2 048 entradas) y recorta los espacios vacíos finales antes de enviar el tramo a `egui`.
- Las corridas se cortan explícitamente ante `WIDE_CHAR`, la celda del cursor visible, celdas tapadas
  por `secrets_guard` (`masked`), emoji con presentación a color, marcas combinantes (`zerowidth`),
  caracteres de control y símbolos proporcionales de fuentes de respaldo (`Apple Symbols`), manteniendo
  intacta la alineación por columna.

### 6. Topes de memoria de las imágenes

- **Imágenes pegadas** (`pasted_images.rs`): la miniatura en memoria mide como mucho 640 px por
  lado; quedan activas hasta 8 por panel y 24 entre todos los paneles (se suelta la menos vista), y
  las que no se ven en pantalla por 45 s se sueltan. En disco: 60 imágenes por sesión, 400 MB en
  total y 14 días; una imagen de más de 50 Mpx o un archivo soltado de más de 40 MB no se copia.
- **Imágenes de kitty y sixel** (`graphics.rs`): `[images] max_mib` (64 MiB por defecto) acota la
  memoria por panel de las imágenes decodificadas, con un máximo de 10 000 px por lado.

### 7. Veinte paneles con salida continua (4 pestañas × 5, 60 s)

Ventana de 1440×900 al frente en una pantalla de 120 Hz (Apple M4 Pro). Tres paneles imprimen una
línea cada 20 ms y los otros 17 quedan en el prompt del shell. «A la vista»: los tres en la pestaña
activa. «De fondo»: uno en la pestaña activa y dos en pestañas de fondo. «Antes» es `develop` y
«después», la agrupación de repintados y la caché del sidebar (`pane::Wake`, `pane::RepaintClock`,
tarjetas en caché):

| Escenario | Cuadros/s (antes) | `%cpu` medio (antes) | CPU acumulada 60 s (antes) | RSS medio (antes) | Cuadros/s (después) | `%cpu` medio (después) | CPU acumulada 60 s (después) | RSS medio (después) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 3 con salida a la vista | 119 | 14,92 % | 9,36 s (15,60 %) | 97,9 MiB | **33** | **5,30 %** | **3,61 s (6,02 %)** | 161,7 MiB |
| 1 a la vista y 2 de fondo | 117 | 14,98 % | 9,80 s (16,33 %) | 95,2 MiB | **42** | **5,65 %** | **4,05 s (6,75 %)** | 99,1 MiB |
| 10 paneles en reposo | — | 0,37 % | 0,35 s (0,58 %) | 94,5 MiB | — | 0,65 % | 0,53 s (0,88 %) | 91,6 MiB |

Cómo leerla:
- La columna «después» se midió antes de un último ajuste: entonces mover el puntero sobre la
  ventana contaba como entrada del usuario y subía el tope a ~60 cuadros/s (de ahí los 42 con salida
  de fondo). Ahora solo cuentan teclas, clics y desplazamiento, así que con salida sola el tope es
  ~30 cuadros/s. La build combinada, con los drenajes en `logic()`, los trabajos fuera del hilo de
  la UI y los lotes de `gh`/`lsof`, se midió después al frente (abajo).
- El RSS de macOS varía mucho entre corridas del mismo binario: `develop` con 10 paneles en reposo
  dio entre 77 y 127 MiB en diez corridas. La diferencia de RSS de la primera fila no es concluyente;
  ninguno de los cambios guarda memoria por cuadro.
- En reposo no hay diferencia medible: sin salida no se pedían cuadros antes ni ahora.
- Con la ventana escondida (`NSRunningApplication.hide`), `nictalope list --json` desde un panel no
  respondía en `develop` (se rinde a los 10,07 s) y responde en 0,15 s con los drenajes en `logic()`.

**La build combinada (PR #124), al frente.** Mismo escenario y misma Mac, con la app abierta por
`open -n -a` sobre su `.app` para que macOS la traiga al frente, y tres paneles con salida a la vista:

| Build | Cuadros/s | Instrucciones por cuadro | `%cpu` medio de cada corrida |
| --- | ---: | ---: | --- |
| Combinada, antes de la segunda ronda de mascotas (`c1b6db6`) | 32 | 7,51 M | 4,65 %, 12,35 %, 13,22 % |
| Combinada, con las mascotas de 24×24 | 32 | 7,78 M (+3,6 %) | 10,16 %, 13,03 %, 14,24 % |

- El tope de ~30 cuadros/s con salida se mantiene (`develop` pintaba a 119).
- El `%cpu` del mismo binario, al mismo ritmo de cuadros, fue de 4,7 % a 13,2 % según la corrida.
  Lo más probable es que macOS mueva el hilo de la UI entre núcleos de rendimiento y de eficiencia,
  donde el mismo trabajo tarda el doble o el triple. Las instrucciones retiradas por cuadro no
  dependen del núcleo: para comparar builds, usa esa columna (ver «Contar instrucciones por cuadro»).
  Por lo mismo, los `%cpu` de la tabla de arriba son orientativos.
- Las mascotas de 24×24, con pasos, mirada y respiración, suman ~0,27 M instrucciones por cuadro.
- Con 1 a la vista y 2 de fondo, la combinada pintó a 31 cuadros/s con 8,87 % de CPU, y con 10
  paneles en reposo gastó 1,19 % (una corrida de cada una).
- Con la Mac en uso, la mitad de las corridas no valió: otra ventana tapó a nictalope, el registro
  de cuadros quedó casi vacío y la CPU cayó a ~2 %. Revisa las líneas `frames/s` antes de usar un
  número.

**Qué lo causaba y qué cambió:**
- Cada evento de alacritty de cada panel pedía un cuadro, también en pestañas de fondo: con salida
  continua la app pintaba a la frecuencia de la pantalla. `pane::Wake` deja un solo `Wakeup`
  pendiente por panel hasta que la UI lo drena, y `pane::RepaintClock` limita los cuadros de la
  salida a ~30/s (~60/s durante 1 s después de teclear, hacer clic o desplazarse). La salida de un
  panel que no se pintó en el último cuadro despierta la UI cada 300 ms como mucho.
- El sidebar rearmaba cada tarjeta en cada cuadro (textos, detalles de paneles trabados y una copia
  de `PaneGit` bajo el mutex del vigilante de git por tarjeta). Ahora las tarjetas se guardan detrás
  de un contador de generación y se rearman al menos cada segundo, y `git_info` comparte
  `Arc<PaneGit>`.
- Con la ventana escondida eframe solo corre `App::logic`, y los canales se drenaban en `ui()`:
  ahora los drenajes, los ticks y `update_status` corren en `logic()`.
- Las llamadas que bloqueaban el hilo de la UI (git al empezar una sesión, acciones de cauce, la
  sincronización de agy, los chequeos y worktrees de los intentos, la escritura del registro de vuelo)
  corren en su propio hilo (`job::Job`, `nictalope-flight`).

## Cómo repetir las mediciones

Compila primero el binario optimizado:

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release
```

### Entorno aislado en `/tmp`

```bash
WORK=$(mktemp -d /tmp/nictalope-perf.XXXXXX)
mkdir -p "$WORK"/{data,zdot,repo,claude/projects/demo}
printf "PROMPT='%%1~ %%# '\nunsetopt PROMPT_SP\n" > "$WORK/zdot/.zshrc"
printf '{"version":1,"active":0,"tabs":[],"welcomed":true}\n' > "$WORK/data/state.json"
git -C "$WORK/repo" init -q && git -C "$WORK/repo" commit --allow-empty -qm init

cat > "$WORK/config.toml" <<EOF
[updates]
check = false
[integrations.claude]
background = false
[integrations.cauce]
enabled = false
[metrics]
home = false
dirs = ['$WORK/claude']
[[profiles]]
name = "perf"
default = true
claude_config_dir = '$WORK/claude'
env = { ZDOTDIR = '$WORK/zdot' }
EOF
```

### Medir CPU en reposo (1 o 10 paneles, 60 s)

```bash
NICTALOPE_CONFIG="$WORK/config.toml" NICTALOPE_DATA_DIR="$WORK/data" NICTALOPE_CWD="$WORK/repo" \
  target/release/nictalope -NSAppSleepDisabled YES &
PID=$!
sleep 6
for _ in $(seq 1 30); do ps -o %cpu=,rss= -p "$PID"; sleep 2; done
kill "$PID"
```

Para abrir 10 o 20 paneles con `nictalope split` e imprimir 200 MB en cada uno, pasa un script en
`NICTALOPE_LAUNCH` que llame a `"$NICTALOPE_BIN" split -- "yes | head -c 200000000"` N−1 veces y
muestree `ps -o rss= -p "$PID"` a los 10 s y a los 300 s. Para probar sesiones grandes, genera un
`.jsonl` sintético de 50–100 MB en `$WORK/claude/projects/demo/sesion.jsonl` y abre cada vista con
`NICTALOPE_DEMO_READER`, `NICTALOPE_DEMO_FLIGHT` y `NICTALOPE_DEMO_ACTION=reader|flight|metrics`.

### Medir 20 paneles con salida continua (60 s)

Sobre el entorno aislado de arriba, agrega `[window] width = 1440.0` y `height = 900.0` a
`config.toml` y restaura una sesión de 4 pestañas × 5 paneles. Tres paneles corren un script que
imprime una línea cada 20 ms y el resto queda en el prompt. El campo `agent` hace que la sesión
restaurada vuelva a correr el comando:

```bash
cat > "$WORK/out.py" <<'PY'
import itertools, sys, time
for i in itertools.count():
    sys.stdout.write(f"línea {i:08d} · compilando módulo {i % 97:02d} ............ ok\n"); sys.stdout.flush()
    time.sleep(0.02)
PY
python3 - "$WORK" <<'PY'
import json, sys
work = sys.argv[1]
out = f"python3 {work}/out.py"
def leaf(cmd, focused):
    return {"kind": "leaf", "cwd": f"{work}/repo", "command": cmd,
            "agent": "python3" if cmd else None, "session_id": None, "focused": focused}
def split(row, a, b):
    return {"kind": "split", "row": row, "ratio": 0.5, "a": a, "b": b}
def tab(cmds):  # cinco paneles
    a, b, c, d, e = (leaf(cmd, i == 0) for i, cmd in enumerate(cmds))
    return split(True, split(False, a, b), split(False, c, split(False, d, e)))
idle = [None] * 5
one = [out] + [None] * 4
tabs = [tab([out, out, out, None, None]), tab(idle), tab(idle), tab(idle)]  # 3 a la vista
# tabs = [tab(one), tab(idle), tab(one), tab(one)]                        # 1 a la vista y 2 de fondo
json.dump({"version": 1, "active": 0, "tabs": tabs, "welcomed": True, "clean_exit": True,
           "keep_session": True}, open(f"{work}/data/state.json", "w"))
PY

NICTALOPE_FRAME_LOG=1 NICTALOPE_CONFIG="$WORK/config.toml" NICTALOPE_DATA_DIR="$WORK/data" \
  NICTALOPE_CWD="$WORK/repo" target/release/nictalope -NSAppSleepDisabled YES 2>"$WORK/app.log" &
PID=$!
sleep 10
for _ in $(seq 1 30); do ps -o %cpu=,rss= -p "$PID"; sleep 2; done
grep -o 'frames/s=[0-9]*' "$WORK/app.log" | tail -30
kill "$PID"
```

La ventana tiene que quedar al frente todo el minuto: tapada por otra, macOS no la pinta y la CPU
sale casi en cero. Lánzala desde una terminal al frente y no toques la Mac mientras mide. Si otra app
está activa, macOS puede ignorar el pedido de traerla al frente desde un script; `open -n -a` sobre
un `.app` (con `--env` para las variables) sí la trae. No compiles ni corras otra medición mientras
tanto. `NICTALOPE_FRAME_LOG=1` escribe en stderr una línea `frame-log frames/s=N` por segundo
mientras la app pinta seguido.

### Contar instrucciones por cuadro

`ps` mide tiempo de CPU, que cambia según el núcleo en el que corre el hilo. Las instrucciones
retiradas no: léelas con `proc_pid_rusage` al empezar y al terminar el minuto, y divide por los
cuadros que contó `NICTALOPE_FRAME_LOG` en ese tiempo:

```bash
cat > "$WORK/instr.py" <<'PY'
import ctypes, sys
class Info(ctypes.Structure):  # rusage_info_v4
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [(f"f{i}", ctypes.c_uint64) for i in range(35)]
info = Info()
ctypes.CDLL("/usr/lib/libproc.dylib").proc_pid_rusage(int(sys.argv[1]), 4, ctypes.byref(info))
print(info.f29)  # ri_instructions
PY
I0=$(python3 "$WORK/instr.py" "$PID"); F0=$(grep -c frames/s "$WORK/app.log")
sleep 60
I1=$(python3 "$WORK/instr.py" "$PID")
F=$(tail -n +$((F0 + 1)) "$WORK/app.log" | grep -o 'frames/s=[0-9]*' | cut -d= -f2 | paste -sd+ - | bc)
echo "instrucciones por cuadro: $(( (I1 - I0) / F ))"
```

Para que la ventana quede al frente, arma el `.app` sin instalarlo
(`NICTALOPE_PREBUILT_BIN=target/release/nictalope ./scripts/install.sh --no-install`) y ábrelo con
`open -n -a target/bundle/nictalope.app --stderr "$WORK/app.log" --env NICTALOPE_FRAME_LOG=1 --env …`
(una `--env` por variable).

### Medir pintado de TUI con bordes Unicode (30 Hz, 20 s)

```bash
TUI_WORK=$(mktemp -d /tmp/nictalope-perf-tui.XXXXXX)
mkdir -p "$TUI_WORK"/{data,zdot,repo,claude}
printf "PROMPT='%%1~ %%# '\nunsetopt PROMPT_SP\n" > "$TUI_WORK/zdot/.zshrc"
printf '{"version":1,"active":0,"tabs":[],"welcomed":true}\n' > "$TUI_WORK/data/state.json"
git -C "$TUI_WORK/repo" init -q && git -C "$TUI_WORK/repo" commit --allow-empty -qm init

cat > "$TUI_WORK/tui.py" <<'PY'
import shutil, sys, time
out = sys.stdout.buffer
out.write(b"\x1b[?1049h\x1b[?25l\x1b[2J"); out.flush()
t0, frame, arrows = time.monotonic(), 0, "←↑→↓"
try:
    while time.monotonic() < t0 + 26.0:
        cols, rows = shutil.get_terminal_size((120, 40))
        l, r_w = max(10, cols // 2 - 2), max(10, cols - cols // 2 - 3)
        lines = ["\x1b[36m╭" + "─" * l + "┬" + "─" * r_w + "╮\x1b[0m"]
        for r in range(1, rows - 1):
            if r % 6 == 0:
                lines.append("\x1b[36m├" + "─" * l + "┼" + "─" * r_w + "┤\x1b[0m")
            else:
                bl = ("█" * (((frame + r * 3) % max(1, l - 14)) // 2)) + "▓▒░"
                br = ("█" * (((frame * 2 + r * 5) % max(1, r_w - 16)) // 2)) + "▀▄▌▐░▒▓"
                tl = (f" CPU{r%8} {arrows[(frame+r)%4]} {bl}" + "░" * l)[:l]
                tr = (f" núcleo {r:02d} {br}" + "─" * r_w)[:r_w]
                lines.append(f"\x1b[36m│\x1b[32m{tl}\x1b[36m│\x1b[37m{tr}\x1b[36m│\x1b[0m")
        lines.append("\x1b[36m╰" + "─" * l + "┴" + "─" * r_w + "╯\x1b[0m")
        out.write(("\x1b[H" + "\r\n".join(lines)).encode("utf-8")); out.flush()
        frame += 1
        dt = (t0 + frame / 30.0) - time.monotonic()
        if dt > 0: time.sleep(dt)
finally:
    out.write(b"\x1b[?25h\x1b[?1049l"); out.flush()
PY

cat > "$TUI_WORK/config.toml" <<EOF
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
dirs = ['$TUI_WORK/claude']
[[profiles]]
name = "perf"
default = true
claude_config_dir = '$TUI_WORK/claude'
env = { ZDOTDIR = '$TUI_WORK/zdot' }
EOF

NICTALOPE_CONFIG="$TUI_WORK/config.toml" NICTALOPE_DATA_DIR="$TUI_WORK/data" \
  NICTALOPE_CWD="$TUI_WORK/repo" NICTALOPE_LAUNCH="python3 '$TUI_WORK/tui.py'" \
  target/release/nictalope -NSAppSleepDisabled YES &
PID=$!
sleep 4
for _ in $(seq 1 20); do sleep 1; ps -o %cpu=,time= -p "$PID"; done
kill "$PID" 2>/dev/null || true
rm -rf "$TUI_WORK"
```

Al terminar, borra el temporal:

```bash
rm -rf "$WORK"
```
