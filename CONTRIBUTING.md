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

## Flujo

1. Abre un issue (o comenta uno existente) antes de un cambio grande.
2. Crea una rama desde `main`: `feat/<tema>`, `fix/<tema>`, `docs/<tema>`.
3. Abre el PR contra `main`. `main` está protegida: solo entra por PR con el CI en verde.
4. Se fusiona con *squash*, así que **el título del PR es el commit final** y tiene que seguir la convención.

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
- **Capturas:** `NICTALOPE_SCREENSHOT=/tmp/x.bmp ./target/release/nictalope` guarda una captura de la ventana. Con `NICTALOPE_CONFIG` y `NICTALOPE_DATA_DIR` la pruebas sin tocar tu configuración.

## Releases (mantenedores)

1. Sube la versión en `Cargo.toml` y mueve lo de `[Sin publicar]` a `## [x.y.z] - fecha` en CHANGELOG.md.
2. `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. El workflow `Release` compila, arma `nictalope.app`, lo comprime con su sha256 y publica el release con las notas del CHANGELOG. Los usuarios reciben el aviso dentro de la app.

## Ideas para empezar

En [ROADMAP.md](ROADMAP.md) hay tareas marcadas con dificultad «baja», y en los issues la etiqueta `good first issue`.
