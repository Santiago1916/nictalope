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
- **Daemon (opcional, `[daemon] enabled`):** el proceso que mantiene vivos los paneles al cerrar la ventana atiende solo por un socket Unix (sin red) en una carpeta `0700`, y solo a tu usuario corriendo el mismo ejecutable de nictalope, con una clave del daemon (archivo `0600`, nunca en el entorno de los paneles) y una clave por panel para reconectarse. Un script o paquete que corre en un panel no puede abrir, leer ni escribir paneles por ahí; con el binario de nictalope solo puede listarlos, cerrarlos o parar el daemon. La API de los agentes sigue pasando por la app, así que `[api] read_other_panes` y `send_other_panes` valen igual. El límite: un proceso con tu usuario puede leer tus archivos o inyectarse en tus procesos, y contra eso no protege ningún socket local. Detalle en `src/daemon.rs`.
- **Agentes:** nictalope lee los transcripts de Claude Code solo para contar tokens, en tu disco, sin copiarlos a ningún lado.

## Reportar una vulnerabilidad

No abras un issue público. Usa **Security › Report a vulnerability** en el repositorio de GitHub (aviso privado). Respondo dentro de una semana.
