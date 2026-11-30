# Seguridad

nictalope es una terminal local. Estas son sus garantías y cómo reportar un problema.

## Qué hace y qué no

- **Red:** la única llamada de red es el aviso de versiones: un GET a `api.github.com/repos/Santiago1916/nictalope/releases/latest`, como mucho una vez al día y sin enviar datos tuyos. Se apaga con `[updates] check = false`. nictalope nunca descarga ni instala nada por su cuenta.
- **Telemetría:** ninguna.
- **Avisos al celular:** solo si los activas (`[integrations.push]`). Mandan a la URL que configures un texto corto («claude terminó», «claude pide permiso: Write»), sin el contenido de tus archivos.
- **Canal con los agentes:** los hooks de Claude le hablan a nictalope por `127.0.0.1`, en un puerto aleatorio y con un token secreto que solo tienen los paneles de esa ejecución. Las decisiones de permiso salen de tus clics en el sidebar; si no respondes, Claude pregunta como siempre.
- **Portapapeles:** los programas pueden escribir en él (OSC 52) y nictalope te avisa cuando pasa; se puede bloquear con `[security] allow_clipboard_write = false`. Leer tu portapapeles desde la terminal no está permitido nunca.
- **Pegado:** si pegas varias líneas en un shell, antes de ejecutarlas pide confirmación y muestra qué se va a correr. Avisa si detecta comandos delicados (`sudo`, `rm -rf`, `curl | sh`…). En modo *bracketed paste* se eliminan los ESC del texto pegado.
- **Títulos de ventana:** se eliminan los caracteres de control y se limita el largo.
- **Archivos:** `state.json` y `updates.json` se escriben con permisos `0600`. Si otro usuario puede editar tu `config.toml` (que define comandos en `[[launchers]]`), lo verás como error en la barra de estado.
- **Secretos:** viven en el llavero del sistema operativo, cifrados. nictalope solo guarda sus nombres. Un secreto se inyecta como variable de entorno solo en el panel que lo pide (perfil o servidor MCP), y los archivos MCP generados para Claude llevan `${VARIABLE}` en lugar del valor. Un agente puede leer su entorno, y lo que lee viaja a su modelo; por eso conviene usar tokens acotados y revocables. «Sincronizar con agy» escribe en la config de agy, que la guarda en texto plano, y siempre pide confirmación.
- **Daemon (opcional, `[daemon] enabled`, apagado por defecto):** mantiene vivos los procesos de los paneles al cerrar la ventana y atiende por un socket Unix (sin red) en una carpeta `0700`, así que **otros usuarios** quedan afuera. Contra un programa que corre **con tu usuario** no hay frontera: mientras la ventana está cerrada, cualquiera de tus procesos (también uno dentro de un panel: un script, un paquete de npm, un servidor MCP, un agente) puede conectarse y leer o escribir los paneles desconectados, y `[api] read_other_panes` / `send_other_panes` dejan de aislarlos. Además, mientras el daemon vive (también con la ventana abierta), quien tenga su clave puede pedirle `Spawn` (abrir procesos nuevos, que en macOS heredan los permisos de privacidad que le diste a nictalope.app), `List`, `Kill` y `Stop`. Las verificaciones (tu usuario, el mismo ejecutable de nictalope, una clave del daemon y una por panel) frenan errores y programas torpes, no a uno que lo intente: puede hacer `fork` + `exec` de nictalope y hablar por el socket heredado, leer las claves de tus archivos o inyectarse con `DYLD_INSERT_LIBRARIES` / `LD_PRELOAD` (la app no usa hardened runtime). La app lo avisa una vez al prenderlo. Un daemon de otra versión se cierra al abrir la app; uno de otro binario de nictalope que sigue en uso (la app instalada mientras corre un `cargo run`) no se toca: los paneles nuevos corren dentro de la app hasta que lo cierres con `nictalope daemon stop`. Detalle y siguiente paso en `src/daemon.rs`.
- **Agentes:** nictalope lee los transcripts de Claude Code solo para contar tokens, en tu disco, sin copiarlos a ningún lado.

## Reportar una vulnerabilidad

No abras un issue público. Usa **Security › Report a vulnerability** en el repositorio de GitHub (aviso privado). Respondo dentro de una semana.
