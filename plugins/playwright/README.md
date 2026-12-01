# Plugin de Playwright

Lleva Playwright dentro de la propia ventana de **nictalope** (sin abrir ventanas externas ni meter un navegador en el binario):

- **El MCP de Playwright en modo headless (`@playwright/mcp@latest --headless --config {plugin}/mcp-config.json`):**
  cuando Claude Code, Codex o `agy` abren o interactúan con una página, Chrome corre en segundo plano y nictalope detecta su puerto CDP local para mostrar el navegador en vivo en un panel dividido (`⌘⇧I`), con clics, scroll, teclado y barra de URL.
- **⌘P › «Playwright: tests con UI»** (`npx playwright test --ui-host 127.0.0.1 --ui-port 0`) y **«Playwright: ver el último reporte»** (`npx playwright show-report --host 127.0.0.1 --port 0`): levantan el servidor en un split inferior de la misma pestaña y abren la interfaz directamente dentro del visor integrado de nictalope.
- **⌘P › «Playwright: grabar un test»** (`npx playwright codegen`, en un split a la derecha).
- **El prompt «Valida en el navegador»** en la biblioteca del compositor (`⌘⇧E`): le pide al agente que compruebe el cambio en el navegador antes de darlo por terminado.

## Instalarlo o actualizarlo

Desde **⚙ Ajustes › Plugins** (Instalar / Actualizar) o en la terminal:

```sh
nictalope plugin add playwright
```

Necesitas Node (`npx`), Google Chrome (o Chromium) y Playwright en tu proyecto (`npm init playwright@latest`). Para quitarlo: `nictalope plugin remove playwright`.

El formato del manifiesto está en [docs/PLUGINS.md](../../docs/PLUGINS.md).
