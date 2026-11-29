# Contribuir a nictalope

¡Gracias por sumarte! Issues y PRs en español o inglés. Antes de empezar, lee los [principios del proyecto](docs/PRINCIPLES.md) y el [código de conducta](CODE_OF_CONDUCT.md).

## Preparar el entorno

```bash
git clone https://github.com/Santiago1916/nictalope.git && cd nictalope
```

```bash
./scripts/setup-hooks.sh
```

El hook valida cada mensaje de commit antes de crearlo.

## Ramas

| Rama | Para qué | Recibe PRs de | Cómo se fusiona |
|---|---|---|---|
| `main` | **Producción.** Lo que usan las personas; cada versión es un tag `vX.Y.Z`. | `develop` (release) y `hotfix/*` | merge commit |
| `develop` | **Desarrollo.** Rama por defecto; aquí se integra todo. | `feat/*`, `fix/*`, `docs/*`, `chore/*`… | squash |
| `feat/<tema>`, `fix/<tema>`… | Tu trabajo. Sale de `develop`. | — | — |
| `hotfix/<tema>` | Arreglo urgente de producción. Sale de `main`. | — | — |

Las dos ramas principales están protegidas: no se puede pushear directo, borrarlas ni reescribir su historia. Todo entra por PR con CI en verde, commits válidos y la aprobación del dueño del código. Un workflow rechaza los PR a `main` que no vengan de `develop` o `hotfix/*`.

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
- **Alcances habituales:** `pane`, `render`, `keys`, `sidebar`, `pet`, `profiles`, `sessions`, `config`, `themes`, `updates`, `ci`.
- `!` después del tipo marca un cambio incompatible: `feat(config)!: rename [ui] to [interface]`.
- El cuerpo explica el qué y el porqué.
- Sin trailers de autoría de herramientas de IA (`Co-Authored-By: Claude…`, "Generated with…"). El hook y el CI los rechazan.

Ejemplos:

```
feat(pet): add a fox that reacts to agent status
fix(keys): keep ⌥ typing @ on Spanish keyboards
docs: explain account profiles
```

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

Los tres corren en CI y deben pasar, igual que la verificación de commits.

## Pautas

- Un PR = un cambio. Si toca el renderer o el teclado, cuenta cómo lo probaste (layout de teclado, agente, tema).
- **Teclado:** no rompas el teclado español: ⌥ escribe `@ # | [ ]`. Si cambias `src/keys.rs`, agrega casos al test.
- **Multiplataforma:** lo que dependa del sistema va en `src/platform.rs` (o detrás de `cfg`). El CI compila y prueba en macOS Apple Silicon, macOS Intel, Linux y Windows; los cuatro tienen que pasar.
- **Privacidad:** nada de red ni telemetría. Si una función necesita red, tiene que ser opt-in y estar documentada en SECURITY.md.
- **Memoria:** mide antes y después con `footprint -p $(pgrep -x nictalope)` si tocas el render o los buffers.
- **Config:** si agregas una opción, ponla en la plantilla de `src/config.rs` (con su comentario) y en el README.
- **Pruebas con la app real** (variables de entorno):
  - `NICTALOPE_SCREENSHOT=/tmp/x.bmp` guarda una captura de la ventana y la cierra; `NICTALOPE_SHOT_DELAY_MS` dice cuándo.
  - `NICTALOPE_LAUNCH="claude --model haiku"` y `NICTALOPE_CWD=~/proyecto` abren la primera pestaña con un comando y en esa carpeta.
  - `NICTALOPE_TYPE='texto\n'` (con `NICTALOPE_TYPE_DELAY_MS`) teclea en el panel.
  - `NICTALOPE_DEMO_ARRANGE=1` arma una vista dividida de ejemplo, y `NICTALOPE_WELCOME=1` fuerza la bienvenida.
  - `NICTALOPE_CONFIG` y `NICTALOPE_DATA_DIR` aíslan la configuración y el estado.
  - `NICTALOPE_DEMO_ACTION` abre una vista (`reader`, `flight`, `metrics`, `review:archivo:línea:texto`…); `NICTALOPE_DEMO_FLIGHT` y `NICTALOPE_DEMO_READER` les pasan un transcript.

## Prueba de humo de la interfaz

`scripts/ui-smoke.sh` abre la app real una vez por escenario (arranque con texto, paleta ⌘P, Ajustes en Diseño y en Distribución, lector, métricas, grabadora de vuelo con un transcript sintético, revisión de un diff y vista dividida) y guarda una captura de cada uno. Falla si la app se cae o entra en pánico, si la captura no se generó, si sale de un solo color o si es igual a la del arranque (la vista no se abrió). Todo corre aislado en un temporal: config, estado, un repo de demo creado al vuelo y una carpeta de Claude propia; no lee `~/.claude` ni tu `.zshrc`.

```bash
cargo build && scripts/ui-smoke.sh
```

- Las capturas (PNG), los logs y `summary.md` quedan en `target/ui-smoke/`. Míralas antes de abrir un PR que toque la interfaz.
- `--only paleta,revision` corre solo esos escenarios (`--list` los muestra), `--bin` prueba otro binario y `--out` cambia la carpeta.
- `UI_SMOKE_DELAY_MS` (6000) dice cuándo se toma la captura y `UI_SMOKE_TIMEOUT` (60 s) cuándo se da la app por colgada.
- Solo necesita `bash`, `git` y `python3` (biblioteca estándar: la conversión a PNG la hace `scripts/ui-shot.py`). En Linux sin pantalla: `xvfb-run -a -s "-screen 0 1920x1200x24" scripts/ui-smoke.sh`. En Windows, desde Git Bash.
- Para un escenario nuevo, agrega una línea a `SCENARIOS` en el script con las variables `NICTALOPE_DEMO_*` que lo arman (si falta un gancho, súmalo en la vista, mínimo y comentado).

En la CI, el job `ui` corre el script en Linux (Xvfb + Mesa llvmpipe), macOS y Windows con el binario que ya compiló `build`, sube las capturas como artefacto `ui-<sistema>` y deja la tabla de resultados en el resumen del run.

No se comparan contra capturas de referencia: las fuentes y el render cambian entre máquinas. Si más adelante hace falta, la forma razonable es guardar referencias por sistema en `docs/img/ui-ref/<sistema>/` y comparar con tolerancia (por ejemplo, fracción de píxeles que difieren más de un umbral de color, o un hash perceptual), como aviso en el resumen y no como falla.

## Versiones y releases (automático)

Las versiones siguen [SemVer](https://semver.org/lang/es/) y las calcula **release-please** a partir de los commits. Nadie edita la versión ni el CHANGELOG a mano.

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

- Los PR se etiquetan solos por área según los archivos que tocan (`area: render`, `area: sidebar`, `area: platform`…). Ver [.github/labeler.yml](.github/labeler.yml).
- Los issues usan `bug`, `enhancement`, `good first issue`, `help wanted`, `triage`, `security`, `agents`, `keyboard` y `pets`.
- Los milestones agrupan lo que entra en cada versión.

## Ideas para empezar

En [ROADMAP.md](ROADMAP.md) hay tareas marcadas con dificultad «baja», y en los issues la etiqueta `good first issue`.
