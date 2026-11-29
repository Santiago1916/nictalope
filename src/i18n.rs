//! Textos de la interfaz en español, inglés y portugués.
//! `t("clave")` devuelve el texto en el idioma activo y `tf("clave", &[("n", "3")])` reemplaza `{n}`.
//! Para sumar un idioma: una columna más en `MESSAGES` y una variante en `Lang` (el test exige que no falte ninguno).

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Es,
    En,
    Pt,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::Es, Lang::En, Lang::Pt];

    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "es",
            Lang::En => "en",
            Lang::Pt => "pt",
        }
    }

    /// Nombre del idioma en su propio idioma (para el selector).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Es => "Español",
            Lang::En => "English",
            Lang::Pt => "Português",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        let c = code.trim().to_lowercase();
        let c = c.split(['-', '_', '.']).next().unwrap_or("");
        match c {
            "es" => Some(Lang::Es),
            "en" => Some(Lang::En),
            "pt" => Some(Lang::Pt),
            _ => None,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::Pt,
        _ => Lang::Es,
    }
}

/// `"auto"` usa el idioma del sistema; si no es uno de los soportados, inglés.
pub fn resolve(setting: &str) -> Lang {
    if setting != "auto"
        && !setting.is_empty()
        && let Some(l) = Lang::from_code(setting)
    {
        return l;
    }
    sys_locale::get_locale().as_deref().and_then(Lang::from_code).unwrap_or(Lang::En)
}

fn table() -> &'static HashMap<&'static str, [&'static str; 3]> {
    static T: OnceLock<HashMap<&'static str, [&'static str; 3]>> = OnceLock::new();
    T.get_or_init(|| MESSAGES.iter().map(|(k, es, en, pt)| (*k, [*es, *en, *pt])).collect())
}

/// Texto en el idioma activo. Una clave desconocida se devuelve tal cual (se nota enseguida).
pub fn t(key: &'static str) -> &'static str {
    table().get(key).map(|v| v[current() as usize]).unwrap_or(key)
}

/// Como `t`, reemplazando `{nombre}` por cada valor.
pub fn tf(key: &'static str, args: &[(&str, &str)]) -> String {
    let mut s = t(key).to_string();
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

#[rustfmt::skip]
const MESSAGES: &[(&str, &str, &str, &str)] = &[
    // clave, español, English, português
    ("side.new", "＋  Nueva sesión", "＋  New session", "＋  Nova sessão"),
    ("side.search", "Buscar agentes", "Search agents", "Buscar agentes"),
    ("filter.all", "Todos {n}", "All {n}", "Todos {n}"),
    ("filter.waiting", "Esperando {n}", "Waiting {n}", "Aguardando {n}"),
    ("filter.working", "Trabajando {n}", "Working {n}", "Trabalhando {n}"),
    ("status.working", "Trabajando", "Working", "Trabalhando"),
    ("status.done", "Listo", "Done", "Pronto"),
    ("status.waiting", "Esperando", "Waiting", "Aguardando"),
    ("status.idle", "inactivo", "idle", "ocioso"),
    ("status.context", "contexto {n} ·", "context {n} ·", "contexto {n} ·"),
    ("footer.pet", "mascota", "pet", "mascote"),
    ("cauce.decide", "por decidir {n}", "to decide {n}", "para decidir {n}"),
    ("cauce.inbox", "inbox {n}", "inbox {n}", "inbox {n}"),
    ("cauce.due", "vencidas {n}", "overdue {n}", "vencidas {n}"),
    ("cauce.at", "cauce en {p}", "cauce at {p}", "cauce em {p}"),
    ("cauce.none", "Ningún agente tiene una tarea tomada.", "No agent has claimed a task.", "Nenhum agente pegou uma tarefa."),
    ("cauce.queue", "En cola (tomar para {runner}):", "Queued (claim for {runner}):", "Na fila (pegar para {runner}):"),
    ("cauce.queued", "{n} en cola", "{n} queued", "{n} na fila"),
    ("cauce.queue_empty", "No hay tareas en cola.", "No queued tasks.", "Nenhuma tarefa na fila."),
    ("cauce.claim", "Tomar", "Claim", "Pegar"),
    ("cauce.release", "Soltar", "Release", "Soltar"),
    ("cauce.worktree", "Abrir worktree", "Open worktree", "Abrir worktree"),
    ("cauce.claim_title", "¿Tomar {task} para {runner}?", "Claim {task} for {runner}?", "Pegar {task} para {runner}?"),
    ("cauce.claim_body", "cauce la marca como tomada por {runner} y le crea su plan de trabajo; ningún otro runner la va a tomar.", "cauce marks it as claimed by {runner} and creates its work plan; no other runner will take it.", "o cauce a marca como pega por {runner} e cria o plano de trabalho; nenhum outro runner vai pegá-la."),
    ("cauce.release_title", "¿Soltar {task}?", "Release {task}?", "Soltar {task}?"),
    ("cauce.release_body", "La tarea vuelve a la cola y {runner} deja de tenerla. Lo que ya hizo en su rama no se borra.", "The task goes back to the queue and {runner} no longer has it. What it already did on its branch is kept.", "A tarefa volta para a fila e {runner} deixa de tê-la. O que já fez na branch não é apagado."),
    ("cauce.worktree_title", "¿Abrir el worktree de {task}?", "Open the worktree for {task}?", "Abrir o worktree de {task}?"),
    ("cauce.worktree_body", "cauce crea (o reutiliza) una carpeta con la rama task/{task} al lado del repo, y se abre en una pestaña nueva. Runner: {runner}.", "cauce creates (or reuses) a folder with the task/{task} branch next to the repo, and it opens in a new tab. Runner: {runner}.", "o cauce cria (ou reutiliza) uma pasta com a branch task/{task} ao lado do repositório, e ela abre numa aba nova. Runner: {runner}."),
    ("cauce.worktree_done", "Worktree de {task} abierto", "Worktree for {task} opened", "Worktree de {task} aberto"),
    ("cauce.done", "Listo: {task}", "Done: {task}", "Pronto: {task}"),
    ("cauce.failed", "cauce no pudo: {e}", "cauce couldn't: {e}", "o cauce não conseguiu: {e}"),
    ("cauce.claims", "Tareas tomadas:", "Claimed tasks:", "Tarefas em andamento:"),
    ("cauce.onboard", "Conocer el proyecto y escribir la primera épica", "Learn the project and write the first epic", "Conhecer o projeto e escrever o primeiro épico"),
    ("cauce.flow", "Evaluar una intención y proponer su épica", "Assess an intent and propose its epic", "Avaliar uma intenção e propor seu épico"),
    ("cauce.autobuild", "Ejecutar una tarea ya promovida", "Run a promoted task", "Executar uma tarefa já promovida"),
    ("menu.split_view", "Ver en vista dividida", "View side by side", "Ver lado a lado"),
    ("menu.beside", "Ver junto a la pestaña actual", "View next to the current tab", "Ver junto à aba atual"),
    ("menu.right", "a la derecha", "to the right", "à direita"),
    ("menu.left", "a la izquierda", "to the left", "à esquerda"),
    ("menu.down", "abajo", "below", "abaixo"),
    ("menu.up", "arriba", "above", "acima"),
    ("menu.to_new_tab", "Mover a pestaña nueva", "Move to a new tab", "Mover para nova aba"),
    ("menu.pane_to_tab", "Mover panel enfocado a pestaña nueva", "Move focused pane to a new tab", "Mover painel focado para nova aba"),
    ("menu.close_tab", "Cerrar pestaña", "Close tab", "Fechar aba"),
    ("drop.hint", "Soltar para ver en vista dividida", "Drop to view side by side", "Solte para ver lado a lado"),
    ("toast.restored", "Retomadas {n} conversaciones", "Resumed {n} conversations", "{n} conversas retomadas"),
    ("toast.theme", "Tema: {name}", "Theme: {name}", "Tema: {name}"),
    ("toast.lang", "Idioma: {name}", "Language: {name}", "Idioma: {name}"),
    ("toast.split_tabs", "Pestañas en vista dividida", "Tabs side by side", "Abas lado a lado"),
    ("toast.split_session", "Sesión en vista dividida", "Session side by side", "Sessão lado a lado"),
    ("toast.clip_wrote", "Un programa copió texto a tu portapapeles", "A program copied text to your clipboard", "Um programa copiou texto para sua área de transferência"),
    ("toast.clip_blocked", "Bloqueado: un programa intentó escribir en tu portapapeles", "Blocked: a program tried to write to your clipboard", "Bloqueado: um programa tentou escrever na sua área de transferência"),
    ("toast.update", "Nueva versión de nictalope: {v}", "New nictalope version: {v}", "Nova versão do nictalope: {v}"),
    ("toast.pet_arrived", "Llegó {p}", "{p} is here", "{p} chegou"),
    ("toast.copied_path", "Ruta copiada", "Path copied", "Caminho copiado"),
    ("error.shell", "no se pudo abrir el shell: {e}", "could not start the shell: {e}", "não foi possível abrir o shell: {e}"),
    ("pet.calm", "Todo tranquilo por aquí", "All quiet here", "Tudo tranquilo por aqui"),
    ("pet.working", "{n} trabajando", "{n} working", "{n} trabalhando"),
    ("pet.done", "{n} listas", "{n} done", "{n} prontas"),
    ("pet.waiting", "{n} esperándote", "{n} waiting for you", "{n} esperando você"),
    ("pet.tokens", "{n} tokens", "{n} tokens", "{n} tokens"),
    ("notify.done", "{agent} terminó", "{agent} finished", "{agent} terminou"),
    ("tip.next", "Otra ›", "Next ›", "Outra ›"),
    ("paste.title", "¿Pegar {n} líneas en el shell?", "Paste {n} lines into the shell?", "Colar {n} linhas no shell?"),
    ("paste.body", "Cada línea se ejecuta apenas se pega.", "Each line runs as soon as it is pasted.", "Cada linha é executada assim que é colada."),
    ("paste.risky", "Ojo: trae comandos delicados (sudo, rm -rf, curl | sh...). Revísalo antes.", "Careful: it has risky commands (sudo, rm -rf, curl | sh...). Review it first.", "Atenção: há comandos delicados (sudo, rm -rf, curl | sh...). Revise antes."),
    ("paste.more", "… y {n} más", "… and {n} more", "… e mais {n}"),
    ("paste.ok", "Pegar", "Paste", "Colar"),
    ("common.cancel", "Cancelar", "Cancel", "Cancelar"),
    ("update.available", "⬆ nictalope {v} disponible", "⬆ nictalope {v} available", "⬆ nictalope {v} disponível"),
    ("update.current", "Tienes la {v}.", "You have {v}.", "Você tem a {v}."),
    ("update.how", "Cómo actualizar", "How to update", "Como atualizar"),
    ("update.notes", "Novedades", "What's new", "Novidades"),
    ("update.skip", "Omitir", "Skip", "Pular"),
    ("update.copied", "Comando copiado: pégalo en una pestaña para actualizar", "Command copied: paste it in a tab to update", "Comando copiado: cole em uma aba para atualizar"),
    ("welcome.title", "Bienvenido a nictalope", "Welcome to nictalope", "Bem-vindo ao nictalope"),
    ("welcome.subtitle", "La terminal que ve en la oscuridad, hecha para trabajar con agentes.", "The terminal that sees in the dark, built for working with agents.", "O terminal que enxerga no escuro, feito para trabalhar com agentes."),
    ("welcome.f1.title", "Sesiones de agentes", "Agent sessions", "Sessões de agentes"),
    ("welcome.f1.body", "El sidebar muestra cada agente con su estado: trabajando, esperándote o listo.", "The sidebar shows every agent and its state: working, waiting for you or done.", "A barra lateral mostra cada agente e seu estado: trabalhando, esperando você ou pronto."),
    ("welcome.f2.title", "Nada se pierde", "Nothing gets lost", "Nada se perde"),
    ("welcome.f2.body", "Al cerrar, tus conversaciones de Claude se retoman solas al volver.", "When you close it, your Claude conversations resume on their own when you come back.", "Ao fechar, suas conversas do Claude voltam sozinhas quando você reabre."),
    ("welcome.f3.title", "Busca todo con Ctrl+Espacio", "Find anything with Ctrl+Space", "Encontre tudo com Ctrl+Espaço"),
    ("welcome.f3.body", "Acciones, sesiones, archivos, temas y mascotas desde una sola barra.", "Actions, sessions, files, themes and pets from a single bar.", "Ações, sessões, arquivos, temas e mascotes em uma só barra."),
    ("welcome.lang", "Idioma", "Language", "Idioma"),
    ("welcome.theme", "Elige tu tema (pasa el mouse para verlo)", "Pick your theme (hover to preview)", "Escolha seu tema (passe o mouse para ver)"),
    ("welcome.pet", "Y tu compañero", "And your companion", "E seu companheiro"),
    ("welcome.claude", "Abrir Claude Code", "Open Claude Code", "Abrir Claude Code"),
    ("welcome.start", "Empezar", "Get started", "Começar"),
    // Barra de búsqueda
    ("palette.hint", "Buscar acciones, sesiones, archivos, temas…", "Search actions, sessions, files, themes…", "Buscar ações, sessões, arquivos, temas…"),
    ("palette.keys", "↑↓ elegir · ⏎ abrir · esc cerrar   > acciones   @ sesiones   / archivos   # temas", "↑↓ select · ⏎ open · esc close   > actions   @ sessions   / files   # themes", "↑↓ escolher · ⏎ abrir · esc fechar   > ações   @ sessões   / arquivos   # temas"),
    ("palette.empty", "Sin resultados", "No results", "Nenhum resultado"),
    ("palette.file_hint", "⏎ pega la ruta en el terminal · ⌘⏎ abre el archivo", "⏎ pastes the path into the terminal · ⌘⏎ opens the file", "⏎ cola o caminho no terminal · ⌘⏎ abre o arquivo"),
    ("cat.action", "Acción", "Action", "Ação"),
    ("cat.session", "Sesión", "Session", "Sessão"),
    ("cat.file", "Archivo", "File", "Arquivo"),
    ("cat.theme", "Tema", "Theme", "Tema"),
    ("cat.pet", "Mascota", "Pet", "Mascote"),
    ("cat.lang", "Idioma", "Language", "Idioma"),
    ("cat.launch", "Nueva sesión", "New session", "Nova sessão"),
    ("cat.cauce", "cauce", "cauce", "cauce"),
    ("act.new_tab", "Nueva pestaña", "New tab", "Nova aba"),
    ("act.new_claude", "Nueva pestaña con Claude Code", "New tab with Claude Code", "Nova aba com Claude Code"),
    ("act.split_right", "Dividir a la derecha", "Split right", "Dividir à direita"),
    ("act.split_down", "Dividir abajo", "Split down", "Dividir abaixo"),
    ("act.close_pane", "Cerrar panel", "Close pane", "Fechar painel"),
    ("act.toggle_sidebar", "Mostrar u ocultar el sidebar", "Show or hide the sidebar", "Mostrar ou ocultar a barra lateral"),
    ("act.next_theme", "Siguiente tema", "Next theme", "Próximo tema"),
    ("act.font_bigger", "Letra más grande", "Bigger font", "Fonte maior"),
    ("act.font_smaller", "Letra más chica", "Smaller font", "Fonte menor"),
    ("act.font_reset", "Tamaño de letra normal", "Reset font size", "Tamanho de fonte padrão"),
    ("act.clear", "Limpiar pantalla e historial", "Clear screen and history", "Limpar tela e histórico"),
    ("act.open_config", "Abrir la configuración", "Open settings", "Abrir configurações"),
    ("act.show_welcome", "Ver la bienvenida otra vez", "Show the welcome screen again", "Ver a tela de boas-vindas de novo"),
    ("act.pet_off", "Sin mascota", "No pet", "Sem mascote"),
    // MCP y secretos
    ("cat.mcp", "MCP", "MCP", "MCP"),
    ("cat.secret", "Secreto", "Secret", "Segredo"),
    ("act.new_secret", "Guardar un secreto", "Save a secret", "Salvar um segredo"),
    ("act.open_mcp", "Abrir mcp.toml (servidores MCP compartidos)", "Open mcp.toml (shared MCP servers)", "Abrir mcp.toml (servidores MCP compartilhados)"),
    ("act.agy_sync", "Sincronizar MCP con agy", "Sync MCP with agy", "Sincronizar MCP com o agy"),
    ("act.search", "Buscar en la terminal", "Search the terminal", "Buscar no terminal"),
    ("act.quick_select", "Selección rápida: copiar links, rutas y hashes", "Quick select: copy links, paths and hashes", "Seleção rápida: copiar links, caminhos e hashes"),
    ("act.review", "Revisar los cambios del agente y comentarle", "Review the agent's changes and comment", "Revisar as mudanças do agente e comentar"),
    ("menu.review", "Revisar cambios", "Review changes", "Revisar mudanças"),
    ("review.title", "Cambios de {agent}", "Changes by {agent}", "Mudanças de {agent}"),
    ("review.since", "desde {base}", "since {base}", "desde {base}"),
    ("review.since_hint", "Comparado con el commit que había cuando arrancó la sesión", "Compared with the commit there was when the session started", "Comparado com o commit que havia quando a sessão começou"),
    ("review.only_agent", "Solo los de este agente", "Only this agent's", "Só os deste agente"),
    ("review.reload", "Volver a leer", "Reload", "Recarregar"),
    ("review.close", "Cerrar (Esc)", "Close (Esc)", "Fechar (Esc)"),
    ("review.empty", "No hay cambios desde que arrancó la sesión", "No changes since the session started", "Nenhuma mudança desde que a sessão começou"),
    ("review.no_repo", "Esta carpeta no está en un repo git", "This folder is not in a git repo", "Esta pasta não está em um repositório git"),
    ("review.error", "No pude leer el diff: {e}", "Couldn't read the diff: {e}", "Não consegui ler o diff: {e}"),
    ("review.binary", "Archivo binario", "Binary file", "Arquivo binário"),
    ("review.truncated", "El diff es muy largo: se muestra el comienzo", "The diff is very long: showing the beginning", "O diff é muito longo: mostrando o começo"),
    ("review.renamed", "antes: {from}", "was: {from}", "antes: {from}"),
    ("review.hint", "Clic en una línea para comentarla · doble clic la abre en el editor", "Click a line to comment · double-click opens it in the editor", "Clique numa linha para comentar · clique duplo abre no editor"),
    ("review.comment_hint", "Qué debería cambiar aquí…", "What should change here…", "O que deveria mudar aqui…"),
    ("review.add", "Comentar (⌘⏎)", "Comment (⌘⏎)", "Comentar (⌘⏎)"),
    ("review.cancel", "Cancelar", "Cancel", "Cancelar"),
    ("review.count", "{n} comentarios", "{n} comments", "{n} comentários"),
    ("review.copy", "Copiar", "Copy", "Copiar"),
    ("review.send", "Enviar al agente", "Send to the agent", "Enviar ao agente"),
    ("review.sent", "Comentarios enviados a {agent}", "Comments sent to {agent}", "Comentários enviados para {agent}"),
    ("review.copied", "Comentarios copiados", "Comments copied", "Comentários copiados"),
    ("review.intro", "Revisé tus cambios. Atiende estos comentarios (archivo:línea):", "I reviewed your changes. Please address these comments (file:line):", "Revisei suas mudanças. Atenda estes comentários (arquivo:linha):"),
    ("review.removed", "{file}, línea {line} (la que borraste)", "{file}, line {line} (the one you removed)", "{file}, linha {line} (a que você apagou)"),
    ("act.compose", "Escribir un prompt largo (@archivos, biblioteca, historial)", "Write a long prompt (@files, library, history)", "Escrever um prompt longo (@arquivos, biblioteca, histórico)"),
    ("compose.title", "Prompt para {agent}", "Prompt for {agent}", "Prompt para {agent}"),
    ("compose.hint", "Escribe tu prompt. @ menciona un archivo; ⌘⏎ lo envía.", "Write your prompt. @ mentions a file; ⌘⏎ sends it.", "Escreva seu prompt. @ menciona um arquivo; ⌘⏎ envia."),
    ("compose.keys", "@ archivos · ↑↓ Tab eligen · ⌘⏎ envía · Esc guarda el borrador", "@ files · ↑↓ Tab pick · ⌘⏎ sends · Esc keeps the draft", "@ arquivos · ↑↓ Tab escolhem · ⌘⏎ envia · Esc guarda o rascunho"),
    ("compose.send", "Enviar ⌘⏎", "Send ⌘⏎", "Enviar ⌘⏎"),
    ("compose.sent", "Prompt enviado a {agent}", "Prompt sent to {agent}", "Prompt enviado para {agent}"),
    ("compose.close", "Cerrar (Esc): el borrador se guarda", "Close (Esc): the draft is kept", "Fechar (Esc): o rascunho fica guardado"),
    ("compose.history", "Historial ▾", "History ▾", "Histórico ▾"),
    ("compose.history_empty", "Todavía no mandaste prompts desde aquí", "You haven't sent prompts from here yet", "Você ainda não enviou prompts daqui"),
    ("compose.library", "Biblioteca ▾", "Library ▾", "Biblioteca ▾"),
    ("compose.library_empty", "Vacía: guarda un prompt con «Guardar» o crea .md en la carpeta", "Empty: save a prompt with «Save» or add .md files to the folder", "Vazia: salve um prompt com «Salvar» ou crie .md na pasta"),
    ("compose.mine", "Tus prompts", "Your prompts", "Seus prompts"),
    ("compose.project_cmds", "Comandos del proyecto", "Project commands", "Comandos do projeto"),
    ("compose.user_cmds", "Tus comandos de Claude", "Your Claude commands", "Seus comandos do Claude"),
    ("compose.open_dir", "Abrir la carpeta de prompts", "Open the prompts folder", "Abrir a pasta de prompts"),
    ("compose.no_files", "Ningún archivo coincide", "No file matches", "Nenhum arquivo corresponde"),
    ("compose.save_btn", "Guardar en la biblioteca", "Save to library", "Salvar na biblioteca"),
    ("compose.save_name", "Nombre del prompt", "Prompt name", "Nome do prompt"),
    ("compose.save", "Guardar", "Save", "Salvar"),
    ("compose.saved", "Guardado en tu biblioteca", "Saved to your library", "Salvo na sua biblioteca"),
    ("tip.compose.title", "Prompts largos sin pelear con la TUI", "Long prompts without fighting the TUI", "Prompts longos sem brigar com a TUI"),
    ("tip.compose.body", "⌘⇧E abre un editor: @ menciona archivos, la biblioteca guarda tus prompts y tus /comandos, y ⌘⏎ lo envía.", "⌘⇧E opens an editor: @ mentions files, the library keeps your prompts and /commands, and ⌘⏎ sends it.", "⌘⇧E abre um editor: @ menciona arquivos, a biblioteca guarda seus prompts e /comandos, e ⌘⏎ envia."),
    ("tip.compose.button", "Escribir", "Write", "Escrever"),
    ("act.reader", "Leer las respuestas del agente en markdown", "Read the agent's answers as markdown", "Ler as respostas do agente em markdown"),
    ("act.send_to_claude", "Mandarle a Claude la selección o la línea de la revisión", "Send Claude the selection or the review line", "Mandar ao Claude a seleção ou a linha da revisão"),
    // nictalope como IDE de Claude Code.
    ("ide.title", "{agent} propone cambiar", "{agent} proposes changing", "{agent} propõe mudar"),
    ("ide.title_new", "{agent} propone crear", "{agent} proposes creating", "{agent} propõe criar"),
    ("ide.queue", "{n} en cola en este panel", "{n} queued in this pane", "{n} na fila neste painel"),
    ("ide.waiting", "esperando hace {s} s", "waiting for {s} s", "esperando há {s} s"),
    ("ide.hide", "Esconder sin decidir (queda en el sidebar)", "Hide without deciding (stays in the sidebar)", "Esconder sem decidir (fica na barra lateral)"),
    ("ide.hint", "⌘⏎ aceptar · ⌘⌫ rechazar · Esc esconder · también puedes responder en el terminal de Claude", "⌘⏎ accept · ⌘⌫ reject · Esc hide · you can also answer in Claude's terminal", "⌘⏎ aceitar · ⌘⌫ rejeitar · Esc esconder · também dá para responder no terminal do Claude"),
    ("ide.accept", "Aceptar", "Accept", "Aceitar"),
    ("ide.reject", "Rechazar", "Reject", "Rejeitar"),
    ("ide.same", "La propuesta no cambia el contenido del archivo.", "The proposal does not change the file's contents.", "A proposta não muda o conteúdo do arquivo."),
    ("ide.card", "Ediciones por revisar ({n})", "Edits to review ({n})", "Edições para revisar ({n})"),
    ("ide.card_open", "Ver el diff", "Show the diff", "Ver o diff"),
    ("ide.pending_sub", "edición por revisar", "edit to review", "edição para revisar"),
    ("ide.toast", "{agent} propone cambiar {file}", "{agent} proposes changing {file}", "{agent} propõe mudar {file}"),
    ("ide.notify", "{agent} espera que revises {file}", "{agent} is waiting for you to review {file}", "{agent} espera que você revise {file}"),
    ("ide.accepted", "Aceptado: {file}", "Accepted: {file}", "Aceito: {file}"),
    ("ide.rejected", "Rechazado: {file}", "Rejected: {file}", "Rejeitado: {file}"),
    ("ide.no_selection", "Selecciona texto en el terminal primero", "Select some text in the terminal first", "Selecione um texto no terminal primeiro"),
    ("ide.no_claude", "No hay un Claude conectado a nictalope", "No Claude is connected to nictalope", "Não há um Claude conectado ao nictalope"),
    ("ide.sent_selection", "{n} líneas a la vista de {agent}", "{n} lines shown to {agent}", "{n} linhas à vista de {agent}"),
    ("ide.sent_mention", "@{at} en el prompt de {agent}", "@{at} in {agent}'s prompt", "@{at} no prompt de {agent}"),
    ("ide.mention", "@ a Claude", "@ to Claude", "@ ao Claude"),
    ("ide.mention_hint", "Pone esta línea como @archivo#L en el prompt de Claude (⌘⌥K)", "Puts this line as @file#L in Claude's prompt (⌘⌥K)", "Põe esta linha como @arquivo#L no prompt do Claude (⌘⌥K)"),
    ("menu.reader", "Leer respuestas", "Read answers", "Ler respostas"),
    ("reader.title", "Respuestas de {agent}", "Answers from {agent}", "Respostas de {agent}"),
    ("reader.prev", "Anterior (←)", "Previous (←)", "Anterior (←)"),
    ("reader.next", "Siguiente (→)", "Next (→)", "Próxima (→)"),
    ("reader.copy", "Copiar todo", "Copy all", "Copiar tudo"),
    ("reader.copied", "Respuesta copiada en markdown", "Answer copied as markdown", "Resposta copiada em markdown"),
    ("reader.you", "Tú", "You", "Você"),
    ("reader.empty", "Este panel todavía no tiene respuestas de Claude para leer", "This pane has no Claude answers to read yet", "Este painel ainda não tem respostas do Claude para ler"),
    ("tip.reader.title", "Lee la respuesta con calma", "Read the answer calmly", "Leia a resposta com calma"),
    ("tip.reader.body", "⌘⇧M muestra las respuestas de Claude en markdown, con un botón para copiar cada bloque de código entero. ← y → pasan de una a otra.", "⌘⇧M shows Claude's answers as markdown, with a button to copy each whole code block. ← and → move between them.", "⌘⇧M mostra as respostas do Claude em markdown, com um botão para copiar cada bloco de código inteiro. ← e → passam de uma para outra."),
    ("tip.reader.button", "Leer", "Read", "Ler"),
    ("search.hint", "Buscar en el historial…", "Search the history…", "Buscar no histórico…"),
    ("search.none", "Sin resultados", "No results", "Sem resultados"),
    ("search.help", "Enter: más arriba · ⇧Enter: más abajo · Esc: cerrar", "Enter: older · ⇧Enter: newer · Esc: close", "Enter: mais acima · ⇧Enter: mais abaixo · Esc: fechar"),
    ("search.older", "Anterior (Enter)", "Older (Enter)", "Anterior (Enter)"),
    ("search.newer", "Siguiente (⇧Enter)", "Newer (⇧Enter)", "Próximo (⇧Enter)"),
    ("hints.none", "No hay links, rutas ni hashes en pantalla", "No links, paths or hashes on screen", "Não há links, caminhos nem hashes na tela"),
    ("hints.help", "Escribe la etiqueta: copia · en mayúscula: pega · Esc: salir", "Type the label: copy · uppercase: paste · Esc: exit", "Digite a etiqueta: copia · em maiúscula: cola · Esc: sair"),
    ("hints.copied", "Copiado: {t}", "Copied: {t}", "Copiado: {t}"),
    ("drop.files", "Suelta para pegar la ruta en el prompt", "Drop to paste the path into the prompt", "Solte para colar o caminho no prompt"),
    ("link.missing", "No existe: {p}", "Not found: {p}", "Não existe: {p}"),
    ("link.hover", "⌘ + clic para abrir", "⌘ + click to open", "⌘ + clique para abrir"),
    ("act.record", "Grabar este panel", "Record this pane", "Gravar este painel"),
    ("act.record_stop", "Detener grabación", "Stop recording", "Parar gravação"),
    ("act.share", "Compartir esta sesión", "Share this session", "Compartilhar esta sessão"),
    ("rec.active", "Grabando este panel (⌘⇧O para detener)", "Recording this pane (⌘⇧O to stop)", "Gravando este painel (⌘⇧O para parar)"),
    ("rec.started", "Grabando en {path}", "Recording to {path}", "Gravando em {path}"),
    ("rec.saved", "Grabación guardada en {path}", "Recording saved to {path}", "Gravação salva em {path}"),
    ("rec.error", "No se pudo grabar: {e}", "Could not record: {e}", "Não foi possível gravar: {e}"),
    ("share.no_agent", "Este panel no tiene una sesión de agente para compartir", "This pane has no agent session to share", "Este painel não tem uma sessão de agente para compartilhar"),
    ("share.saved", "Tarjeta guardada en {path}", "Card saved to {path}", "Cartão salvo em {path}"),
    ("share.saved_copied", "Tarjeta guardada en {path} y copiada al portapapeles", "Card saved to {path} and copied to the clipboard", "Cartão salvo em {path} e copiado para a área de transferência"),
    ("share.error", "No se pudo guardar la tarjeta: {e}", "Could not save the card: {e}", "Não foi possível salvar o cartão: {e}"),
    ("share.duration", "Duración", "Duration", "Duração"),
    ("share.tokens", "Tokens", "Tokens", "Tokens"),
    ("share.cost", "Costo", "Cost", "Custo"),
    ("share.files", "Archivos", "Files", "Arquivos"),
    ("share.files_title", "Archivos tocados", "Files touched", "Arquivos alterados"),
    ("share.no_files", "Sin archivos editados", "No files edited", "Nenhum arquivo editado"),
    ("share.more", "+{n} más", "+{n} more", "+{n} a mais"),
    ("secret.use", "⏎ copia «secret:{name}» · ⌘⏎ borra", "⏎ copies «secret:{name}» · ⌘⏎ deletes", "⏎ copia «secret:{name}» · ⌘⏎ apaga"),
    ("secret.title", "Guardar un secreto", "Save a secret", "Salvar um segredo"),
    ("secret.body", "Se guarda cifrado en el llavero del sistema. En mcp.toml o en un perfil úsalo como secret:nombre: llega solo al panel que lo necesita.", "It is stored encrypted in the system keychain. Use it as secret:name in mcp.toml or a profile: it only reaches the pane that needs it.", "Fica salvo criptografado no chaveiro do sistema. Use como secret:nome no mcp.toml ou num perfil: só chega ao painel que precisa."),
    ("secret.warn", "Un agente puede leer las variables de su entorno, y lo que lee viaja al servidor de su modelo. Prefiere tokens con permisos acotados y revocables.", "An agent can read its environment, and what it reads goes to its model's server. Prefer scoped, revocable tokens.", "Um agente pode ler as variáveis do seu ambiente, e o que lê vai para o servidor do modelo. Prefira tokens com permissões limitadas e revogáveis."),
    ("secret.name", "Nombre (minúsculas, números, - y _)", "Name (lowercase, digits, - and _)", "Nome (minúsculas, números, - e _)"),
    ("secret.value", "Valor", "Value", "Valor"),
    ("secret.note", "Nota (opcional)", "Note (optional)", "Nota (opcional)"),
    ("secret.save", "Guardar", "Save", "Salvar"),
    ("secret.saved", "Secreto «{name}» guardado. Úsalo como secret:{name}", "Secret «{name}» saved. Use it as secret:{name}", "Segredo «{name}» salvo. Use como secret:{name}"),
    ("secret.copied", "Copiado: secret:{name}", "Copied: secret:{name}", "Copiado: secret:{name}"),
    ("secret.error", "No se pudo guardar: {e}", "Could not save: {e}", "Não foi possível salvar: {e}"),
    ("secret.missing", "Faltan secretos en la bóveda: {names}", "Missing secrets in the vault: {names}", "Faltam segredos no cofre: {names}"),
    ("secret.delete_title", "¿Borrar el secreto «{name}»?", "Delete the secret «{name}»?", "Apagar o segredo «{name}»?"),
    ("secret.delete_body", "Se borra del llavero del sistema y no se puede recuperar.", "It is removed from the system keychain and cannot be recovered.", "É removido do chaveiro do sistema e não pode ser recuperado."),
    ("common.delete", "Borrar", "Delete", "Apagar"),
    ("agy.title", "¿Sincronizar {n} servidores MCP con agy?", "Sync {n} MCP servers with agy?", "Sincronizar {n} servidores MCP com o agy?"),
    ("agy.body", "agy no recibe MCP por sesión, así que se agregan a su configuración global con «agy mcp add»: {names}. agy guarda los valores (incluidos los secretos) en su archivo de config en texto plano.", "agy has no per-session MCP, so they are added to its global config with «agy mcp add»: {names}. agy stores the values (secrets included) in plain text in its config file.", "O agy não recebe MCP por sessão, então eles são adicionados à config global com «agy mcp add»: {names}. O agy guarda os valores (inclusive segredos) em texto simples no arquivo de config."),
    ("agy.ok", "Sincronizar", "Sync", "Sincronizar"),
    ("agy.done", "agy: {n} servidores MCP sincronizados", "agy: {n} MCP servers synced", "agy: {n} servidores MCP sincronizados"),
    ("agy.none", "No hay servidores MCP para agy en mcp.toml", "No MCP servers for agy in mcp.toml", "Não há servidores MCP para o agy no mcp.toml"),
    ("agy.failed", "agy no pudo agregar: {names}", "agy could not add: {names}", "o agy não conseguiu adicionar: {names}"),
    ("status.mcp", "⚡ MCP {n}", "⚡ MCP {n}", "⚡ MCP {n}"),
    // Puente con Claude: aprobaciones, cuotas, tareas, segundo plano
    ("approvals.title", "Te necesitan · {n}", "Needs you · {n}", "Precisam de você · {n}"),
    ("approvals.allow", "Permitir", "Allow", "Permitir"),
    ("approvals.session", "En la sesión", "For session", "Na sessão"),
    ("approvals.deny", "Denegar", "Deny", "Negar"),
    ("approvals.denied_msg", "Denegado desde nictalope.", "Denied from nictalope.", "Negado pelo nictalope."),
    ("approvals.notify", "{agent} pide permiso: {tool}", "{agent} asks for permission: {tool}", "{agent} pede permissão: {tool}"),
    ("status.permission", "Pide permiso", "Needs permission", "Pede permissão"),
    ("status.tasks", "tareas {done}/{all}", "tasks {done}/{all}", "tarefas {done}/{all}"),
    ("status.subagents", "subagentes {n}", "subagents {n}", "subagentes {n}"),
    ("status.compacting", "compactando…", "compacting…", "compactando…"),
    ("quota.five", "5 h {p}%", "5h {p}%", "5 h {p}%"),
    ("quota.seven", "7 días {p}%", "7d {p}%", "7 dias {p}%"),
    ("quota.resets", "se reinicia en {t}", "resets in {t}", "reinicia em {t}"),
    ("quota.warn", "Llevas el {p}% de tu cuota de {w}. Se reinicia en {t}.", "You have used {p}% of your {w} quota. It resets in {t}.", "Você usou {p}% da sua cota de {w}. Reinicia em {t}."),
    ("quota.window5", "5 horas", "5 hours", "5 horas"),
    ("quota.window7", "7 días", "7 days", "7 dias"),
    ("clash.toast", "Ojo: {a} y {b} están editando {file}", "Heads up: {a} and {b} are both editing {file}", "Atenção: {a} e {b} estão editando {file}"),
    ("bg.title", "En segundo plano", "In the background", "Em segundo plano"),
    ("bg.attach", "Abrir", "Open", "Abrir"),
    // Sugerencias
    ("tip.pet.title", "Adopta otra mascota", "Adopt another pet", "Adote outro mascote"),
    ("tip.pet.body", "El gato también reacciona a tus agentes: camina cuando trabajan y celebra cuando terminan.", "The cat reacts to your agents too: it walks while they work and celebrates when they finish.", "O gato também reage aos seus agentes: anda enquanto trabalham e comemora quando terminam."),
    ("tip.pet.button", "Traer al gato", "Bring the cat", "Trazer o gato"),
    ("tip.theme.title", "Temas en vivo", "Live themes", "Temas ao vivo"),
    ("tip.theme.body", "Pasa el mouse por los temas del selector para verlos antes de elegir. ⌘⌥T salta al siguiente.", "Hover the themes in the picker to preview them. ⌘⌥T jumps to the next one.", "Passe o mouse pelos temas para vê-los antes de escolher. ⌘⌥T vai para o próximo."),
    ("tip.theme.button", "Probar tokyo-night", "Try tokyo-night", "Testar tokyo-night"),
    ("tip.claude.title", "Claude en una pestaña", "Claude in a tab", "Claude em uma aba"),
    ("tip.claude.body", "⌘⇧T abre Claude Code. Si cierras nictalope, la conversación vuelve sola al reabrir.", "⌘⇧T opens Claude Code. If you close nictalope, the conversation comes back when you reopen it.", "⌘⇧T abre o Claude Code. Se você fechar o nictalope, a conversa volta ao reabrir."),
    ("tip.claude.button", "Abrir Claude", "Open Claude", "Abrir Claude"),
    ("tip.split.title", "Un agente a cada lado", "One agent on each side", "Um agente de cada lado"),
    ("tip.split.body", "⌘D divide a la derecha y ⌘⇧D abajo. ⌘⌥← y ⌘⌥→ te mueven entre paneles.", "⌘D splits right and ⌘⇧D down. ⌘⌥← and ⌘⌥→ move between panes.", "⌘D divide à direita e ⌘⇧D abaixo. ⌘⌥← e ⌘⌥→ navegam entre painéis."),
    ("tip.split.button", "Dividir ahora", "Split now", "Dividir agora"),
    ("tip.drag.title", "Pestañas lado a lado", "Tabs side by side", "Abas lado a lado"),
    ("tip.drag.body", "Arrastra una pestaña (o una sesión del sidebar) sobre el terminal y suéltala: queda en vista dividida.", "Drag a tab (or a sidebar session) onto the terminal and drop it: it opens side by side.", "Arraste uma aba (ou uma sessão da barra lateral) sobre o terminal e solte: fica lado a lado."),
    ("tip.search.title", "Busca en todo el historial", "Search the whole history", "Busque em todo o histórico"),
    ("tip.search.body", "⌘F busca en lo que pasó por la terminal, también lo que ya se fue hacia arriba. Enter sube, ⇧Enter baja.", "⌘F searches everything that went through the terminal, including what scrolled away. Enter goes up, ⇧Enter goes down.", "⌘F busca em tudo o que passou pelo terminal, inclusive o que já subiu. Enter sobe, ⇧Enter desce."),
    ("tip.search.button", "Buscar", "Search", "Buscar"),
    ("tip.hints.title", "Copia sin el ratón", "Copy without the mouse", "Copie sem o mouse"),
    ("tip.hints.body", "⌘E pone una etiqueta sobre cada link, ruta, hash o IP. Escribe la letra y se copia; en mayúscula, se pega en el prompt.", "⌘E puts a label on every link, path, hash or IP. Type the letter to copy it; uppercase pastes it into the prompt.", "⌘E coloca uma etiqueta em cada link, caminho, hash ou IP. Digite a letra para copiar; em maiúscula, cola no prompt."),
    ("tip.review.title", "Revisa y coméntale al agente", "Review and comment to the agent", "Revise e comente para o agente"),
    ("tip.review.body", "⌘⇧R muestra todo lo que cambió el agente en esta sesión. Clic en una línea para comentarla y «Enviar al agente» le pasa todos tus comentarios.", "⌘⇧R shows everything the agent changed this session. Click a line to comment, and «Send to the agent» hands it all your comments.", "⌘⇧R mostra tudo o que o agente mudou nesta sessão. Clique numa linha para comentar e «Enviar ao agente» passa todos os seus comentários."),
    ("tip.review.button", "Revisar", "Review", "Revisar"),
    ("tip.hints.button", "Probar", "Try it", "Experimentar"),
    ("tip.links.title", "Abre lo que el agente menciona", "Open what the agent mentions", "Abra o que o agente menciona"),
    ("tip.links.body", "⌘ + clic sobre un link lo abre en el navegador, y sobre archivo:línea abre tu editor en esa línea.", "⌘ + click on a link opens it in the browser, and on file:line opens your editor at that line.", "⌘ + clique num link abre no navegador, e em arquivo:linha abre seu editor nessa linha."),
    ("tip.drop_files.title", "Pásale capturas a Claude", "Hand screenshots to Claude", "Passe capturas para o Claude"),
    ("tip.drop_files.body", "Arrastra archivos o imágenes sobre un panel: su ruta se pega en el prompt, lista para el agente.", "Drag files or images onto a pane: their path is pasted into the prompt, ready for the agent.", "Arraste arquivos ou imagens sobre um painel: o caminho é colado no prompt, pronto para o agente."),
    ("tip.palette.title", "Busca lo que sea", "Find anything", "Encontre qualquer coisa"),
    ("tip.palette.body", "Ctrl+Espacio (o ⌘P) abre la barra: acciones, sesiones, archivos y temas. Con / buscas archivos.", "Ctrl+Space (or ⌘P) opens the bar: actions, sessions, files and themes. Start with / for files.", "Ctrl+Espaço (ou ⌘P) abre a barra: ações, sessões, arquivos e temas. Comece com / para arquivos."),
    ("tip.palette.button", "Abrir la barra", "Open the bar", "Abrir a barra"),
    ("tip.cauce.title", "¿Usas cauce?", "Using cauce?", "Usa o cauce?"),
    ("tip.cauce.body", "Si un repo tiene una instancia de cauce, el sidebar muestra la tarea de cada agente y lo que espera tu decisión.", "If a repo has a cauce instance, the sidebar shows each agent's task and what needs your decision.", "Se um repo tem uma instância do cauce, a barra lateral mostra a tarefa de cada agente e o que espera sua decisão."),
    ("tip.custom_pet.title", "Dibuja tu propia mascota", "Draw your own pet", "Desenhe seu próprio mascote"),
    ("tip.custom_pet.body", "En [[pet.custom]] cada letra es un pixel. Guarda y aparece al instante.", "In [[pet.custom]] each letter is a pixel. Save and it shows up right away.", "Em [[pet.custom]] cada letra é um pixel. Salve e ele aparece na hora."),
    ("tip.custom_pet.button", "Abrir config", "Open config", "Abrir config"),
    ("tip.tokens.title", "Tokens a la vista", "Tokens at a glance", "Tokens à vista"),
    ("tip.tokens.body", "La barra de abajo muestra el contexto y el total de tokens de la sesión de Claude enfocada.", "The bottom bar shows the context and total tokens of the focused Claude session.", "A barra inferior mostra o contexto e o total de tokens da sessão do Claude em foco."),
    ("tip.agents.title", "Otros agentes", "Other agents", "Outros agentes"),
    ("tip.agents.body", "Desde «Nueva sesión» lanzas Codex, Antigravity (agy) o Gemini. Agrega los tuyos en [[launchers]].", "Launch Codex, Antigravity (agy) or Gemini from «New session». Add your own in [[launchers]].", "Abra Codex, Antigravity (agy) ou Gemini em «Nova sessão». Adicione os seus em [[launchers]]."),
    ("tip.agents.button", "Abrir Codex", "Open Codex", "Abrir Codex"),
    ("tip.edit.title", "Edita como en tu sistema", "Edit like the rest of your system", "Edite como no seu sistema"),
    ("tip.edit.body", "⌥← y ⌥→ saltan palabras, ⌘← y ⌘→ van al inicio y al final, ⌘⌫ borra la línea.", "⌥← and ⌥→ jump words, ⌘← and ⌘→ go to start and end, ⌘⌫ deletes the line.", "⌥← e ⌥→ pulam palavras, ⌘← e ⌘→ vão ao início e ao fim, ⌘⌫ apaga a linha."),
    ("tip.ghost.title", "Modo fantasma", "Ghost mode", "Modo fantasma"),
    ("tip.ghost.body", "Un fantasma que pasea por abajo del terminal: cambia place = \"terminal\" en [pet].", "A ghost that wanders under the terminal: set place = \"terminal\" in [pet].", "Um fantasma passeando embaixo do terminal: mude place = \"terminal\" em [pet]."),
    ("tip.ghost.button", "Traer al fantasma", "Bring the ghost", "Trazer o fantasma"),
    ("cat.plugin", "Plugin", "Plugin", "Plugin"),
    ("compose.plugin_prompts", "Prompts de plugins", "Plugin prompts", "Prompts de plugins"),
    ("plugin.item", "Plugin {name}", "Plugin {name}", "Plugin {name}"),
    ("plugin.state_ok", "aprobado", "approved", "aprovado"),
    ("plugin.state_new", "esperando tu aprobación", "waiting for your approval", "esperando sua aprovação"),
    ("plugin.state_changed", "cambió: apruébalo de nuevo", "changed: approve it again", "mudou: aprove de novo"),
    ("plugin.state_error", "con errores", "has errors", "com erros"),
    ("plugin.folder", "Abrir la carpeta de plugins", "Open the plugins folder", "Abrir a pasta de plugins"),
    ("plugin.pending_toast", "{n} plugin(s) esperan tu aprobación ({names}): ⌘P › plugin", "{n} plugin(s) waiting for your approval ({names}): ⌘P › plugin", "{n} plugin(s) esperando sua aprovação ({names}): ⌘P › plugin"),
    ("plugin.error_toast", "Plugins con errores ({names}): ⌘P › plugin", "Plugins with errors ({names}): ⌘P › plugin", "Plugins com erros ({names}): ⌘P › plugin"),
    ("plugin.ok_note", "Aprobado. Si cambia algo en su carpeta, vuelve a pedirte permiso.", "Approved. If anything in its folder changes, it asks you again.", "Aprovado. Se algo mudar na pasta dele, ele pede permissão de novo."),
    ("plugin.new_warn", "No hace nada hasta que lo apruebes. Revisa los comandos: correrán con tus permisos.", "It does nothing until you approve it. Check the commands: they will run with your permissions.", "Não faz nada até você aprovar. Revise os comandos: vão rodar com as suas permissões."),
    ("plugin.changed_warn", "Cambió desde que lo aprobaste y quedó apagado. Revisa los comandos otra vez.", "It changed since you approved it and was turned off. Check the commands again.", "Mudou desde que você aprovou e ficou desligado. Revise os comandos de novo."),
    ("plugin.commands", "Comandos que podrá correr", "Commands it can run", "Comandos que poderá rodar"),
    ("plugin.no_commands", "No corre ningún comando", "It runs no commands", "Não roda nenhum comando"),
    ("plugin.kind_action", "Acción en ⌘P", "⌘P action", "Ação no ⌘P"),
    ("plugin.kind_event", "Evento {on}", "Event {on}", "Evento {on}"),
    ("plugin.kind_status", "Barra de estado, cada {s}", "Status bar, every {s}", "Barra de status, a cada {s}"),
    ("plugin.prompts", "Y prompts para la biblioteca del compositor", "And prompts for the composer library", "E prompts para a biblioteca do compositor"),
    ("plugin.approve", "Aprobar", "Approve", "Aprovar"),
    ("plugin.revoke", "Revocar", "Revoke", "Revogar"),
    ("plugin.open_dir", "Abrir carpeta", "Open folder", "Abrir pasta"),
    ("plugin.approved_toast", "{name} aprobado: sus MCP llegan a los agentes que abras desde ahora", "{name} approved: its MCP servers reach the agents you open from now on", "{name} aprovado: os MCP dele chegam aos agentes que você abrir a partir de agora"),
    ("plugin.revoked_toast", "{name} revocado: ya no hace nada", "{name} revoked: it no longer does anything", "{name} revogado: não faz mais nada"),
    ("plugin.run_title", "¿Correr «{title}»?", "Run «{title}»?", "Rodar «{title}»?"),
    ("plugin.run_body", "El plugin {name} va a correr esto en {where}:", "The {name} plugin will run this in {where}:", "O plugin {name} vai rodar isto em {where}:"),
    ("plugin.run_ok", "Correr", "Run", "Rodar"),
    // Orquestar: difusión, cola, relevo y layouts por proyecto
    ("act.broadcast", "Enviar a los elegidos", "Send to the picked panes", "Enviar aos escolhidos"),
    ("act.project_layout", "Abrir el layout del proyecto", "Open the project layout", "Abrir o layout do projeto"),
    ("broadcast.pick_first", "Elige paneles con {key} + clic en el sidebar", "Pick panes with {key} + click in the sidebar", "Escolha painéis com {key} + clique na barra lateral"),
    ("broadcast.picked", "{n} elegidos", "{n} picked", "{n} escolhidos"),
    ("broadcast.send_btn", "Enviar a los elegidos", "Send to picked", "Enviar aos escolhidos"),
    ("broadcast.clear", "Soltar", "Unpick", "Soltar"),
    ("broadcast.title", "Lo mismo para {n} paneles", "The same for {n} panes", "O mesmo para {n} painéis"),
    ("broadcast.hint", "Por ejemplo /compact o git pull. Se pega en cada panel y se manda con Enter.", "For example /compact or git pull. It is pasted in each pane and sent with Enter.", "Por exemplo /compact ou git pull. É colado em cada painel e enviado com Enter."),
    ("broadcast.next", "Revisar y enviar", "Review and send", "Revisar e enviar"),
    ("broadcast.confirm_title", "¿Mandar esto a {n} paneles?", "Send this to {n} panes?", "Enviar isto para {n} painéis?"),
    ("broadcast.to", "Va a:", "Goes to:", "Vai para:"),
    ("broadcast.shell_warn", "En los shells se ejecuta como comando.", "In shells it runs as a command.", "Nos shells é executado como comando."),
    ("broadcast.ok", "Enviar a {n}", "Send to {n}", "Enviar para {n}"),
    ("broadcast.back", "Volver", "Back", "Voltar"),
    ("broadcast.sent", "Enviado a {n} paneles", "Sent to {n} panes", "Enviado para {n} painéis"),
    ("broadcast.shell", "shell", "shell", "shell"),
    ("menu.pick", "Elegir para enviar ({key} + clic)", "Pick to send ({key} + click)", "Escolher para enviar ({key} + clique)"),
    ("menu.unpick", "Quitar de los elegidos", "Remove from picked", "Tirar dos escolhidos"),
    ("compose.queue", "Encolar", "Queue", "Enfileirar"),
    ("compose.queue_hint", "Sale cuando {agent} termine lo que está haciendo", "Goes out when {agent} finishes what it is doing", "Sai quando {agent} terminar o que está fazendo"),
    ("compose.queued", "{n} en cola", "{n} queued", "{n} na fila"),
    ("queue.added", "En cola para {agent}: sale cuando termine ({n} en cola)", "Queued for {agent}: it goes out when it finishes ({n} queued)", "Na fila para {agent}: sai quando terminar ({n} na fila)"),
    ("queue.count", "{n} en cola", "{n} queued", "{n} na fila"),
    ("queue.sent", "{agent} terminó: le mandé lo siguiente de la cola (quedan {n})", "{agent} finished: sent it the next queued prompt ({n} left)", "{agent} terminou: enviei o próximo da fila (restam {n})"),
    ("menu.queue", "Cola ({n})", "Queue ({n})", "Fila ({n})"),
    ("queue.clear", "Vaciar la cola", "Clear the queue", "Esvaziar a fila"),
    ("queue.remove", "Quitar de la cola", "Remove from the queue", "Tirar da fila"),
    ("menu.relay", "Pasar la última respuesta a…", "Hand the last answer to…", "Passar a última resposta para…"),
    ("relay.header", "Otro agente ({agent}) respondió esto:", "Another agent ({agent}) answered this:", "Outro agente ({agent}) respondeu isto:"),
    ("relay.cut", "(La respuesta seguía; la recorté.)", "(The answer went on; I cut it.)", "(A resposta continuava; cortei.)"),
    ("relay.sent", "Respuesta de {from} pasada a {to}", "Answer from {from} handed to {to}", "Resposta de {from} passada para {to}"),
    ("relay.queued", "Respuesta de {from} en cola para {to} (está trabajando)", "Answer from {from} queued for {to} (it is working)", "Resposta de {from} na fila para {to} (está trabalhando)"),
    ("relay.none", "{agent} todavía no tiene una respuesta para pasar", "{agent} has no answer to hand over yet", "{agent} ainda não tem uma resposta para passar"),
    ("relay.no_targets", "No hay otro agente abierto", "No other agent is open", "Não há outro agente aberto"),
    ("layout.read_error", "No pude leer .nictalope.toml: {e}", "Could not read .nictalope.toml: {e}", "Não consegui ler .nictalope.toml: {e}"),
    ("layout.toml_error", ".nictalope.toml tiene un error: {e}", ".nictalope.toml has an error: {e}", ".nictalope.toml tem um erro: {e}"),
    ("layout.no_tabs", ".nictalope.toml no declara ninguna pestaña ([[tab]])", ".nictalope.toml declares no tabs ([[tab]])", ".nictalope.toml não declara nenhuma aba ([[tab]])"),
    ("layout.too_many", ".nictalope.toml abre {n} paneles; el máximo es {max}", ".nictalope.toml opens {n} panes; the maximum is {max}", ".nictalope.toml abre {n} painéis; o máximo é {max}"),
    ("layout.split_without_panes", "Un split (split o sizes) necesita panes", "A split (split or sizes) needs panes", "Um split (split ou sizes) precisa de panes"),
    ("layout.mixed", "Un nodo es un panel (command, cwd, focus) o un split (panes), no los dos", "A node is a pane (command, cwd, focus) or a split (panes), not both", "Um nó é um painel (command, cwd, focus) ou um split (panes), não os dois"),
    ("layout.bad_split", "split = \"{v}\" no existe: usa \"right\" o \"down\"", "split = \"{v}\" does not exist: use \"right\" or \"down\"", "split = \"{v}\" não existe: use \"right\" ou \"down\""),
    ("layout.bad_sizes", "sizes tiene {n} valores pero hay {panes} paneles", "sizes has {n} values but there are {panes} panes", "sizes tem {n} valores mas há {panes} painéis"),
    ("layout.bad_sizes_value", "Los valores de sizes tienen que ser mayores que cero", "sizes values must be greater than zero", "Os valores de sizes têm que ser maiores que zero"),
    ("layout.bad_cwd", "cwd = \"{p}\": tiene que ser una carpeta dentro del repo (sin / al inicio ni ..)", "cwd = \"{p}\": it must be a folder inside the repo (no leading / or ..)", "cwd = \"{p}\": tem que ser uma pasta dentro do repo (sem / no início nem ..)"),
    ("layout.none", "No hay un .nictalope.toml en la carpeta de este panel ni en la raíz de su repo", "There is no .nictalope.toml in this pane's folder or its repo root", "Não há um .nictalope.toml na pasta deste painel nem na raiz do repo"),
    ("layout.card", "{name} trae un layout", "{name} has a layout", "{name} tem um layout"),
    ("layout.card_body", "{n} paneles en {tabs} pestañas, de .nictalope.toml", "{n} panes in {tabs} tabs, from .nictalope.toml", "{n} painéis em {tabs} abas, do .nictalope.toml"),
    ("layout.open", "Abrir", "Open", "Abrir"),
    ("layout.trust_title", "¿Confías en el layout de {name}?", "Do you trust {name}'s layout?", "Você confia no layout de {name}?"),
    ("layout.trust_body", "Este .nictalope.toml viene con el repo y abre estos paneles con estos comandos. Ábrelo solo si confías en quien lo escribió.", "This .nictalope.toml comes with the repo and opens these panes with these commands. Open it only if you trust whoever wrote it.", "Este .nictalope.toml vem com o repo e abre estes painéis com estes comandos. Abra só se confiar em quem o escreveu."),
    ("layout.changed", "Cambió desde la última vez que lo confiaste: revisa los comandos otra vez.", "It changed since you last trusted it: check the commands again.", "Mudou desde a última vez que você confiou: revise os comandos de novo."),
    ("layout.trust_ok", "Confiar y abrir", "Trust and open", "Confiar e abrir"),
    ("layout.tab", "Pestaña {n}", "Tab {n}", "Aba {n}"),
    ("layout.opened", "Layout del proyecto abierto: {n} paneles", "Project layout opened: {n} panes", "Layout do projeto aberto: {n} painéis"),
    ("layout.missing_cwd", "No existe {p}: ese panel se abrió en la raíz del repo", "{p} does not exist: that pane opened at the repo root", "{p} não existe: esse painel abriu na raiz do repo"),
    ("tip.orchestrate.title", "Varios agentes a la vez", "Several agents at once", "Vários agentes ao mesmo tempo"),
    ("tip.orchestrate.body", "⌘ + clic en las tarjetas del sidebar elige varios paneles para mandarles lo mismo. Con el agente trabajando, «Encolar» del compositor deja el prompt para cuando termine.", "⌘ + click on sidebar cards picks several panes to send them the same thing. While the agent works, the composer's «Queue» keeps the prompt for when it finishes.", "⌘ + clique nos cartões da barra lateral escolhe vários painéis para enviar o mesmo. Com o agente trabalhando, «Enfileirar» do compositor guarda o prompt para quando terminar."),
    ("tip.layouts.title", "El layout del proyecto", "The project layout", "O layout do projeto"),
    ("tip.layouts.body", "Un .nictalope.toml en tu repo abre de un clic a Claude, el dev server y los tests en sus splits. El formato está en docs/LAYOUTS.md.", "A .nictalope.toml in your repo opens Claude, the dev server and the tests in their splits with one click. The format is in docs/LAYOUTS.md.", "Um .nictalope.toml no seu repo abre com um clique o Claude, o dev server e os testes nos seus splits. O formato está em docs/LAYOUTS.md."),
    // Flujos guardados (workflows.rs).
    ("cat.workflow", "Flujo", "Workflow", "Fluxo"),
    ("act.save_workflow", "Guardar un comando como flujo", "Save a command as a workflow", "Salvar um comando como fluxo"),
    ("act.open_workflows", "Abrir la carpeta de flujos", "Open the workflows folder", "Abrir a pasta de fluxos"),
    ("wf.repo", "repo", "repo", "repo"),
    ("wf.preview", "Se va a escribir:", "This will be written:", "Será escrito:"),
    ("wf.hint_confirm", "Se escribe en el panel sin ejecutarse: revísalo y pulsa Enter.", "It is typed into the pane without running: check it and press Enter.", "É digitado no painel sem executar: confira e aperte Enter."),
    ("wf.hint_run", "Se ejecuta en el panel apenas lo confirmes.", "It runs in the pane as soon as you confirm.", "É executado no painel assim que você confirmar."),
    ("wf.write", "Escribir", "Type it", "Digitar"),
    ("wf.run", "Ejecutar", "Run", "Executar"),
    ("wf.save_title", "Guardar como flujo", "Save as a workflow", "Salvar como fluxo"),
    ("wf.save_body", "Pon {{param}} en el comando para que te pida ese valor al usarlo.", "Put {{param}} in the command to be asked for that value when you use it.", "Coloque {{param}} no comando para que peça esse valor ao usar."),
    ("wf.name", "Nombre", "Name", "Nome"),
    ("wf.name_hint", "Desplegar a staging", "Deploy to staging", "Publicar em staging"),
    ("wf.description", "Descripción (opcional)", "Description (optional)", "Descrição (opcional)"),
    ("wf.command", "Comando", "Command", "Comando"),
    ("wf.params", "Parámetros: {names}", "Parameters: {names}", "Parâmetros: {names}"),
    ("wf.in_repo", "Guardarlo en el repo (.nictalope/workflows/) para compartirlo", "Save it in the repo (.nictalope/workflows/) to share it", "Salvar no repo (.nictalope/workflows/) para compartilhar"),
    ("wf.save", "Guardar", "Save", "Salvar"),
    ("wf.saved", "Flujo guardado en {path}", "Workflow saved to {path}", "Fluxo salvo em {path}"),
    ("wf.error", "No se pudo guardar: {e}", "Could not save: {e}", "Não foi possível salvar: {e}"),
    // Panel de métricas (metrics.rs).
    ("act.metrics", "Ver el uso y el costo de Claude Code", "Show Claude Code usage and cost", "Ver o uso e o custo do Claude Code"),
    ("metrics.title", "Uso de Claude Code", "Claude Code usage", "Uso do Claude Code"),
    ("metrics.range_7", "7 días", "7 days", "7 dias"),
    ("metrics.range_30", "30 días", "30 days", "30 dias"),
    ("metrics.range_90", "90 días", "90 days", "90 dias"),
    ("metrics.range_all", "Todo", "All", "Tudo"),
    ("metrics.by", "por", "by", "por"),
    ("metrics.dim.day", "Día", "Day", "Dia"),
    ("metrics.dim.project", "Proyecto", "Project", "Projeto"),
    ("metrics.dim.model", "Modelo", "Model", "Modelo"),
    ("metrics.dim.agent", "Agente", "Agent", "Agente"),
    ("metrics.dim.profile", "Perfil", "Profile", "Perfil"),
    ("metrics.cost", "Costo", "Cost", "Custo"),
    ("metrics.tokens", "Tokens", "Tokens", "Tokens"),
    ("metrics.close", "Cerrar (Esc)", "Close (Esc)", "Fechar (Esc)"),
    ("metrics.indexing", "Indexando transcripts… {done}/{total}", "Indexing transcripts… {done}/{total}", "Indexando transcripts… {done}/{total}"),
    ("metrics.loading", "Leyendo el índice…", "Reading the index…", "Lendo o índice…"),
    ("metrics.updated", "Al día · {n} transcripts", "Up to date · {n} transcripts", "Em dia · {n} transcripts"),
    ("metrics.empty", "No hay transcripts de Claude Code (~/.claude/projects ni en las carpetas de tus perfiles).", "No Claude Code transcripts found (~/.claude/projects or your profiles' folders).", "Nenhum transcript do Claude Code (~/.claude/projects nem nas pastas dos seus perfis)."),
    ("metrics.block", "Ventana de 5 h", "5-hour window", "Janela de 5 h"),
    ("metrics.block_ends", "termina en {t}", "ends in {t}", "termina em {t}"),
    ("metrics.block_idle", "sin ventana activa", "no active window", "sem janela ativa"),
    ("metrics.week", "Últimos 7 días", "Last 7 days", "Últimos 7 dias"),
    ("metrics.range_total", "Total del rango", "Range total", "Total do período"),
    ("metrics.tok", "{n} tokens", "{n} tokens", "{n} tokens"),
    ("metrics.messages", "{n} respuestas", "{n} responses", "{n} respostas"),
    ("metrics.chart_days", "Por día", "By day", "Por dia"),
    ("metrics.chart_by", "Por {dim}", "By {dim}", "Por {dim}"),
    ("metrics.main", "sesión principal", "main session", "sessão principal"),
    ("metrics.subagent", "subagente", "subagent", "subagente"),
    ("metrics.col.messages", "Respuestas", "Responses", "Respostas"),
    ("metrics.col.input", "Entrada", "Input", "Entrada"),
    ("metrics.col.output", "Salida", "Output", "Saída"),
    ("metrics.col.cache_write", "Caché escrita", "Cache write", "Cache escrito"),
    ("metrics.col.cache_read", "Caché leída", "Cache read", "Cache lido"),
    ("metrics.col.total", "Total", "Total", "Total"),
    ("metrics.col.cost", "Costo", "Cost", "Custo"),
    ("metrics.col.share", "%", "%", "%"),
    ("metrics.prices", "Costo estimado con los precios públicos de la API al {date} (USD por millón de tokens). Cámbialos en [metrics.prices] de la config.", "Estimated cost with the public API prices as of {date} (USD per million tokens). Change them in [metrics.prices] in the config.", "Custo estimado com os preços públicos da API em {date} (USD por milhão de tokens). Altere em [metrics.prices] na config."),
    ("metrics.unpriced", "Sin precio (no suman costo): {models}", "No price (not counted in cost): {models}", "Sem preço (não somam custo): {models}"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_translated_once() {
        let mut seen = std::collections::HashSet::new();
        for (k, es, en, pt) in MESSAGES {
            assert!(seen.insert(*k), "clave repetida: {k}");
            for (lang, s) in [("es", es), ("en", en), ("pt", pt)] {
                assert!(!s.trim().is_empty(), "{k} sin traducción en {lang}");
            }
            // Las variables {x} tienen que ser las mismas en los tres idiomas.
            let vars = |s: &str| {
                let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split('}').next().map(str::to_string)).collect();
                v.sort();
                v
            };
            assert_eq!(vars(es), vars(en), "{k}: variables distintas en inglés");
            assert_eq!(vars(es), vars(pt), "{k}: variables distintas en portugués");
        }
    }

    #[test]
    fn switches_language_and_formats() {
        set(Lang::En);
        assert_eq!(tf("filter.all", &[("n", "3")]), "All 3");
        set(Lang::Pt);
        assert_eq!(t("paste.ok"), "Colar");
        set(Lang::Es);
        assert_eq!(Lang::from_code("pt-BR"), Some(Lang::Pt));
        assert_eq!(Lang::from_code("en_US.UTF-8"), Some(Lang::En));
    }
}
