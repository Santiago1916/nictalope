# Principios de nictalope

Son las reglas del proyecto. Una función que rompe alguna no entra, por buena que sea.

1. **Local primero.** Todo funciona sin red. La única llamada permitida es el aviso de versiones, que es opt-out y está documentado en [SECURITY.md](../SECURITY.md). Nada de cuentas, nube ni sincronización obligatoria.
2. **Cero telemetría.** No se mide nada de nadie, ni de forma anónima.
3. **Seguro por defecto.** Lo delicado pide confirmación: pegar varias líneas en un shell, que un programa escriba en el portapapeles, cambiar una cuenta. Leer el portapapeles desde la terminal no se permite nunca.
4. **Hecha para agentes, sin casarse con uno.** Claude Code, Codex, agy, Gemini, opencode y aider son ciudadanos de primera. Lo específico de un agente va detrás de una interfaz común.
5. **Nada se pierde.** Cerrar la ventana no puede costarte una conversación ni un layout.
6. **Liviana.** El heap propio tiene que mantenerse cerca de 20 MB en reposo. Un cambio que agregue más de 10 MB tiene que justificarlo en el PR, midiendo con `footprint`.
7. **Todo se puede apagar.** Animaciones, mascotas, sugerencias y avisos se configuran en `config.toml` y se recargan en caliente.
8. **En cualquier sistema.** macOS (Apple Silicon e Intel), Linux y Windows son de primera: lo que dependa del sistema va en `src/platform.rs` y el CI prueba los cuatro.
9. **Amable con el teclado español.** ⌥ escribe `@ # | [ ]` y las teclas muertas funcionan. Cualquier atajo nuevo tiene que poder teclearse en ese layout.
10. **Amigable.** Lo nuevo se descubre desde la propia app (bienvenida, sugerencias, vista previa), no solo leyendo documentación.
11. **Tus cuentas son tuyas.** Los perfiles inyectan credenciales solo en el entorno de sus paneles; nunca cambian la cuenta global ni guardan tokens en disco.
