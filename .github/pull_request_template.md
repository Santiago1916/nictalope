## Qué cambia

<!-- Una o dos frases. Si cierra un issue: "Closes #123". -->

## Cómo lo probé

<!-- Agente, tema, distribución de teclado, capturas si cambia la interfaz. -->

## Checklist

- [ ] Va contra `develop` (o es un release / hotfix contra `main`)
- [ ] El título del PR sigue Conventional Commits (`feat: ...`, `fix(pane): ...`)
- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` y `cargo test` pasan
- [ ] No agrega red ni telemetría (o es opt-in y está en SECURITY.md)
- [ ] Si cambia la config, actualicé la plantilla de `src/config.rs` y `docs/CONFIG.md`
- [ ] Si es visible para el usuario, agregué una línea a CHANGELOG.md

## Revisión de seguridad (si aplica)

<!-- Completar si el PR toca canales locales (`bridge`, `ide`, `api`, `cauce`, `daemon`), plugins, `Command::new`, bloques `unsafe` o `.github/workflows/`. -->

- [ ] No expone puertos, sockets ni tokens fuera de `127.0.0.1` / permisos `0600`/`0700`
- [ ] Valida entradas externas, rutas y argumentos pasados a `Command::new` sin inyección de shell
- [ ] Cualquier bloque `unsafe` tiene comentario `// SAFETY:` justificado y alcance mínimo
- [ ] Los cambios en `.github/workflows/` mantienen permisos mínimos y no exponen secrets en logs ni forks
