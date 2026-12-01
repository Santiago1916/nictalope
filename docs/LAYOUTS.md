# Layouts por proyecto (`.nictalope.toml`)

Un `.nictalope.toml` en la raíz del repo declara cómo se trabaja en ese proyecto: qué pestañas se
abren, cómo se dividen y qué corre en cada panel. Por ejemplo, Claude a la izquierda, el dev server
arriba a la derecha y los tests abajo. Con el archivo en el repo, todo el equipo abre lo mismo con
un clic.

![Layout de tres paneles abierto desde .nictalope.toml](img/layout-proyecto.webp)

## Cómo se abre

- **Desde el sidebar:** cuando el panel enfocado está en una carpeta del repo, aparece la tarjeta
  «*repo* trae un layout» con el botón **Abrir**. La ✕ la esconde hasta que cierres nictalope.
- **Desde la barra de búsqueda** (Ctrl+Espacio o ⌘P; Ctrl+Shift+P en Linux y Windows): «Abrir el layout del proyecto».
- **Con un atajo propio:** no trae uno de fábrica; puedes asignarle uno en `[keys]`, por ejemplo
  `project_layout = "cmd+alt+l"`.

nictalope busca el archivo desde la carpeta del panel hacia arriba y se detiene en la raíz del repo
(la carpeta con `.git`) o en tu carpeta personal. Cada `[[tab]]` se abre como una pestaña nueva; las
que ya tenías no se tocan.

## La primera vez pide confiar

El archivo llega con el repo, así que puede traer cualquier comando. Antes de correrlo, nictalope
muestra cada panel con su carpeta, su comando y su perfil, y espera que elijas **Confiar y abrir**.

La confianza se guarda en `trusted-layouts.json`, en la carpeta de estado de nictalope (solo legible
por tu usuario). Se guarda el hash SHA-256 del contenido, no solo la ruta. Si el archivo cambia (por
un `git pull`, por ejemplo), se vuelve a preguntar y el diálogo avisa que cambió.

Un `.nictalope.toml` que es un enlace simbólico no se usa: un repo ajeno con
`.nictalope.toml -> ../tu-app/.nictalope.toml` heredaría la confianza que le diste a tu archivo y
correría sus comandos en el otro repo. Los comandos se muestran con lo invisible escrito (`\n`,
`\u{202E}`…), para que lo que ves sea lo que corre.

## Formato

```toml
# Perfil por defecto de todos los paneles (opcional; ver [[profiles]] en la config).
profile = "Trabajo"

# Una pestaña: Claude a la izquierda (60 %) y, a la derecha, el dev server arriba y los tests abajo.
[[tab]]
split = "right"
sizes = [3, 2]
panes = [
  { command = "claude", focus = true },
  { split = "down", panes = [
    { command = "npm run dev", cwd = "web" },
    { command = "npm test -- --watch" },
  ] },
]

# Otra pestaña: un shell en la raíz del repo.
[[tab]]
```

Cada nodo es **un panel** o **un split**:

| Campo | En | Qué hace |
|---|---|---|
| `command` | panel | Lo que corre al abrir. Sin `command`, el panel es un shell. Cuando el comando termina, queda un shell en el panel. |
| `cwd` | panel | Carpeta relativa a la raíz del repo (`"web"`, `"packages/api"`). No acepta rutas absolutas ni `..`. Si la carpeta no existe, el panel se abre en la raíz y se avisa. |
| `focus` | panel | `true` en el panel que queda enfocado. Si ninguno lo tiene, se enfoca el primero. |
| `split` | split | `"right"` (lado a lado, por defecto) o `"down"` (uno encima del otro). |
| `panes` | split | Los hijos, de izquierda a derecha o de arriba abajo. Pueden ser paneles o más splits. |
| `sizes` | split | Tamaño relativo de cada hijo: `[3, 2]` es 60 % y 40 %. Por defecto, todos iguales. |
| `profile` | arriba, split o panel | Perfil de cuenta. Se hereda hacia adentro: el de un panel gana sobre el de su split, y ese sobre el de arriba. Sin perfil, se usa el que corresponde a la carpeta (o el por defecto). |

`[[tab]]` acepta los mismos campos que un nodo: una pestaña con `command` es un solo panel; con
`panes` es un split.

Las tablas en línea de varias líneas (`{ ... }` partidas en renglones, como arriba) son de TOML 1.1.
Si prefieres la forma clásica, sirve igual:

```toml
[[tab]]
split = "right"

  [[tab.panes]]
  command = "claude"

  [[tab.panes]]
  command = "npm run dev"
```

## Verificar al terminar el turno (`[verify]`)

El mismo archivo puede declarar con qué se comprueba que el trabajo sirve. Cada vez que un agente
(Claude, Codex, agy u opencode) termina un turno en el repo, nictalope corre ese comando aparte, sin
tocar el panel del agente:

```toml
[verify]
command = "cargo test -q"   # obligatorio; corre con sh -c (cmd /C en Windows) en la raíz del repo
timeout_secs = 300          # opcional (1 a 3600, por defecto 300); al pasarse se mata y cuenta como fallo
tail_lines = 60             # opcional (1 a 500, por defecto 60): líneas del final que se guardan
```

- **Si pasa** (código de salida 0), la tarjeta del agente en el sidebar muestra un «✓ verificado» y
  nada más. Mientras corre dice «verificando…».
- **Si falla** (o se pasa del tiempo), la tarjeta dice «✗ verificación» y arriba en el sidebar
  aparece «La verificación falló», con el comando, el código de salida, las últimas líneas y el botón
  **Mandar la salida al agente**: pega en su panel un prompt con el final de la salida, con las API
  keys y tokens tapados por la guardia de secretos. Si el agente ya está trabajando en otra cosa, va
  a su cola; si el agente ya salió y en el panel quedó el shell, no se pega nada (el shell ejecutaría
  cada línea) y te avisa. Con la ventana sin foco llega además un aviso del sistema.
- **Una corrida por repo:** si llega otro fin de turno mientras corre (otro agente en el mismo repo,
  o el mismo que ya terminó otra vez), la anterior se cancela (se mata su grupo de procesos entero) y
  arranca una nueva, porque lo que importa es cómo está el repo ahora. Cada worktree es un repo
  aparte. Cerrar el panel del agente o nictalope también mata la corrida.
- **Nada queda huérfano:** lo que el comando deje corriendo de fondo muere cuando termina (su grupo de
  procesos en macOS y Linux, un Job Object en Windows).
- **Confianza:** es la misma del layout, por el hash del archivo entero. Si el `.nictalope.toml` no
  está confiado, no corre nada: el sidebar muestra «*repo* trae una verificación» con el comando y
  el botón **Confiar y correr** (el diálogo de confiar en el layout también lo muestra). Si el
  archivo cambia, se vuelve a preguntar.
- El comando recibe `NICTALOPE_VERIFY=1` y `NO_COLOR=1` en su entorno, y no tiene entrada estándar.
- Un archivo con solo `[verify]` (sin `[[tab]]`) sirve para verificar, pero no abre ningún layout.
- Se apaga para todos los repos con `[verify] enabled = false` en tu `config.toml`.

## Errores y límites

- Un archivo sin ningún `[[tab]]`, un campo mal escrito (`comand`), un `split` que no es `right` ni
  `down`, un nodo con `command`/`cwd`/`focus` y `panes` a la vez (o con `split`/`sizes` sin `panes`),
  o un `sizes` con cantidad distinta a `panes` o valores `<= 0` son errores: nictalope los muestra en
  la barra de estado y no abre nada. Al abrirlo de nuevo, ya corregido, el aviso se va. (Cada corte
  de `sizes` se acota entre 5 % y 95 %.)
- Un archivo abre como máximo 12 paneles, y uno de más de 256 KiB no se lee.
- Los agentes abiertos desde el layout (`claude`, `codex`, `agy`, `opencode`) reciben el puente de
  nictalope igual que cualquier sesión (estado en el sidebar, aprobaciones, lector, IDE de Claude).
  Los servidores de `mcp.toml` y de los plugins activos se agregan a los agentes como siempre.

## Diferencia con las distribuciones de la ventana

En **⚙ Ajustes › Distribución** (y en ⌘P) hay ocho distribuciones de ventana (`clasico`, `enfoque`,
`compacto`, `derecha`, `destacado`, `columnas`, `mosaico` y `pila`): acomodan el sidebar (`compacto`
lo deja como riel de solo íconos, `[sidebar] style = "rail"`) y la forma de los paneles de una
pestaña, y con `[layout] default` definen cómo nacen las pestañas nuevas de ⌘T (abriendo shells
vacíos). `.nictalope.toml`, en cambio, es propio de cada repositorio: declara
sus pestañas, carpetas, comandos y perfiles exactos, sin verse afectado por `[layout] default`.
