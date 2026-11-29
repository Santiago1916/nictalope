# Plugin de Playwright

Lleva Playwright a nictalope sin que nada de eso viva en el binario:

- **⌘P › «Playwright: tests con UI»** (`npx playwright test --ui`), **«grabar un test»** (`npx playwright codegen`,
  en un split a la derecha) y **«ver el último reporte»** (`npx playwright show-report`). Corren en la carpeta del
  panel enfocado.
- **El MCP de Playwright** (`npx @playwright/mcp@latest`) para los agentes que abras desde nictalope: Claude Code y
  Codex lo reciben solos; para agy, ⌘P › «Sincronizar MCP con agy».
- **El prompt «Valida en el navegador»** en la biblioteca del compositor (⌘⇧E): le pide al agente que compruebe el
  cambio en el navegador antes de darlo por terminado.

## Instalarlo

Desde la carpeta del repo de nictalope:

```sh
nictalope plugin add plugins/playwright
```

Te muestra los comandos que puede correr y te pide confirmar. Necesitas Node (`npx`) y Playwright en tu proyecto
(`npm init playwright@latest`). Para quitarlo: `nictalope plugin remove playwright`.

El formato del manifiesto está en [docs/PLUGINS.md](../../docs/PLUGINS.md).
