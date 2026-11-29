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
  o rama, caché de puertos durante 15 s si los PID hijos no cambiaron y poda de `PrCache`.
- **`cauce` y `plugin_files`**: desalojo inmediato de repositorios y archivos cerrados/borrados;
  `cauce` comprueba sellos de `planning/` para no lanzar 5 procesos `node` cada 30 s sin cambios.
- **`schedule`, `workflows` e `ide`**: lectura por cola (`seek`) en `schedule-log.jsonl` e historial de
  shell (`64 KiB`), lectura incremental en instancias seguidoras y tope `MAX_FILE` en `openFile`.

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

Al terminar, borra el temporal:

```bash
rm -rf "$WORK"
```
