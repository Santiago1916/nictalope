# Contribuir a nictalope

¡Gracias por sumarte! Issues y PRs en español o inglés.

## Antes de abrir un PR

```bash
cargo fmt --check
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo test
```

Los tres corren en CI y deben pasar.

## Pautas

- Un PR = un cambio. Si toca el renderer o el teclado, describe cómo lo probaste (layout de teclado, agente, tema).
- **Teclado:** no rompas el teclado español: ⌥ escribe `@ # | [ ]`. Si cambias `src/keys.rs`, agrega casos al test.
- **Privacidad:** nada de red ni telemetría. Si una función necesita red, tiene que ser opt-in y estar documentada.
- **Memoria:** mide antes y después con `footprint -p $(pgrep -x nictalope)` si tocas render o buffers.
- **Commits:** mensajes cortos en imperativo (`feat: ...`, `fix: ...`, `docs: ...`).

## Ideas para empezar

En [ROADMAP.md](ROADMAP.md) hay tareas marcadas con dificultad «baja»: notificaciones OSC 9/777, costo con el statusLine de Claude, importar temas, la .app firmada.

## Estructura

Ver [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
