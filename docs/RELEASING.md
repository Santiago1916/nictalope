# Guía de versiones y releases

Esta guía resume el proceso real de publicación de **nictalope**, definido en [`.github/workflows/`](../.github/workflows/) y [`release-please-config.json`](../release-please-config.json).

## Ramas y política de fusión

| Destino | Ramas permitidas | Método de fusión |
|---|---|---|
| `develop` | `feat/*`, `fix/*`, `docs/*`, `ci/*`, `chore/*`… | **Squash** únicamente |
| `main` | `develop`, `hotfix/*`, `release-please--*` | **Merge commit** únicamente |

- `ci.yml` exige el estado `check`, que pasa cuando `build` termina en verde en todos sus sistemas o cuando se salta porque el PR solo toca documentación. En un PR, `build` corre en `linux` (completo, con la prueba de interfaz) y en `windows` (clippy y tests). En cada push a `develop` y `main` corre completo en `macos`, `linux` y `windows`, y `build (macos)` prueba además el binario Intel bajo Rosetta 2.
- `commits.yml` valida el título del PR y los commits contra Conventional Commits (`scripts/check-commit.sh`).
- `branch-policy.yml` rechaza cualquier PR hacia `main` cuya rama de origen no sea `develop`, `hotfix/*` o `release-please--*`.
- `labeler.yml` etiqueta el PR según los archivos que toca ([`.github/labeler.yml`](../.github/labeler.yml)). Es informativo, no es un check obligatorio, y se salta en los PR desde un fork.

## Cómo publicar una versión

1. **Abrir PR `develop` → `main`:** antes, revisar que el último push a `develop` tenga la CI en verde, porque es el que prueba macOS e Intel. Después, esperar la CI del PR en verde y fusionar con **merge commit** (nunca squash, para preservar el historial que lee `release-please`).
2. **Revisar el PR de `release-please`:** al entrar el merge en `main`, `release-please.yml` abre o actualiza el PR `chore(release): vX.Y.Z` desde una rama `release-please--*`.
   - Sube la versión en `Cargo.toml` y `.release-please-manifest.json`, y redacta `CHANGELOG.md` en español (*Añadido*, *Corregido*, *Rendimiento*, *Revertido*, *Documentación*).
   - Mientras la versión sea `< 1.0.0` (`bump-minor-pre-major: true`), `feat:` y `feat!:` suben el número menor (`0.Y.0`) y `fix:` sube el parche (`0.Y.Z`).
   - Revisar que el `CHANGELOG.md` refleje bien los cambios. Como el PR lo abre `GITHUB_TOKEN`, no dispara workflows de PR (el código ya pasó CI en `develop` y en el PR a `main`).
3. **Fusionar `chore(release): vX.Y.Z` en `main`** con **merge commit**.
4. **Esperar los paquetes del release:** al fusionarse el PR de versión, `release-please.yml` crea el tag `vX.Y.Z` y el release en GitHub **en borrador** (`draft` y `force-tag-creation`), e invoca `build-release.yml` para compilar y adjuntar los tres paquetes con sus `.sha256`. Recién con los seis archivos arriba lo publica: así la app nunca ofrece una versión cuyo paquete todavía no existe (además, la app solo la ofrece si ve el paquete de su sistema). Si un build falla, el release queda en borrador hasta volver a correrlo.
   - `nictalope-vX.Y.Z-macos-universal.zip` (`.sha256`)
   - `nictalope-vX.Y.Z-linux-x86_64.tar.gz` (`.sha256`)
   - `nictalope-vX.Y.Z-windows-x86_64.zip` (`.sha256`)

   Verificar con:
   ```bash
   gh run list --branch main -L 3
   gh release view vX.Y.Z --json assets -q '.assets[].name'
   ```

   Si existe el secret `HOMEBREW_TAP_TOKEN`, el mismo workflow copia [`packaging/homebrew/nictalope.rb`](../packaging/homebrew/nictalope.rb) a `Santiago1916/homebrew-tap` (`Casks/nictalope.rb`) con la versión y el `sha256` del zip de macOS, para que `brew install --cask santiago1916/tap/nictalope` y `brew upgrade` tomen el release. Sin el secret, el paso se salta y el tap queda en la versión anterior; los pre-releases (`vX.Y.Z-rc.1`) nunca lo tocan.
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

## Firma Developer ID y notarización en macOS (opcional)

Por defecto, `scripts/install.sh --no-install` firma `nictalope.app` con firma ad-hoc. Si el repositorio tiene configurados los secrets de Apple Developer ID en **Settings › Secrets and variables › Actions**, el job `macos` de `build-release.yml` firma el bundle con hardened runtime (`--options runtime --timestamp`), lo verifica y —si también están los secrets de notarización— lo envía a Apple y grapa el ticket antes de empaquetar el `.zip`.

| Secret | Obligatorio para | Descripción |
|---|---|---|
| `MACOS_CERT_P12` | Firma Developer ID | Certificado `Developer ID Application` exportado en `.p12` y codificado en base64 (`base64 -i cert.p12 \| tr -d '\n'`). |
| `MACOS_CERT_PASSWORD` | Firma Developer ID | Contraseña del archivo `.p12`. |
| `MACOS_SIGNING_IDENTITY` | Firma Developer ID | Nombre de la identidad de firma (ej. `Developer ID Application: Nombre (TEAMID)`). |
| `APPLE_ID` | Notarización | Correo de la cuenta Apple Developer usada con `notarytool`. |
| `APPLE_APP_PASSWORD` | Notarización | Contraseña específica de app generada en appleid.apple.com. |
| `APPLE_TEAM_ID` | Notarización | Team ID de 10 caracteres del equipo de Apple Developer. |

- Si `MACOS_CERT_P12` o `MACOS_SIGNING_IDENTITY` no están definidos, el release continúa sin fallar manteniendo la firma ad-hoc.
- Si solo están los secrets de firma (sin `APPLE_ID`, `APPLE_APP_PASSWORD` o `APPLE_TEAM_ID`), el bundle se firma con Developer ID y se omite la notarización.
- El llavero temporal (`build.keychain-db`) y el `.p12` decodificado se eliminan siempre en un paso `if: always()`.
