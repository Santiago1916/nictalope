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
- **Privacidad:** nada de red ni telemetría. Si una función necesita red, tiene que ser opt-in y estar documentada en SECURITY.md.
- **Memoria:** mide antes y después con `footprint -p $(pgrep -x nictalope)` si tocas el render o los buffers.
- **Config:** si agregas una opción, ponla en la plantilla de `src/config.rs` (con su comentario) y en el README.
- **Pruebas con la app real** (variables de entorno):
  - `NICTALOPE_SCREENSHOT=/tmp/x.bmp` guarda una captura de la ventana y la cierra; `NICTALOPE_SHOT_DELAY_MS` dice cuándo.
  - `NICTALOPE_LAUNCH="claude --model haiku"` y `NICTALOPE_CWD=~/proyecto` abren la primera pestaña con un comando y en esa carpeta.
  - `NICTALOPE_TYPE='texto\n'` (con `NICTALOPE_TYPE_DELAY_MS`) teclea en el panel.
  - `NICTALOPE_DEMO_ARRANGE=1` arma una vista dividida de ejemplo, y `NICTALOPE_WELCOME=1` fuerza la bienvenida.
  - `NICTALOPE_CONFIG` y `NICTALOPE_DATA_DIR` aíslan la configuración y el estado.

## Releases (mantenedores)

1. En `develop`, sube la versión en `Cargo.toml` y mueve lo de `[Sin publicar]` a `## [x.y.z] - fecha` en CHANGELOG.md.
2. Abre un PR `develop → main` titulado `chore(release): vX.Y.Z` y fusiónalo con merge commit.
3. En `main`: `git tag vX.Y.Z && git push origin vX.Y.Z`. El workflow rechaza tags que no estén en `main`.
4. El workflow `Release` compila, arma `nictalope.app`, lo comprime con su sha256 y publica el release con las notas del CHANGELOG. Los usuarios reciben el aviso dentro de la app.

## Ideas para empezar

En [ROADMAP.md](ROADMAP.md) hay tareas marcadas con dificultad «baja», y en los issues la etiqueta `good first issue`.
