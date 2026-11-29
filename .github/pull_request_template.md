## Qué cambia

<!-- Una o dos frases. Si cierra un issue: "Closes #123". -->

## Cómo lo probé

<!-- Agente, tema, distribución de teclado, capturas si cambia la interfaz. -->

## Checklist

- [ ] Va contra `develop` (o es un release / hotfix contra `main`)
- [ ] El título del PR sigue Conventional Commits (`feat: ...`, `fix(pane): ...`)
- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` y `cargo test` pasan
- [ ] No agrega red ni telemetría (o es opt-in y está en SECURITY.md)
- [ ] Si cambia la config, actualicé la plantilla de `src/config.rs` y el README
- [ ] Si es visible para el usuario, agregué una línea a CHANGELOG.md
