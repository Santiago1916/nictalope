//! Elegir un elemento de la página del visor y mandárselo al agente («Design Mode»).
//!
//! Con el modo de elegir encendido, el ratón no llega a la página: lo que hay bajo el puntero se
//! resalta como en DevTools (`DOM.getNodeForLocation` + `Overlay.highlightNode`) y el clic lo elige.
//! Del elemento elegido se leen el selector, el `outerHTML` recortado, los estilos calculados que
//! importan y su caja (`DOM.resolveNode` + `Runtime.callFunctionOn`), y se guarda una captura de esa
//! zona (`Page.captureScreenshot` con `clip`) junto a las imágenes pegadas. Todo eso arma un prompt
//! con lo que el usuario pidió cambiar, que va al agente por la guardia de secretos.
//!
//! Funciona igual en el Chrome propio que en el de un agente (Playwright MCP): son dominios CDP de
//! la conexión del visor, así que la sesión del agente no se entera. El hilo de la página
//! ([`crate::browser`]) manda y recibe; aquí está la secuencia ([`Flow`]) y el armado del prompt.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Tope del `outerHTML` que va en el prompt (en bytes, cortado en un carácter entero).
pub const MAX_HTML: usize = 4_000;
/// Tope de estilos calculados que van en el prompt.
pub const MAX_STYLES: usize = 24;
/// Margen alrededor del elemento en la captura, en píxeles CSS.
pub const SHOT_PAD: f32 = 8.0;
/// Lado más largo de la captura, en píxeles CSS.
pub const MAX_SHOT_SIDE: f32 = 2_400.0;

/// Lo que se lee del elemento elegido, dentro de la página (`this` es el nodo). Devuelve el selector
/// más corto que se pudo armar (un `id` o `data-testid` lo corta), el HTML, los estilos calculados
/// que dicen algo (sin los valores por defecto), su caja en la ventana y el desplazamiento.
pub const PICK_JS: &str = r#"function () {
  const el = this && this.nodeType === 1 ? this : (this && this.parentElement);
  if (!el) return null;
  const esc = (s) => (window.CSS && CSS.escape ? CSS.escape(s) : s);
  const parts = [];
  for (let n = el; n && n.nodeType === 1 && parts.length < 6; n = n.parentElement) {
    if (n.id) { parts.unshift('#' + esc(n.id)); break; }
    const tid = n.getAttribute('data-testid');
    if (tid) { parts.unshift(n.localName + '[data-testid="' + tid.replace(/["\\]/g, '\\$&') + '"]'); break; }
    let p = n.localName;
    const parent = n.parentElement;
    if (parent) {
      const same = Array.from(parent.children).filter((c) => c.localName === n.localName);
      if (same.length > 1) p += ':nth-of-type(' + (same.indexOf(n) + 1) + ')';
    }
    parts.unshift(p);
  }
  const keys = ['display', 'position', 'width', 'height', 'margin', 'padding', 'color', 'background-color',
    'background-image', 'font-family', 'font-size', 'font-weight', 'line-height', 'text-align', 'border',
    'border-radius', 'box-shadow', 'gap', 'flex-direction', 'justify-content', 'align-items',
    'grid-template-columns', 'opacity', 'z-index'];
  const skip = new Set(['', 'none', 'normal', 'auto', '0px', 'static', 'rgba(0, 0, 0, 0)', 'start']);
  const cs = getComputedStyle(el);
  const styles = [];
  for (const k of keys) {
    const v = cs.getPropertyValue(k);
    if (!skip.has(v) && !(k === 'opacity' && v === '1') && !(k === 'border' && v.startsWith('0px'))) styles.push([k, v]);
  }
  const r = el.getBoundingClientRect();
  return {
    selector: parts.join(' > '),
    tag: el.localName,
    text: (el.innerText || el.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 160),
    html: el.outerHTML.slice(0, 20000),
    styles,
    box: { x: r.left, y: r.top, w: r.width, h: r.height },
    scroll: { x: scrollX, y: scrollY },
    view: { w: innerWidth, h: innerHeight },
    url: location.href,
  };
}"#;

/// Caja en píxeles CSS.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoxCss {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// El elemento elegido, listo para el prompt.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picked {
    pub url: String,
    pub selector: String,
    pub tag: String,
    /// Su texto visible, corto.
    pub text: String,
    /// `outerHTML` recortado a [`MAX_HTML`].
    pub html: String,
    /// Se recortó el HTML.
    pub html_cut: bool,
    pub styles: Vec<(String, String)>,
    /// Dónde está en la ventana de la página.
    pub rect: BoxCss,
    /// La captura de su zona, si se pudo guardar.
    pub shot: Option<PathBuf>,
}

/// Lo que devuelve [`PICK_JS`], ya validado, con el tamaño de la ventana y el desplazamiento.
/// `None` si no es un elemento.
pub fn parse(v: &Value) -> Option<(Picked, BoxCss, (f32, f32))> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    let f = |p: &str| v.pointer(p).and_then(Value::as_f64).filter(|x| x.is_finite()).unwrap_or(0.0) as f32;
    let selector = clean_line(s("selector"), 400);
    if selector.is_empty() {
        return None;
    }
    let (html, html_cut) = trim_html(s("html"), MAX_HTML);
    let styles = v
        .get("styles")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| Some((p.get(0)?.as_str()?, p.get(1)?.as_str()?)))
                .map(|(k, val)| (clean_line(k, 40), clean_line(val, 200)))
                .filter(|(k, val)| !k.is_empty() && !val.is_empty())
                .take(MAX_STYLES)
                .collect()
        })
        .unwrap_or_default();
    let rect = BoxCss { x: f("/box/x"), y: f("/box/y"), w: f("/box/w").max(0.0), h: f("/box/h").max(0.0) };
    let view = BoxCss { x: 0.0, y: 0.0, w: f("/view/w"), h: f("/view/h") };
    let picked = Picked {
        url: clean_line(s("url"), 600),
        selector,
        tag: clean_line(s("tag"), 40),
        text: clean_line(s("text"), 160),
        html,
        html_cut,
        styles,
        rect,
        shot: None,
    };
    Some((picked, view, (f("/scroll/x"), f("/scroll/y"))))
}

/// Una línea sin caracteres de control ni espacios repetidos, con tope de caracteres.
fn clean_line(s: &str, max: usize) -> String {
    let line: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(max).collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// El HTML con tope de `max` bytes, cortado en un carácter entero. Devuelve si se cortó.
pub fn trim_html(html: &str, max: usize) -> (String, bool) {
    let html = html.trim();
    if html.len() <= max {
        return (html.to_string(), false);
    }
    let mut end = max;
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    (html[..end].to_string(), true)
}

/// La zona de la captura (`clip` de `Page.captureScreenshot`, en coordenadas del documento): el
/// elemento con un margen, recortado a lo que se ve en la ventana. `None` si no se ve nada.
pub fn clip(rect: BoxCss, view: BoxCss, scroll: (f32, f32)) -> Option<Value> {
    let x0 = (rect.x - SHOT_PAD).max(0.0);
    let y0 = (rect.y - SHOT_PAD).max(0.0);
    let x1 = (rect.x + rect.w + SHOT_PAD).min(if view.w > 0.0 { view.w } else { f32::MAX });
    let y1 = (rect.y + rect.h + SHOT_PAD).min(if view.h > 0.0 { view.h } else { f32::MAX });
    let (w, h) = ((x1 - x0).min(MAX_SHOT_SIDE), (y1 - y0).min(MAX_SHOT_SIDE));
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let round = |v: f32| (v * 100.0).round() / 100.0;
    Some(json!({
        "x": round(x0 + scroll.0),
        "y": round(y0 + scroll.1),
        "width": round(w),
        "height": round(h),
        "scale": 1,
    }))
}

/// Los textos del prompt, en el idioma de la app.
pub struct Labels<'a> {
    /// «Elemento elegido en {url}:» ya con la URL puesta.
    pub intro: &'a str,
    pub selector: &'a str,
    pub size: &'a str,
    pub text: &'a str,
    pub shot: &'a str,
    pub styles: &'a str,
    /// Aviso de HTML recortado.
    pub cut: &'a str,
}

/// El prompt para el agente: lo pedido (si hay) y, debajo, el elemento.
pub fn prompt(p: &Picked, request: &str, l: &Labels) -> String {
    let mut out = String::new();
    let request = request.trim();
    if !request.is_empty() {
        out.push_str(request);
        out.push_str("\n\n");
    }
    out.push_str(l.intro);
    out.push('\n');
    out.push_str(&format!("- {}: `{}`\n", l.selector, p.selector));
    out.push_str(&format!("- {}: {}×{} px\n", l.size, p.rect.w.round(), p.rect.h.round()));
    if !p.text.is_empty() {
        out.push_str(&format!("- {}: «{}»\n", l.text, p.text));
    }
    if let Some(shot) = &p.shot {
        out.push_str(&format!("- {}: {}\n", l.shot, shot.display()));
    }
    if !p.styles.is_empty() {
        let styles: Vec<String> = p.styles.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        out.push_str(&format!("- {}: {}\n", l.styles, styles.join("; ")));
    }
    if !p.html.is_empty() {
        out.push_str("\n```html\n");
        out.push_str(&p.html);
        out.push_str("\n```\n");
        if p.html_cut {
            out.push_str(l.cut);
            out.push('\n');
        }
    }
    out.trim_end().to_string()
}

/// `<datos>/pasted-images/design-picks`: con las imágenes pegadas, así su limpieza (edad y tope
/// total) también las cubre.
pub fn shot_dir(data: &Path) -> PathBuf {
    crate::pasted_images::base_dir(data).join("design-picks")
}

/// Guarda la captura (PNG) en una carpeta privada. Devuelve su ruta.
pub fn save_shot(png: &[u8]) -> Option<PathBuf> {
    use crate::pasted_images as pi;
    let dir = shot_dir(&crate::paths::data_dir());
    pi::private_dir(&dir).ok()?;
    let path = pi::next_file(&dir);
    pi::write_private(&path, png).ok()?;
    Some(path)
}

/// El borde y los rellenos del resaltado, como el de DevTools.
fn highlight_config() -> Value {
    let c = |r: u8, g: u8, b: u8, a: f32| json!({ "r": r, "g": g, "b": b, "a": a });
    json!({
        "showInfo": true,
        "showStyles": false,
        "contentColor": c(111, 168, 220, 0.55),
        "paddingColor": c(147, 196, 125, 0.45),
        "borderColor": c(255, 229, 153, 0.6),
        "marginColor": c(246, 178, 107, 0.45),
    })
}

/// En qué paso va la lectura del elemento elegido (cada uno espera la respuesta `id`).
#[derive(Debug, Default)]
enum State {
    #[default]
    Idle,
    Node(u64),
    Resolve(u64),
    Read(u64),
    Shot(u64, Box<Picked>),
}

/// Qué hizo una respuesta de CDP.
#[derive(Debug, PartialEq)]
pub enum Reply {
    /// No era de esta secuencia.
    NotMine,
    /// Era de esta secuencia y sigue (o era un resaltado).
    Consumed,
    /// Terminó: el elemento, o la clave i18n del error.
    Done(Result<Picked, &'static str>),
}

/// Manda un comando CDP y devuelve su id.
pub type SendFn<'a> = &'a mut dyn FnMut(&str, Value) -> u64;

/// La secuencia de CDP de elegir un elemento.
#[derive(Debug, Default)]
pub struct Flow {
    state: State,
    /// Modo de elegir encendido: el puntero resalta.
    active: bool,
    /// La consulta de qué hay bajo el puntero que espera respuesta; mientras tanto los movimientos
    /// se juntan en `hover_next` (solo cuenta el último).
    hover_req: Option<u64>,
    hover_next: Option<(f32, f32)>,
    highlighted: Option<i64>,
}

impl Flow {
    /// Hay un elemento leyéndose.
    pub fn busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// Enciende el modo de elegir (también al reconectar con el modo encendido).
    pub fn begin(&mut self, send: SendFn) {
        self.active = true;
        self.hover_req = None;
        self.hover_next = None;
        self.highlighted = None;
        send("DOM.enable", json!({}));
        send("Overlay.enable", json!({}));
    }

    /// Apaga el resaltado (lo que se esté leyendo sigue).
    pub fn end(&mut self, send: SendFn) {
        if self.active || self.highlighted.is_some() {
            send("Overlay.hideHighlight", json!({}));
        }
        self.active = false;
        self.hover_req = None;
        self.hover_next = None;
        self.highlighted = None;
    }

    /// La página cambió (otra pestaña, conexión caída): las respuestas pendientes no van a llegar.
    /// Devuelve si se perdió un elemento que se estaba leyendo.
    pub fn reset(&mut self) -> bool {
        let lost = self.busy();
        self.state = State::Idle;
        self.hover_req = None;
        self.hover_next = None;
        self.highlighted = None;
        lost
    }

    /// El puntero está en (`x`, `y`) de la página: resaltar lo que haya ahí.
    pub fn hover(&mut self, x: f32, y: f32, send: SendFn) {
        if !self.active {
            return;
        }
        if self.hover_req.is_some() {
            self.hover_next = Some((x, y));
            return;
        }
        self.hover_req = Some(send("DOM.getNodeForLocation", location(x, y)));
    }

    /// Clic en (`x`, `y`): elegir ese elemento. El resaltado se apaga (no debe salir en la captura).
    pub fn pick_at(&mut self, x: f32, y: f32, send: SendFn) {
        self.end(send);
        self.state = State::Node(send("DOM.getNodeForLocation", location(x, y)));
    }

    /// Una respuesta de CDP (`v`, con su `id`). `save` guarda la captura y devuelve su ruta.
    pub fn on_reply(&mut self, id: u64, v: &Value, send: SendFn, save: &dyn Fn(&[u8]) -> Option<PathBuf>) -> Reply {
        if self.hover_req == Some(id) {
            self.hover_req = None;
            if self.active {
                match v.pointer("/result/backendNodeId").and_then(Value::as_i64) {
                    Some(node) if self.highlighted != Some(node) => {
                        self.highlighted = Some(node);
                        send("Overlay.highlightNode", json!({ "backendNodeId": node, "highlightConfig": highlight_config() }));
                    }
                    Some(_) => {}
                    None => {
                        if self.highlighted.take().is_some() {
                            send("Overlay.hideHighlight", json!({}));
                        }
                    }
                }
                if let Some((x, y)) = self.hover_next.take() {
                    self.hover(x, y, send);
                }
            }
            return Reply::Consumed;
        }
        match std::mem::take(&mut self.state) {
            State::Node(want) if want == id => match v.pointer("/result/backendNodeId").and_then(Value::as_i64) {
                Some(node) => {
                    self.state = State::Resolve(send("DOM.resolveNode", json!({ "backendNodeId": node })));
                    Reply::Consumed
                }
                None => Reply::Done(Err("browser.pick_nothing")),
            },
            State::Resolve(want) if want == id => match v.pointer("/result/object/objectId").and_then(Value::as_str) {
                Some(obj) => {
                    let params = json!({
                        "objectId": obj,
                        "functionDeclaration": PICK_JS,
                        "returnByValue": true,
                        "silent": true,
                    });
                    self.state = State::Read(send("Runtime.callFunctionOn", params));
                    send("Runtime.releaseObject", json!({ "objectId": obj }));
                    Reply::Consumed
                }
                None => Reply::Done(Err("browser.pick_failed")),
            },
            State::Read(want) if want == id => {
                let value = v.pointer("/result/result/value").filter(|_| v.pointer("/result/exceptionDetails").is_none());
                let Some((picked, view, scroll)) = value.and_then(parse) else {
                    return Reply::Done(Err("browser.pick_failed"));
                };
                match clip(picked.rect, view, scroll) {
                    Some(clip) => {
                        let params = json!({ "format": "png", "clip": clip, "captureBeyondViewport": false });
                        self.state = State::Shot(send("Page.captureScreenshot", params), Box::new(picked));
                        Reply::Consumed
                    }
                    // Fuera de la ventana: va sin captura.
                    None => Reply::Done(Ok(picked)),
                }
            }
            State::Shot(want, picked) if want == id => {
                let mut picked = *picked;
                picked.shot = v
                    .pointer("/result/data")
                    .and_then(Value::as_str)
                    .and_then(crate::browser::decode_base64)
                    .filter(|png| png.starts_with(b"\x89PNG"))
                    .and_then(|png| save(&png));
                Reply::Done(Ok(picked))
            }
            other => {
                self.state = other;
                Reply::NotMine
            }
        }
    }
}

/// Los parámetros de `DOM.getNodeForLocation` (enteros, en píxeles CSS de la ventana).
fn location(x: f32, y: f32) -> Value {
    json!({
        "x": x.max(0.0).round() as i64,
        "y": y.max(0.0).round() as i64,
        "includeUserAgentShadowDOM": false,
        "ignorePointerEventsNone": true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Guarda lo que se manda y devuelve ids seguidos desde 1.
    #[derive(Default)]
    struct Wire {
        sent: Vec<(String, Value)>,
    }

    impl Wire {
        fn send(&mut self) -> impl FnMut(&str, Value) -> u64 + '_ {
            |m, p| {
                self.sent.push((m.to_string(), p));
                self.sent.len() as u64
            }
        }
        fn last(&self) -> (&str, &Value) {
            let (m, p) = self.sent.last().expect("nothing sent");
            (m.as_str(), p)
        }
        fn methods(&self) -> Vec<&str> {
            self.sent.iter().map(|(m, _)| m.as_str()).collect()
        }
        fn next_id(&self) -> u64 {
            self.sent.len() as u64
        }
    }

    fn element() -> Value {
        json!({
            "selector": "main > button:nth-of-type(2)",
            "tag": "button",
            "text": "Enviar",
            "html": "<button class=\"cta\">Enviar</button>",
            "styles": [["display", "block"], ["color", "rgb(255, 255, 255)"]],
            "box": { "x": 16.0, "y": 190.0, "w": 120.0, "h": 30.0 },
            "scroll": { "x": 0.0, "y": 400.0 },
            "view": { "w": 540.0, "h": 700.0 },
            "url": "http://127.0.0.1:3000/",
        })
    }

    fn no_save(_: &[u8]) -> Option<PathBuf> {
        None
    }

    #[test]
    fn a_click_reads_the_element_and_its_screenshot() {
        let mut flow = Flow::default();
        let mut w = Wire::default();
        flow.begin(&mut w.send());
        flow.pick_at(60.4, 205.6, &mut w.send());
        assert_eq!(w.methods(), ["DOM.enable", "Overlay.enable", "Overlay.hideHighlight", "DOM.getNodeForLocation"]);
        assert_eq!(w.last().1["x"], 60);
        assert_eq!(w.last().1["y"], 206);
        assert!(flow.busy() && !flow.active);

        let r = flow.on_reply(4, &json!({ "id": 4, "result": { "backendNodeId": 42 } }), &mut w.send(), &no_save);
        assert_eq!(r, Reply::Consumed);
        assert_eq!(w.last(), ("DOM.resolveNode", &json!({ "backendNodeId": 42 })));

        let r = flow.on_reply(5, &json!({ "id": 5, "result": { "object": { "objectId": "o-1" } } }), &mut w.send(), &no_save);
        assert_eq!(r, Reply::Consumed);
        assert_eq!(w.sent[5].0, "Runtime.callFunctionOn");
        assert_eq!(w.sent[5].1["objectId"], "o-1");
        assert_eq!(w.sent[5].1["returnByValue"], true);
        assert_eq!(w.last(), ("Runtime.releaseObject", &json!({ "objectId": "o-1" })));

        let r = flow.on_reply(6, &json!({ "id": 6, "result": { "result": { "value": element() } } }), &mut w.send(), &no_save);
        assert_eq!(r, Reply::Consumed);
        let (m, p) = w.last();
        assert_eq!(m, "Page.captureScreenshot");
        // La caja con su margen, en coordenadas del documento (desplazado 400 hacia abajo).
        assert_eq!(p["clip"], json!({ "x": 8.0, "y": 582.0, "width": 136.0, "height": 46.0, "scale": 1 }));

        let png = crate::pasted_images::encode_png(1, 1, &[0, 0, 0, 255]).unwrap();
        let reply = json!({ "id": 8, "result": { "data": base64_encode(&png) } });
        let saved = |b: &[u8]| b.starts_with(b"\x89PNG").then(|| PathBuf::from("/datos/shot.png"));
        let Reply::Done(Ok(picked)) = flow.on_reply(8, &reply, &mut w.send(), &saved) else { panic!("no element") };
        assert_eq!(picked.selector, "main > button:nth-of-type(2)");
        assert_eq!(picked.shot, Some(PathBuf::from("/datos/shot.png")));
        assert_eq!(picked.styles[1], ("color".into(), "rgb(255, 255, 255)".into()));
        assert!(!flow.busy());
    }

    #[test]
    fn nothing_under_the_click_or_a_page_error_ends_with_an_error() {
        let mut flow = Flow::default();
        let mut w = Wire::default();
        flow.pick_at(5.0, 5.0, &mut w.send());
        let id = w.next_id();
        let r = flow.on_reply(id, &json!({ "id": id, "error": { "message": "No node found" } }), &mut w.send(), &no_save);
        assert_eq!(r, Reply::Done(Err("browser.pick_nothing")));

        flow.pick_at(5.0, 5.0, &mut w.send());
        let id = w.next_id();
        flow.on_reply(id, &json!({ "id": id, "result": { "backendNodeId": 1 } }), &mut w.send(), &no_save);
        let id = w.next_id();
        flow.on_reply(id, &json!({ "id": id, "result": { "object": { "objectId": "o" } } }), &mut w.send(), &no_save);
        // La llamada es la anteúltima: después va el releaseObject.
        let id = w.next_id() - 1;
        let thrown = json!({ "id": id, "result": { "result": {}, "exceptionDetails": { "text": "boom" } } });
        assert_eq!(flow.on_reply(id, &thrown, &mut w.send(), &no_save), Reply::Done(Err("browser.pick_failed")));
    }

    #[test]
    fn hovering_highlights_once_per_node_and_keeps_only_the_last_move() {
        let mut flow = Flow::default();
        let mut w = Wire::default();
        flow.hover(1.0, 1.0, &mut w.send());
        assert!(w.sent.is_empty(), "off: no highlight");
        flow.begin(&mut w.send());
        flow.hover(10.0, 10.0, &mut w.send());
        flow.hover(11.0, 11.0, &mut w.send());
        flow.hover(12.0, 12.0, &mut w.send());
        assert_eq!(w.methods().iter().filter(|m| **m == "DOM.getNodeForLocation").count(), 1);

        let r = flow.on_reply(3, &json!({ "id": 3, "result": { "backendNodeId": 7 } }), &mut w.send(), &no_save);
        assert_eq!(r, Reply::Consumed);
        assert_eq!(w.sent[3].0, "Overlay.highlightNode");
        assert_eq!(w.sent[3].1["backendNodeId"], 7);
        // El último movimiento pendiente sale ahora, y el mismo nodo no se vuelve a resaltar.
        assert_eq!(w.last(), ("DOM.getNodeForLocation", &location(12.0, 12.0)));
        flow.on_reply(5, &json!({ "id": 5, "result": { "backendNodeId": 7 } }), &mut w.send(), &no_save);
        assert_eq!(w.sent.len(), 5);

        flow.end(&mut w.send());
        assert_eq!(w.last().0, "Overlay.hideHighlight");
        flow.hover(1.0, 1.0, &mut w.send());
        assert_eq!(w.sent.len(), 6);
    }

    #[test]
    fn a_lost_page_drops_the_pending_read_and_stale_replies_are_not_mine() {
        let mut flow = Flow::default();
        let mut w = Wire::default();
        flow.pick_at(5.0, 5.0, &mut w.send());
        assert!(flow.reset());
        assert!(!flow.reset());
        let r = flow.on_reply(2, &json!({ "id": 2, "result": { "backendNodeId": 1 } }), &mut w.send(), &no_save);
        assert_eq!(r, Reply::NotMine);
    }

    #[test]
    fn the_screenshot_covers_the_visible_part_with_a_margin() {
        let view = BoxCss { w: 540.0, h: 700.0, ..Default::default() };
        let r = BoxCss { x: 4.0, y: -100.0, w: 900.0, h: 300.0 };
        let c = clip(r, view, (10.0, 20.0)).unwrap();
        assert_eq!(c, json!({ "x": 10.0, "y": 20.0, "width": 540.0, "height": 208.0, "scale": 1 }));
        assert_eq!(clip(BoxCss { x: 0.0, y: 800.0, w: 10.0, h: 10.0 }, view, (0.0, 0.0)), None);
    }

    #[test]
    fn html_is_cut_on_a_whole_character() {
        assert_eq!(trim_html("  <b>hola</b> ", 100), ("<b>hola</b>".into(), false));
        let (s, cut) = trim_html("<p>ñññ</p>", 5);
        assert!(cut);
        assert_eq!(s, "<p>ñ");
    }

    #[test]
    fn parse_rejects_non_elements_and_cleans_lines() {
        assert!(parse(&Value::Null).is_none());
        assert!(parse(&json!({ "selector": "" })).is_none());
        let mut v = element();
        v["text"] = json!("dos\nlíneas\u{7}");
        let (p, view, scroll) = parse(&v).unwrap();
        assert_eq!(p.text, "dos líneas");
        assert_eq!((view.w, view.h), (540.0, 700.0));
        assert_eq!(scroll, (0.0, 400.0));
    }

    #[test]
    fn the_prompt_puts_the_request_first_and_the_element_below() {
        let (mut p, _, _) = parse(&element()).unwrap();
        p.shot = Some(PathBuf::from("/datos/shot.png"));
        p.html_cut = true;
        let l = Labels {
            intro: "Elemento elegido en http://127.0.0.1:3000/:",
            selector: "Selector",
            size: "Tamaño",
            text: "Texto",
            shot: "Captura",
            styles: "Estilos",
            cut: "(HTML recortado)",
        };
        let out = prompt(&p, "  Que sea azul  ", &l);
        assert_eq!(
            out,
            "Que sea azul\n\nElemento elegido en http://127.0.0.1:3000/:\n- Selector: `main > button:nth-of-type(2)`\n\
             - Tamaño: 120×30 px\n- Texto: «Enviar»\n- Captura: /datos/shot.png\n\
             - Estilos: display: block; color: rgb(255, 255, 255)\n\n```html\n<button class=\"cta\">Enviar</button>\n```\n\
             (HTML recortado)"
        );
        p.text.clear();
        p.shot = None;
        p.styles.clear();
        assert!(prompt(&p, "", &l).starts_with("Elemento elegido"));
        assert!(!prompt(&p, "", &l).contains("Captura"));
    }

    fn base64_encode(b: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in b.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                if i <= c.len() {
                    s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }
}
