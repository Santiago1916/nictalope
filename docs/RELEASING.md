# Guía de versiones y releases

Esta guía resume el proceso real de publicación de **nictalope**, definido en [`.github/workflows/`](../.github/workflows/) y [`release-please-config.json`](../release-please-config.json).

## Ramas y política de fusión

| Destino | Ramas permitidas | Método de fusión |
|---|---|---|
| `develop` | `feat/*`, `fix/*`, `docs/*`, `ci/*`, `chore/*`… | **Squash** únicamente |
| `main` | `develop`, `hotfix/*`, `release-please--*` | **Merge commit** únicamente |

- `branch-policy.yml` rechaza cualquier PR hacia `main` cuya rama de origen no sea `develop`, `hotfix/*` o `release-please--*`.
- `commits.yml` valida el título del PR y los commits contra Conventional Commits (`scripts/check-commit.sh`).
- `ci.yml` exige el estado `check`, que pasa solo cuando terminan en verde `build` en los 4 sistemas (`linux`, `macos-apple-silicon`, `macos-intel`, `windows`) y `ui` (`linux`, `macos-apple-silicon`, `windows`).

## Cómo publicar una versión

1. **Abrir PR `develop` → `main`:** esperar la CI en verde y fusionar con **merge commit** (nunca squash, para preservar el historial que lee `release-please`).
2. **Revisar el PR de `release-please`:** al entrar el merge en `main`, `release-please.yml` abre o actualiza el PR `chore(release): vX.Y.Z` desde una rama `release-please--*`.
   - Sube la versión en `Cargo.toml` y `.release-please-manifest.json`, y redacta `CHANGELOG.md` en español (*Añadido*, *Corregido*, *Rendimiento*, *Revertido*, *Documentación*).
   - Mientras la versión sea `< 1.0.0` (`bump-minor-pre-major: true`), `feat:` y `feat!:` suben el número menor (`0.Y.0`) y `fix:` sube el parche (`0.Y.Z`).
   - Revisar que el `CHANGELOG.md` refleje bien los cambios. Como el PR lo abre `GITHUB_TOKEN`, no dispara workflows de PR (el código ya pasó CI en `develop` y en el PR a `main`).
3. **Fusionar `chore(release): vX.Y.Z` en `main`** con **merge commit**.
4. **Esperar los paquetes del release:** al fusionarse el PR de versión, `release-please.yml` crea el tag `vX.Y.Z` y el release en GitHub, e invoca `build-release.yml` para compilar y adjuntar los tres paquetes con sus `.sha256`:
   - `nictalope-vX.Y.Z-macos-universal.zip` (`.sha256`)
   - `nictalope-vX.Y.Z-linux-x86_64.tar.gz` (`.sha256`)
   - `nictalope-vX.Y.Z-windows-x86_64.zip` (`.sha256`)

   Verificar con:
   ```bash
   gh run list --branch main -L 3
   gh release view vX.Y.Z --json assets -q '.assets[].name'
   ```
5. **Llevar la versión de vuelta a `develop`:** crear la rama `chore/sync-main-X.Y.Z` desde `origin/main`, abrir PR a `develop` con título `chore(release): sync vX.Y.Z from main into develop` y fusionarlo con **squash**:
   ```bash
   git fetch origin
   git switch -c chore/sync-main-X.Y.Z origin/main
   git push -u origin chore/sync-main-X.Y.Z
   ```

> Para casos excepcionales sigue existiendo `release.yml` (tag manual `vX.Y.Z`), que verifica que el commit pertenezca a `main` y coincida con la versión de `Cargo.toml` antes de llamar a `build-release.yml`. Un arreglo urgente sale de `main` como `hotfix/*`, entra a `main` con merge commit, pasa por su release y luego se sincroniza a `develop`.

## Varias funciones en un PR con squash

Como `develop` se fusiona con squash, un PR que agrupa varias funciones o arreglos deja un único commit. Para que `release-please` liste cada entrada por separado en el `CHANGELOG.md`, añade un bloque `BEGIN_COMMIT_OVERRIDE` / `END_COMMIT_OVERRIDE` en la descripción del PR antes de fusionarlo en `develop`:

```text
BEGIN_COMMIT_OVERRIDE
feat(settings): add keys vault, schedule and plugins sections
feat(plugins): add the Archify plugin
fix(unattended): stop leaking processes from the Linux inhibitor
END_COMMIT_OVERRIDE
```

GitHub incluye la descripción del PR en el cuerpo del commit de squash y `release-please` extrae cada línea del bloque como un commit independiente.

## Cambios que rompen (*breaking changes*)

- Marca el commit o el título del PR con `!` tras el tipo o alcance (`feat(api)!: …`) o con el pie `BREAKING CHANGE: …` en el cuerpo (desde `1.0.0` sube la versión mayor; antes de `1.0.0` sube la menor).
- Añade además una nota explícita en español explicando qué cambia y cómo migrar tanto en la descripción del **PR de versión** (`chore(release): vX.Y.Z`) como en las **notas del release** en GitHub (`gh release edit vX.Y.Z --notes …`).

## Fallos de red en los runners

Si un job de CI o de compilación del release falla por un problema transitorio de red del runner (por ejemplo `ENOTFOUND` al subir o bajar artefactos, cortes al instalar paquetes de `apt` o al descargar dependencias), relanza únicamente los jobs fallidos:

```bash
gh run rerun <id> --failed
```

Si lo que falla es un test, `clippy`, el formato o la prueba de humo de interfaz, **no fusiones ni relances sin cambios**: corrige la causa en la rama del PR con un commit `fix:` o `test:` y espera de nuevo la CI en verde.
