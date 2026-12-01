# Flujos guardados

Un flujo es un comando (o una secuencia de comandos) con parámetros y una descripción, guardado en
un archivo TOML. No tienen atajo propio: aparecen en la barra de búsqueda (⌘P o Ctrl+Espacio;
Ctrl+Shift+P en Linux y Windows) en la categoría **Flujo** (con sus etiquetas como `#git`). Escribe
parte del nombre, de la descripción o de una etiqueta y pulsa Enter.

- Si el flujo tiene parámetros, se abre un cuadro pequeño que te pide cada valor y te muestra el
  comando tal como va a quedar.
- Después se escribe en el panel enfocado. Con `confirm = true` (por defecto) queda escrito sin
  ejecutarse, para que lo revises y pulses Enter tú; con `confirm = false` se ejecuta solo.
- Si el comando final parece traer una clave o un token (`[secrets] warn = true`), la guardia de
  secretos pregunta antes de pegarlo o ejecutarlo.

![El cuadro de parámetros de un flujo](img/workflows.webp)

## Dónde van

| Carpeta | Para qué |
| --- | --- |
| `~/.config/nictalope/workflows/*.toml` | Los tuyos, en todos los proyectos. Está junto a `config.toml`: si usas `NICTALOPE_CONFIG=/otra/config.toml`, la carpeta es `/otra/workflows/`. En Windows, `%APPDATA%\nictalope\workflows\`. |
| `.nictalope/workflows/*.toml` del repo | Los del proyecto, para compartirlos con el equipo. Se buscan en la carpeta del panel y en las de arriba, hasta la raíz del repo. En la barra se marcan con «repo». |

En la barra también están **Abrir la carpeta de flujos** (la crea con un ejemplo la primera vez) y
**Guardar un comando como flujo**. Los archivos se releen solos: no hace falta reiniciar.

## Formato

Un flujo por archivo:

```toml
name = "Nueva rama desde develop"
description = "Trae develop y crea la rama"
command = "git fetch origin && git switch -c {{rama}} origin/develop"
confirm = true            # true: se escribe sin Enter; false: se ejecuta (por defecto true)
tags = ["git"]            # opcional: también se buscan en la barra

[[arguments]]             # opcional: descripción y valor inicial de cada parámetro
name = "rama"
description = "Nombre de la rama"
default = "feat/"
```

| Clave | Qué es |
| --- | --- |
| `name` | Lo que se ve en la barra. Si falta, el nombre del archivo. |
| `description` | Texto de ayuda (también se busca). |
| `command` | El comando. |
| `steps` | En vez de `command` (o además, va primero `command`): una lista de comandos que se unen con ` && `, así que se corta en el primero que falle. |
| `confirm` | `true` (por defecto) o `false`. |
| `tags` | Etiquetas para buscarlo. |
| `[[arguments]]` | `name`, `description` y `default` de un parámetro. Los parámetros que no declares se piden igual, vacíos. |

Varios flujos en un mismo archivo, con `[[workflows]]`:

```toml
[[workflows]]
name = "Tests del paquete"
command = "cargo test -p {{paquete}}"
confirm = false

[[workflows]]
name = "Commit y push"
steps = ["git add -A", "git commit -m \"{{mensaje}}\"", "git push"]
```

## Parámetros

- Se escriben `{{nombre}}` (los espacios dentro de las llaves no importan: `{{ nombre }}`). El mismo
  parámetro puede aparecer varias veces y se pide una sola vez.
- El nombre lleva letras, números, `_` y `-`, y empieza por una letra o `_`. Así las plantillas de Go que
  usan docker o kubectl (`{{.State}}`, `{{json .}}`) quedan como están.
- El valor se pone **tal cual**, sin comillas ni escapes: si puede llevar espacios, pon las comillas
  en la plantilla (`git commit -m "{{mensaje}}"`).

## Guardar un comando como flujo

**Guardar un comando como flujo** (en la barra) abre un cuadro con nombre, descripción y comando.
El comando sale de lo que tengas seleccionado en el panel o, si no hay selección, del último comando
del historial de tu shell (`$HISTFILE`, `~/.zsh_history` o `~/.bash_history`). Ojo: zsh escribe el
historial al cerrarse, salvo que tengas `setopt INC_APPEND_HISTORY` o `SHARE_HISTORY`, así que en un
shell abierto puede salir un comando de otra sesión; edítalo antes de guardar. Reemplaza las partes
variables por `{{parámetros}}` y marca «Guardarlo en el repo» si quieres que quede en
`.nictalope/workflows/` para el equipo. Nunca se pisa un archivo que ya existe.

## Seguridad

Un flujo es un comando de shell: los del repo vienen con el código que clonaste. Por eso
`confirm = true` es el valor por defecto: el comando queda escrito en el panel y lo ejecutas tú.
Un flujo con `confirm = false` se ejecuta apenas lo eliges (o apenas confirmas sus parámetros):
revisa los flujos de un repo ajeno igual que revisarías sus scripts.

> **Para correr algo a una hora fija:** los flujos se lanzan a mano desde ⌘P en el panel enfocado.
> Los activadores programados van aparte, en `[[schedule]]` de `config.toml` (vista **Horario** en
> ⌘P o **⚙ Ajustes › Horario**, y `nictalope schedule list | run <nombre>` en la terminal).
