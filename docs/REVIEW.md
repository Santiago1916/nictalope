# Guía de code review

Todo PR necesita la aprobación de un dueño del código ([CODEOWNERS](../.github/CODEOWNERS)) y el CI en verde. Quien revisa usa esta lista; quien envía puede adelantarse con ella.

## 1. Encaja con el proyecto

- [ ] Respeta los [principios](PRINCIPLES.md): local, sin telemetría, se puede apagar, teclado español.
- [ ] Va a la rama correcta: `develop` para el trabajo normal, `main` solo desde `develop` (release) o `hotfix/*`.
- [ ] Un solo cambio por PR, con título en Conventional Commits.

## 2. Funciona

- [ ] Hace lo que dice el PR, y el autor contó cómo lo probó (agente, tema, layout de teclado).
- [ ] Si cambia la interfaz, trae captura (`NICTALOPE_SCREENSHOT`).
- [ ] Los casos borde: panel que se cierra, agente que termina, config con errores, sin red.

## 3. Seguridad

- [ ] No agrega llamadas de red (o son opt-in y están en SECURITY.md).
- [ ] Lo que viene de la terminal (títulos, OSC, salida de programas) se trata como no confiable.
- [ ] No escribe tokens ni secretos en disco ni en logs; los perfiles solo los ponen en el entorno de sus paneles.
- [ ] No ejecuta comandos armados con texto externo sin confirmación.

## 4. Calidad

- [ ] Tiene tests si toca lógica pura (layout, teclas, transcripts, config, perfiles).
- [ ] Nada bloquea el hilo de la UI: procesos externos y archivos grandes van al monitor o a un hilo aparte.
- [ ] No mantiene el lock del `Term` más de lo necesario.
- [ ] Si toca el render o los buffers, trae medición de memoria antes y después.
- [ ] Opciones nuevas en la plantilla de `src/config.rs`, `docs/CONFIG.md` y CHANGELOG.

## Cómo comentar

- Sé concreto: qué cambiarías y por qué. Un ejemplo de código vale más que un «esto no me gusta».
- Marca con **nit:** lo que es preferencia y no bloquea.
- Aprueba cuando lo que queda son solo *nits*.
