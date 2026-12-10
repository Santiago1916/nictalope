# Contribuir a nictalope

¡Gracias por sumarte! Issues y PRs en español o inglés. Antes de empezar, lee los [principios del proyecto](docs/PRINCIPLES.md) y el [código de conducta](CODE_OF_CONDUCT.md).

> **Contributing in English?** Issues and pull requests are welcome in English or Spanish. Target `develop` (squash merge), follow Conventional Commits (`./scripts/check-commit.sh`), and verify locally with `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.

## Preparar el entorno

```bash
git clone https://github.com/Santiago1916/nictalope.git && cd nictalope
```

```bash
./scripts/setup-hooks.sh
```

El hook valida cada mensaje de commit antes de crearlo.

En Linux hacen falta los paquetes de desarrollo de X11, Wayland y OpenGL para compilar:

```bash
sudo apt-get install -y libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev
```

## Ramas

| Rama | Para qué | Recibe PRs de | Cómo se fusiona |
|---|---|---|---|
| `main` | **Producción.** Lo que usan las personas; cada versión es un tag `vX.Y.Z`. | `develop` (release), `hotfix/*` y `release-please--*` | merge commit |
| `develop` | **Desarrollo.** Rama por defecto; aquí se integra todo. | `feat/*`, `fix/*`, `docs/*`, `chore/*`… | squash |
| `feat/<tema>`, `fix/<tema>`… | Tu trabajo. Sale de `develop`. | — | — |
| `hotfix/<tema>` | Arreglo urgente de producción. Sale de `main`. | — | — |

Las dos ramas principales están protegidas: no se puede pushear directo, borrarlas ni reescribir su historia. Todo entra por PR con CI en verde, commits válidos y la aprobación del dueño del código. Un workflow rechaza los PR a `main` que no vengan de `develop`, `hotfix/*` o el PR de release (`release-please--*`).

## Flujo

1. Abre un issue (o comenta uno existente) antes de un cambio grande.
2. Crea tu rama desde `develop`: `git switch develop && git pull && git switch -c feat/mi-tema`.
3. Abre el PR contra `develop`. Se fusiona con *squash*, así que **el título del PR es el commit final** y tiene que seguir la convención.
4. Se revisa con la [guía de code review](docs/REVIEW.md).
5. Un **hotfix** sale de `main`, vuelve a `main` por PR, y después `main` se fusiona en `develop`.

## Commits: Conventional Commits

```
<tipo>(<alcance opcional>): <resumen en imperativo, en inglés, 3-72 caracteres>
```

- **Tipos:** `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`.
- **Alcances (`[a-z0-9-]+`):** minúsculas, números y guiones. Habituales: `pane`, `render`, `keys`, `sidebar`, `pet`, `profiles`, `sessions`, `config`, `themes`, `settings`, `api`, `plugins`, `schedule`, `awake`, `vault`, `secrets`, `bridge`, `mcp`, `workflows`, `attempts`, `flight`, `a11y`, `updates`, `ci`.
- `!` después del tipo (o del alcance) marca un cambio incompatible: `feat(config)!: rename [ui] to [interface]`.
- El sufijo ` (#123)` que agrega GitHub al hacer squash no cuenta para el tope de 72 caracteres.
- El cuerpo explica el qué y el porqué.
- Sin trailers de autoría de herramientas de IA (`Co-Authored-By: Claude…`, `Copilot`, `Anthropic`, `OpenAI`, "Generated with…"). El hook (`scripts/check-commit.sh`) y el CI los rechazan.

Ejemplos:

```
feat(pet): add a fox that reacts to agent status
fix(keys): keep ⌥ typing @ on Spanish keyboards
docs: explain account profiles
```

## Estructura

- `src/main.rs` — punto de entrada y subcomandos del CLI (`hook`, `statusline`, `split|send|read-screen|notify|list`, `secret`, `plugin`, `schedule`, `daemon`, `checkpoints`, `--export-icon`, `--version`).
- `src/app.rs` y `src/app/*_view.rs` — ventana `eframe`/`egui`, sidebar y cada vista en su módulo.
- `src/*.rs` — lógica por dominio sin acoplarse a `egui` donde es posible (`pane`, `daemon`, `layout`, `distribution`, `config`, `settings`, `bridge`, `agent_bridge`, `api`, `plugins`, `plugin_files`, `mcp`, `secrets`, `secrets_guard`, `vault`, `schedule`, `awake`, `workflows`, `project`, `metrics`, `flight`, `attempts`, `i18n`, `platform`…). Detalle en [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
- `plugins/` — plugins incluidos en el binario (`archify`, `playwright`; ver [docs/PLUGINS.md](docs/PLUGINS.md)).
- `scripts/` — `install.sh` / `install.ps1`, `setup-hooks.sh`, `check-commit.sh`, `ui-smoke.sh` y `ui-shot.py`.
- `docs/` — guías por tema, principios, seguridad y guía de revisión.

## Traducciones

Los textos de la interfaz están en [src/i18n.rs](src/i18n.rs): una fila por texto, con su clave y las columnas `es`, `en` y `pt`.
- **Para corregir una traducción:** edita la fila.
- **Para sumar un idioma:** agrega una columna y una variante en `Lang`.
- **El test:** exige que ningún texto quede vacío y que las variables `{n}` sean las mismas en todos los idiomas.

En el código, usa `t("clave")` o `tf("clave", &[("n", "3")])` en vez de escribir el texto directo.

## Antes de abrir el PR

```bash
cargo fmt --check
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo test
```

Los tres corren en CI y deben pasar. En cada PR corren en Linux, con el formato, `cargo build --release`, `--export-icon`, la prueba de interfaz y `scripts/check-commit.sh`, y en Windows clippy y tests. En cada push a `develop` y `main` corre todo en macOS (Apple Silicon e Intel), Linux y Windows.

## Pautas

- Un PR = un cambio. Si toca el renderer o el teclado, cuenta cómo lo probaste (layout de teclado, agente, tema).
- **Teclado:** no rompas el teclado español: ⌥ escribe `@ # | [ ]`. Si cambias `src/keys.rs`, agrega casos al test.
- **Multiplataforma:** lo que dependa del sistema va en `src/platform.rs` (o detrás de `cfg`). Los PR se prueban en Linux y Windows, y macOS (Apple Silicon e Intel) se prueba al fusionar a `develop`: si tocas algo de macOS, pruébalo en tu Mac antes de abrir el PR. Si el push a `develop` queda en rojo, se arregla antes de seguir.
- **Privacidad:** nada de red ni telemetría. Si una función necesita red, tiene que ser opt-in y estar documentada en SECURITY.md.
- **Memoria:** mide antes y después con `footprint -p $(pgrep -x nictalope)` si tocas el render o los buffers.
- **Config:** si agregas una opción, ponla en la plantilla de `src/config.rs` (con su comentario) y en `docs/CONFIG.md`.
- **Pruebas con la app real** (variables de entorno):
  - `NICTALOPE_SCREENSHOT=/tmp/x.bmp` guarda una captura BMP de 32 bits de la ventana y la cierra; `NICTALOPE_SHOT_DELAY_MS` dice cuándo.
  - `NICTALOPE_LAUNCH="claude --model haiku"` y `NICTALOPE_CWD=~/proyecto` abren la primera pestaña con un comando y en esa carpeta.
  - `NICTALOPE_TYPE='texto\n'` (con `NICTALOPE_TYPE_DELAY_MS`) teclea en el panel, y `NICTALOPE_DEMO_INPUT='cmd+p'` (con `NICTALOPE_DEMO_INPUT_MS`) simula atajos o clics en la interfaz; `NICTALOPE_DEMO_INPUT2` (con `NICTALOPE_DEMO_INPUT2_MS`) es una segunda tanda, para abrir un menú y después pasar sobre una entrada.
  - `NICTALOPE_DEMO_ARRANGE=1` (con `NICTALOPE_DEMO_SECOND`) arma una vista dividida de ejemplo, y `NICTALOPE_WELCOME=1` fuerza la bienvenida.
  - `NICTALOPE_CONFIG` y `NICTALOPE_DATA_DIR` aíslan la configuración y el estado.
  - `NICTALOPE_FRAME_LOG=1` imprime en stderr los cuadros por segundo que dibuja la app (`frame-log frames/s=N`), para medir repintados.
  - `NICTALOPE_DEMO_ACTION` (con `NICTALOPE_DEMO_ACTION_MS`) abre una vista (`reader`, `flight`, `metrics`, `review:archivo:línea:texto`…); `NICTALOPE_DEMO_FLIGHT` y `NICTALOPE_DEMO_READER` les pasan un transcript; `NICTALOPE_DEMO_SETTINGS` (con `NICTALOPE_DEMO_SETTINGS_MS`) abre Ajustes en una pestaña (`design`, `layout`, `colors`, `pet`, `window`, `privacy`, `keys`, `schedule`, `plugins`). `NICTALOPE_DEMO_PET_CARD=1` muestra la tarjeta de la primera mascota como si tuviera el cursor encima.

## Idioma del código (Code language policy)

- El **código nuevo, docstrings públicos y comentarios** se escriben en **inglés** (*new code, public docstrings, and comments are written in English*).
- Los comentarios existentes en español en módulos del núcleo se migran de forma progresiva; no mezcles traducciones no relacionadas dentro de PRs de `fix:` o `feat:`.

## Política de revisión de seguridad (Security review policy)

Los cambios que toquen módulos sensibles o superficies de ejecución requieren completar el bloque **Revisión de seguridad** de la plantilla de PR y contar con revisión humana explícita del mantenedor antes de fusionarse (ver [SECURITY.md](SECURITY.md) y [.github/CODEOWNERS](.github/CODEOWNERS)):

- Canales locales, hooks de agentes y API: `src/bridge.rs`, `src/ide.rs`, `src/api.rs`, `src/cauce.rs`
- Daemon y ciclo de vida de procesos: `src/daemon.rs`, `src/daemon/`
- Plugins, integración de plataforma, actualizaciones y verificación: `src/plugins.rs`, `src/platform.rs`, `src/updates.rs`, `src/verify.rs`
- Cualquier bloque `unsafe` o nueva invocación con `Command::new`
- Workflows de CI/CD y release: `.github/workflows/`

## Prueba de humo de la interfaz

Las mascotas integradas viven en `assets/pets/<nombre>.toml` (el formato está en el comentario de `src/pet.rs`). `python3 scripts/pet-preview.py assets/pets/<nombre>.toml` valida un dibujo y genera una hoja PNG con cada pose (parpadeo, bostezo, pasos, gesto y mirada) para revisarlo sin compilar.

`scripts/ui-smoke.sh` abre la app real una vez por escenario (`arranque`, `paleta`, `ajustes-diseno`, `ajustes-distribucion`, `bienvenida`, `lector`, `metricas`, `vuelo`, `revision`, `commit` (el cuadro de commit, push y PR), `del-pr` (comentarios del PR y checks en rojo, de ejemplo), `tarea-nueva` y `tareas` (el cuadro y una tarea real en el sidebar), `split`, `demo-permiso`, `mascotas` (las 17 y su tarjeta), `intentos-viejos` (la confirmación de limpiar intentos viejos) y los paneles acoplados: `navegador-notas`, `notas-navegador`, `sys-notas`, `sys-navegador-notas`, `abajo-notas` y `abajo-sys`, y `navegador-formulario`, que abre una página fija y le hace clic, escribe, pasa con Tab, hace doble clic y deja abierto su `confirm()`) y guarda una captura de cada uno. Falla si la app se cae, se cuelga o entra en pánico, si la captura no se generó, si sale chica o casi de un solo color, o si difiere en menos de 1 % de píxeles respecto del arranque (la vista no se abrió). Todo corre aislado en un temporal: config, estado, un repo de demo creado al vuelo y una carpeta de Claude propia con un transcript sintético; no lee `~/.claude` ni tu `.zshrc`.

```bash
scripts/ui-smoke.sh
```

- Sin `--bin`, usa `target/debug/nictalope` (y corre `cargo build` si todavía no existe).
- Las capturas (PNG), los logs y `summary.md` quedan en `target/ui-smoke/`. Míralas antes de abrir un PR que toque la interfaz.
- `--only paleta,revision` corre solo esos escenarios (`--list` los muestra), `--bin <ruta>` prueba otro binario, `--out <carpeta>` cambia la salida y `-h`/`--help` muestra la ayuda.
- `UI_SMOKE_DELAY_MS` (`6000` por defecto) dice cuándo se toma la captura y `UI_SMOKE_TIMEOUT` (`60` s) cuándo se da la app por colgada. `UI_SMOKE_JOBS` (`1`) corre varios escenarios a la vez, después del arranque, que va primero y solo porque es la referencia. Cada ventana se abre corrida (`NICTALOPE_WINDOW_POS=x,y`), porque en macOS y X11 una ventana tapada del todo deja de pintarse. Si existe `GITHUB_STEP_SUMMARY`, agrega ahí la tabla.
- Solo necesita `bash`, `git` y `python3` >= 3.8 (biblioteca estándar: `scripts/ui-shot.py` genera el transcript sintético, valida el BMP y lo convierte a PNG). En Linux sin pantalla: `xvfb-run -a -s "-screen 0 1920x1200x24" scripts/ui-smoke.sh`. En Windows, desde Git Bash.
- Para un escenario nuevo, agrega una línea a `SCENARIOS` en el script con las variables `NICTALOPE_DEMO_*` que lo arman (si falta un gancho, súmalo en la vista, mínimo y comentado). Un cuarto campo opcional agrega TOML al config solo en ese escenario (p. ej. `[browser] dock = 'bottom'`).

En la CI (`.github/workflows/ci.yml`), el job `build` hace formato (en Linux), clippy, tests, el binario `release` y, con ese mismo binario, la prueba de interfaz (`UI_SMOKE_JOBS=3`, `UI_SMOKE_DELAY_MS=9000`, `UI_SMOKE_TIMEOUT=90`; en Linux con Xvfb y Mesa `llvmpipe`, en Windows con Mesa y en macOS con App Nap desactivado). Sube las capturas como artefacto `ui-<sistema>` y deja la tabla de resultados en el resumen del run. El job `check` es el que exigen las reglas de `main` y `develop`.

Dónde corre `build` lo decide el job `changes`:

- **En cada PR:** `linux` completo y `windows` con clippy y tests, sin el binario `release` ni la prueba de interfaz. Tarda unos 4 minutos.
- **En cada push a `develop` y `main`:** `macos`, `linux` y `windows`, todos completos, y en `macos` también el binario Intel (x86_64 bajo Rosetta 2).

Los PR no piden máquinas macOS porque son las más escasas de GitHub: a veces no aparece ninguna en 15 minutos, el job se cancela sin haber probado nada y `check` falla. Lo que se rompa solo en macOS se ve en el push a `develop`, antes de cualquier release.

Para que un PR chico no espere de más:

- Si el PR solo toca documentación (los `.md` de la raíz, `docs/` salvo `LAYOUTS.md`, que la app compila, `LICENSE` y las plantillas de issues), el job `changes` lo detecta, `build` se salta y `check` pasa igual.
- Solo los push a `develop` y `main` guardan caché de Rust. Los PR la leen, pero no suben la suya.

No se comparan contra capturas de referencia: las fuentes y el render cambian entre máquinas. Si más adelante hace falta, la forma razonable es guardar referencias por sistema en `docs/img/ui-ref/<sistema>/` y comparar con tolerancia (por ejemplo, fracción de píxeles que difieren más de un umbral de color, o un hash perceptual), como aviso en el resumen y no como falla.

## Versiones y releases (automático)

Las versiones siguen [SemVer](https://semver.org/lang/es/) y las calcula **release-please** a partir de los commits. Nadie edita la versión ni el CHANGELOG a mano. El paso a paso detallado para publicar está en [docs/RELEASING.md](docs/RELEASING.md).

| Commit | Antes de 1.0 | Desde 1.0 |
|---|---|---|
| `fix:` | 0.1.0 → 0.1.1 | 1.2.0 → 1.2.1 |
| `feat:` | 0.1.0 → 0.2.0 | 1.2.0 → 1.3.0 |
| `feat!:` o `BREAKING CHANGE:` | 0.1.0 → 0.2.0 | 1.2.0 → 2.0.0 |

**Flujo de un release:**

1. El trabajo se fusiona en `develop`. Cuando hay que publicar, se abre un PR `develop → main` (merge commit).
2. Al llegar a `main`, release-please abre o actualiza el PR **`chore(release): vX.Y.Z`**, que sube `Cargo.toml` y escribe el CHANGELOG en español (Añadido, Corregido…).
3. El mantenedor fusiona ese PR. Al hacerlo:
   - se crea el tag `vX.Y.Z` (los tags `v*` no se pueden mover ni borrar);
   - se publica el release;
   - se compilan los paquetes de macOS universal, Linux y Windows con su sha256.
4. Las apps instaladas muestran el aviso de versión nueva.
5. Después se fusiona `main` en `develop` para traer el cambio de versión.

Como los PR que abre GitHub Actions no disparan otros workflows, el PR de release no corre CI. Ya pasó por CI en `develop` y en el PR a `main`, así que el mantenedor lo fusiona directamente.

El tag manual (`git tag vX.Y.Z` sobre `main`) sigue funcionando para casos excepcionales: el workflow «Release (tag manual)» exige que el tag esté en `main` y coincida con `Cargo.toml`.

## Etiquetas

- Los PR se etiquetan solos por área según los archivos que tocan (`area: render`, `area: sidebar`, `area: platform`…). Ver [.github/labeler.yml](.github/labeler.yml). Los PR desde un fork no se etiquetan solos (su token es de solo lectura).
- Los issues usan `bug`, `enhancement`, `good first issue`, `help wanted`, `triage`, `security`, `agents`, `keyboard` y `pets`.
- Los milestones agrupan lo que entra en cada versión.

## Ideas para empezar

En los issues, la etiqueta `good first issue`; lo que falta del proyecto está en [ROADMAP.md](ROADMAP.md).
