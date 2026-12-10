//! PDF Werkbank – App-Hülle: Fenster, Dateien, Stempelordner, Einstellungen.

pub mod pdf;

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{ipc::Response, AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

/// Ein Reiter = ein geöffnetes Dokument (Schlüssel: PDFium-Dokumentnummer)
struct Tab {
    doc: u32,
    name: String,
    file: Option<PathBuf>,
    dirty: bool,
    /// Zusätzlich geöffnete PDFs (angehängte Seiten, Druckfassungen) – werden mit dem Reiter geschlossen
    extra: Vec<u32>,
}
impl Tab {
    fn docs(&self) -> impl Iterator<Item = u32> + '_ {
        std::iter::once(self.doc).chain(self.extra.iter().copied())
    }
}

#[derive(Default)]
struct Win {
    tabs: Vec<Tab>,
    active: Option<u32>,
    force: bool,
    ready: bool,
    /// Beim Start zu öffnende Datei
    file: Option<PathBuf>,
    /// Fenster soll mit einem neuen, leeren Dokument starten
    blank: bool,
    /// Herübergezogener Reiter (Zustand der Oberfläche), den das neue Fenster übernimmt
    adopt: Option<Value>,
}
impl Win {
    fn tab(&mut self, doc: u32) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.doc == doc)
    }
    fn dirty(&self) -> bool {
        self.tabs.iter().any(|t| t.dirty)
    }
}

struct AppState {
    pdf: Option<pdf::Worker>,
    pdf_error: Option<String>,
    wins: Mutex<HashMap<String, Win>>,
    settings: Mutex<Value>,
    selftest: bool,
    counter: Mutex<u32>,
    /// Update-Prüfung läuft nur im ersten Fenster nach dem Start
    update_checked: Mutex<bool>,
}

type St<'a> = State<'a, AppState>;

fn worker<'a>(s: &'a AppState) -> Result<&'a pdf::Worker, String> {
    s.pdf.as_ref().ok_or_else(|| s.pdf_error.clone().unwrap_or_else(|| "PDFium fehlt".into()))
}

/* ---------- Einstellungen & Stempelordner ---------- */

fn settings_path(app: &AppHandle) -> PathBuf {
    app.path().app_config_dir().unwrap_or_else(|_| std::env::temp_dir()).join("einstellungen.json")
}
fn stamp_dir(app: &AppHandle, s: &AppState) -> PathBuf {
    let set = s.settings.lock().unwrap();
    match set.get("stampDir").and_then(|v| v.as_str()) {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir()).join("Stempel"),
    }
}
/// Merkt sich eine Datei in „Zuletzt geöffnet“ (höchstens 10)
fn remember(app: &AppHandle, s: &AppState, path: &Path) {
    let p = path.to_string_lossy().to_string();
    let v = {
        let mut set = s.settings.lock().unwrap();
        let mut list: Vec<Value> = set.get("recent").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        list.retain(|x| x.as_str() != Some(&p));
        list.insert(0, json!(p));
        list.truncate(10);
        set["recent"] = json!(list);
        set.clone()
    };
    save_settings(app, &v);
}
fn save_settings(app: &AppHandle, v: &Value) {
    let p = settings_path(app);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, serde_json::to_vec_pretty(v).unwrap_or_default());
}

/* ---------- Fenster ---------- */

/// Fensterplatz in logischen Pixeln: (x, y, Breite, Höhe)
type Rect = (f64, f64, f64, f64);

fn new_window(app: &AppHandle, win: Win, place: Option<Rect>) -> tauri::Result<WebviewWindow> {
    let s = app.state::<AppState>();
    let label = {
        let mut c = s.counter.lock().unwrap();
        *c += 1;
        format!("w{}", *c)
    };
    s.wins.lock().unwrap().insert(label.clone(), win);
    let mut b = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title("PDF Werkbank")
        .min_inner_size(420.0, 400.0)
        .visible(!s.selftest);
    b = match place {
        Some((x, y, w, h)) => b.position(x, y).inner_size(w, h),
        None => b.inner_size(1320.0, 900.0),
    };
    b.build()
}

/// Titel des Fensters = aktiver Reiter
fn retitle(app: &AppHandle, label: &str) {
    let s = app.state::<AppState>();
    let t = {
        let wins = s.wins.lock().unwrap();
        wins.get(label).and_then(|w| {
            let a = w.active?;
            w.tabs.iter().find(|t| t.doc == a).map(|t| (t.name.clone(), t.dirty))
        })
    };
    let title = match t {
        Some((n, d)) => format!("{}{n} – PDF Werkbank", if d { "• " } else { "" }),
        None => "PDF Werkbank".into(),
    };
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.set_title(&title);
    }
}

/// Dateien, die macOS beim Start schickt, bevor die App eingerichtet ist
static EARLY_FILES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Datei öffnen (macOS „Öffnen mit“): als Reiter im vordersten Fenster, sonst in einem neuen
fn open_in_app(app: &AppHandle, path: PathBuf) {
    // Noch nicht eingerichtet (Kaltstart per „Öffnen mit“): merken, setup() öffnet sie
    let Some(s) = app.try_state::<AppState>() else {
        EARLY_FILES.lock().unwrap().push(path);
        return;
    };
    let ready: Vec<String> = s.wins.lock().unwrap().iter().filter(|(_, w)| w.ready).map(|(l, _)| l.clone()).collect();
    let target = ready.iter().find(|l| app.get_webview_window(l).is_some_and(|w| w.is_focused().unwrap_or(false))).or(ready.first()).cloned();
    match target.and_then(|l| app.get_webview_window(&l)) {
        Some(win) => {
            let _ = win.emit_to(win.label(), "load", path.to_string_lossy().to_string());
            let _ = win.set_focus();
        }
        None => {
            let pending = s.wins.lock().unwrap().iter_mut().find(|(_, w)| !w.ready && w.file.is_none() && w.adopt.is_none()).map(|(_, w)| w.file = Some(path.clone())).is_some();
            if !pending {
                let _ = new_window(app, Win { file: Some(path), ..Default::default() }, None);
            }
        }
    }
}

fn pdf_from_args() -> Option<PathBuf> {
    std::env::args().skip(1).map(PathBuf::from).find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) && p.is_file())
}

fn file_error(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        PermissionDenied => "Die Datei ist schreibgeschützt oder von einem anderen Programm gesperrt.".into(),
        NotFound => "Die Datei gibt es nicht mehr (verschoben oder gelöscht?).".into(),
        _ => e.to_string(),
    }
}

/// Schreibt in DIESELBE Datei (kein Umbenennen, kein Ersetzen) – so erkennt DocuWare die Änderung
fn write_in_place(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
    f.set_len(0)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/* ---------- Befehle für die Oberfläche ---------- */

#[derive(Serialize)]
struct Initial {
    file: Option<String>,
    blank: bool,
    error: Option<String>,
    stamp_dir: String,
    settings: Value,
    platform: &'static str,
    selftest: bool,
    version: String,
    adopt: Option<Value>,
    check_update: bool,
}

#[tauri::command]
fn initial(app: AppHandle, window: Window, s: St) -> Initial {
    let (file, blank, adopt) = {
        let mut wins = s.wins.lock().unwrap();
        let w = wins.entry(window.label().to_string()).or_default();
        w.ready = true;
        (w.file.take().map(|p| p.to_string_lossy().to_string()), std::mem::take(&mut w.blank), w.adopt.take())
    };
    retitle(&app, window.label());
    let check_update = !std::mem::replace(&mut *s.update_checked.lock().unwrap(), true);
    Initial {
        check_update,
        file,
        blank,
        error: s.pdf_error.clone().or_else(|| s.pdf.as_ref().and_then(|w| w.error())),
        stamp_dir: stamp_dir(&app, &s).to_string_lossy().to_string(),
        settings: s.settings.lock().unwrap().clone(),
        platform: std::env::consts::OS,
        selftest: s.selftest,
        version: app.package_info().version.to_string(),
        adopt,
    }
}

#[derive(Serialize)]
struct Opened {
    doc: u32,
    name: String,
    path: String,
    pages: Vec<pdf::PageSize>,
    signed: bool,
}

/// Neuer Reiter im Fenster, wird aktiv
fn add_tab(app: &AppHandle, label: &str, doc: u32, name: &str, file: Option<PathBuf>) {
    let s = app.state::<AppState>();
    {
        let mut wins = s.wins.lock().unwrap();
        let win = wins.entry(label.to_string()).or_default();
        win.tabs.push(Tab { doc, name: name.to_string(), file, dirty: false, extra: vec![] });
        win.active = Some(doc);
    }
    retitle(app, label);
}

#[tauri::command]
async fn doc_open(app: AppHandle, window: Window, s: St<'_>, path: String, password: Option<String>) -> Result<Opened, String> {
    let p = PathBuf::from(&path);
    let bytes = std::fs::read(&p).map_err(|e| file_error(&e))?;
    let w = worker(&s)?;
    let info = w.open(bytes, password).await?;
    remember(&app, &s, &p);
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    add_tab(&app, window.label(), info.doc, &name, Some(p.clone()));
    Ok(Opened { doc: info.doc, name, path, pages: info.pages, signed: info.signed })
}

#[tauri::command]
async fn render(s: St<'_>, doc: u32, page: i32, width: i32, rot: Option<i32>) -> Result<Response, String> {
    Ok(Response::new(worker(&s)?.render(doc, page, width, rot.unwrap_or(0)).await?))
}

/// Neues, leeres Dokument (A4) – wird beim ersten Speichern per „Speichern unter“ abgelegt
#[tauri::command]
async fn doc_new(app: AppHandle, window: Window, s: St<'_>) -> Result<Opened, String> {
    let w = worker(&s)?;
    let bytes = w.blank(595.0, 842.0).await?;
    let info = w.open(bytes, None).await?;
    let name = "Neues Dokument.pdf".to_string();
    add_tab(&app, window.label(), info.doc, &name, None);
    Ok(Opened { doc: info.doc, name, path: String::new(), pages: info.pages, signed: false })
}

#[derive(Serialize)]
struct SaveResult {
    name: String,
    path: String,
    incremental: bool,
}

/// PDF zum Anhängen öffnen (Dialog, wenn kein Pfad); die Seiten landen beim Speichern im Dokument
#[tauri::command]
async fn doc_import(app: AppHandle, window: Window, s: St<'_>, tab: u32, path: Option<String>, password: Option<String>) -> Result<Option<Opened>, String> {
    let p = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let d = app.dialog().file().set_parent(&window).add_filter("PDF", &["pdf"]).set_title("PDF anhängen");
            match tauri::async_runtime::spawn_blocking(move || d.blocking_pick_file()).await.map_err(|e| e.to_string())?.and_then(|p| p.into_path().ok()) {
                Some(p) => p,
                None => return Ok(None),
            }
        }
    };
    let bytes = std::fs::read(&p).map_err(|e| file_error(&e))?;
    let info = worker(&s)?.open(bytes, password).await?;
    if let Some(t) = s.wins.lock().unwrap().get_mut(window.label()).and_then(|w| w.tab(tab)) {
        t.extra.push(info.doc);
    }
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(Some(Opened { doc: info.doc, name, path: p.to_string_lossy().to_string(), pages: info.pages, signed: info.signed }))
}

#[tauri::command]
async fn fields(s: St<'_>, doc: u32, page: i32, rot: Option<i32>) -> Result<Vec<pdf::Field>, String> {
    worker(&s)?.fields(doc, page, rot.unwrap_or(0)).await
}

/// Text einer Seite (zum Markieren und Kopieren)
#[tauri::command]
async fn page_text(s: St<'_>, doc: u32, page: i32, rot: Option<i32>) -> Result<Vec<pdf::TextRun>, String> {
    worker(&s)?.text(doc, page, rot.unwrap_or(0)).await
}

fn edits(anns: Vec<pdf::Ann>, layout: Option<Vec<pdf::PageSpec>>, forms: Option<Vec<pdf::FormEdit>>) -> pdf::Edits {
    pdf::Edits { layout, anns, forms: forms.unwrap_or_default() }
}

/// Druckfassung mit allen Änderungen; die Oberfläche zeichnet die Seiten und ruft dann `print_now`
#[tauri::command]
async fn print_prepare(window: Window, s: St<'_>, tab: u32, anns: Vec<pdf::Ann>, layout: Option<Vec<pdf::PageSpec>>, forms: Option<Vec<pdf::FormEdit>>) -> Result<Opened, String> {
    let info = worker(&s)?.flatten(tab, edits(anns, layout, forms)).await?;
    if let Some(t) = s.wins.lock().unwrap().get_mut(window.label()).and_then(|w| w.tab(tab)) {
        t.extra.push(info.doc);
    }
    Ok(Opened { doc: info.doc, name: String::new(), path: String::new(), pages: info.pages, signed: false })
}

#[tauri::command]
fn print_now(webview: tauri::Webview) -> Result<(), String> {
    webview.print().map_err(|e| e.to_string())
}

#[tauri::command]
fn doc_close(window: Window, s: St, doc: u32) {
    if let Some(w) = s.wins.lock().unwrap().get_mut(window.label()) {
        for t in &mut w.tabs {
            t.extra.retain(|d| *d != doc);
        }
    }
    if let Some(w) = s.pdf.as_ref() {
        w.close(doc);
    }
}

#[derive(Serialize)]
struct Recent {
    path: String,
    name: String,
}

#[tauri::command]
fn recent_list(s: St) -> Vec<Recent> {
    let set = s.settings.lock().unwrap();
    set.get("recent")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .filter(|p| Path::new(p).is_file())
                .map(|p| Recent { path: p.to_string(), name: Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() })
                .collect()
        })
        .unwrap_or_default()
}

#[tauri::command]
async fn doc_save(app: AppHandle, window: Window, s: St<'_>, tab: u32, anns: Vec<pdf::Ann>, layout: Option<Vec<pdf::PageSpec>>, forms: Option<Vec<pdf::FormEdit>>, save_as: bool) -> Result<Option<SaveResult>, String> {
    let (doc, file) = {
        let mut wins = s.wins.lock().unwrap();
        let t = wins.get_mut(window.label()).and_then(|w| w.tab(tab)).ok_or("Kein Dokument geöffnet")?;
        (t.doc, t.file.clone())
    };
    let saved = worker(&s)?.save(doc, edits(anns, layout, forms)).await?;
    let target = if save_as || file.is_none() {
        let mut d = app.dialog().file().set_parent(&window).add_filter("PDF", &["pdf"]).set_file_name("Neues Dokument.pdf");
        if let Some(f) = &file {
            if let Some(n) = f.file_name() {
                d = d.set_file_name(n.to_string_lossy());
            }
            if let Some(dir) = f.parent() {
                d = d.set_directory(dir);
            }
        }
        match tauri::async_runtime::spawn_blocking(move || d.blocking_save_file()).await.map_err(|e| e.to_string())? {
            Some(fp) => fp.into_path().map_err(|e| e.to_string())?,
            None => return Ok(None),
        }
    } else {
        file.unwrap()
    };
    if target.exists() {
        write_in_place(&target, &saved.bytes).map_err(|e| file_error(&e))?;
    } else {
        std::fs::write(&target, &saved.bytes).map_err(|e| file_error(&e))?;
    }
    remember(&app, &s, &target);
    let name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if let Some(t) = s.wins.lock().unwrap().get_mut(window.label()).and_then(|w| w.tab(tab)) {
        t.file = Some(target.clone());
        t.name = name.clone();
        t.dirty = false;
    }
    retitle(&app, window.label());
    Ok(Some(SaveResult { name, path: target.to_string_lossy().to_string(), incremental: saved.incremental }))
}

#[tauri::command]
// Dialog gehört zum Fenster – sonst kann er unter Windows dahinter aufgehen
async fn open_dialog(app: AppHandle, window: Window) -> Result<Option<String>, String> {
    let d = app.dialog().file().set_parent(&window).add_filter("PDF", &["pdf"]);
    let r = tauri::async_runtime::spawn_blocking(move || d.blocking_pick_file()).await.map_err(|e| e.to_string())?;
    Ok(r.and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().to_string()))
}

#[tauri::command]
fn open_new_window(app: AppHandle, path: Option<String>) -> Result<(), String> {
    let blank = path.is_none();
    new_window(&app, Win { file: path.map(PathBuf::from), blank, ..Default::default() }, None).map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_dirty(app: AppHandle, window: Window, s: St, tab: u32, dirty: bool) {
    if let Some(t) = s.wins.lock().unwrap().get_mut(window.label()).and_then(|w| w.tab(tab)) {
        t.dirty = dirty;
    }
    retitle(&app, window.label());
}

#[tauri::command]
fn tab_activate(app: AppHandle, window: Window, s: St, tab: u32) {
    if let Some(w) = s.wins.lock().unwrap().get_mut(window.label()) {
        if w.tabs.iter().any(|t| t.doc == tab) {
            w.active = Some(tab);
        }
    }
    retitle(&app, window.label());
}

/// Reiter schließen: Dokument und seine Zusatz-PDFs freigeben
#[tauri::command]
fn tab_close(app: AppHandle, window: Window, s: St, tab: u32) {
    let docs: Vec<u32> = {
        let mut wins = s.wins.lock().unwrap();
        let Some(w) = wins.get_mut(window.label()) else { return };
        let Some(i) = w.tabs.iter().position(|t| t.doc == tab) else { return };
        let t = w.tabs.remove(i);
        if w.active == Some(tab) {
            w.active = None;
        }
        t.docs().collect()
    };
    if let Some(wk) = s.pdf.as_ref() {
        for d in docs {
            wk.close(d);
        }
    }
    retitle(&app, window.label());
}

/// Bildschirm-Arbeitsfläche (ohne Dock/Taskleiste) eines Monitors in logischen Pixeln
fn work_area(m: &tauri::Monitor) -> Rect {
    let (a, f) = (m.work_area(), m.scale_factor());
    (a.position.x as f64 / f, a.position.y as f64 / f, a.size.width as f64 / f, a.size.height as f64 / f)
}

/// Reiter in ein anderes Fenster verschieben: auf das Fenster unter dem Mauszeiger (`drop`),
/// sonst in ein neues – das dann neben das bisherige gestellt wird, zum Vergleichen.
#[tauri::command]
fn tab_move(app: AppHandle, window: Window, s: St, tab: u32, state: Value, drop: bool) -> Result<String, String> {
    let src = window.label().to_string();
    let cursor = app.cursor_position().ok();
    let under = |label: &str| -> bool {
        let (Some(c), Some(w)) = (cursor, app.get_webview_window(label)) else { return false };
        if !w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(false) {
            return false;
        }
        let (Ok(p), Ok(sz)) = (w.outer_position(), w.outer_size()) else { return false };
        c.x >= p.x as f64 && c.x < p.x as f64 + sz.width as f64 && c.y >= p.y as f64 && c.y < p.y as f64 + sz.height as f64
    };
    let (target, count) = {
        let wins = s.wins.lock().unwrap();
        let target = if drop { wins.iter().filter(|(l, w)| **l != src && w.ready).map(|(l, _)| l.clone()).find(|l| under(l)) } else { None };
        (target, wins.get(&src).map(|w| w.tabs.len()).unwrap_or(0))
    };
    if target.is_none() && count < 2 {
        return Ok("stay".into());
    }
    let t = {
        let mut wins = s.wins.lock().unwrap();
        let w = wins.get_mut(&src).ok_or("Fenster unbekannt")?;
        let i = w.tabs.iter().position(|t| t.doc == tab).ok_or("Reiter unbekannt")?;
        if w.active == Some(tab) {
            w.active = None;
        }
        w.tabs.remove(i)
    };
    if let Some(l) = target {
        {
            let mut wins = s.wins.lock().unwrap();
            let w = wins.get_mut(&l).ok_or("Fenster unbekannt")?;
            w.tabs.push(t);
            w.active = Some(tab);
        }
        if let Some(w) = app.get_webview_window(&l) {
            let _ = w.emit_to(&l, "tab-adopt", state);
            let _ = w.set_focus();
        }
        retitle(&app, &l);
        if count == 1 {
            if let Some(w) = s.wins.lock().unwrap().get_mut(&src) {
                w.force = true;
            }
            let _ = window.close();
        } else {
            retitle(&app, &src);
        }
        return Ok("moved".into());
    }
    // Neues Fenster in derselben Größe: dort, wo der Reiter losgelassen wurde, sonst leicht versetzt
    let f = window.scale_factor().unwrap_or(1.0);
    let size = window.inner_size().map(|z| (z.width as f64 / f, z.height as f64 / f)).unwrap_or((1320.0, 900.0));
    let pos = window.outer_position().map(|p| (p.x as f64 / f, p.y as f64 / f)).unwrap_or((80.0, 80.0));
    let (mut x, mut y) = match (drop, cursor) {
        (true, Some(c)) => (c.x / f - 140.0, c.y / f - 20.0),
        _ => (pos.0 + 40.0, pos.1 + 40.0),
    };
    // nicht ganz aus dem sichtbaren Bereich hinaus
    if let Some(m) = cursor.and_then(|c| app.monitor_from_point(c.x, c.y).ok().flatten()).or_else(|| window.current_monitor().ok().flatten()) {
        let (mx, my, mw, mh) = work_area(&m);
        x = x.clamp(mx, (mx + mw - 200.0).max(mx));
        y = y.clamp(my, (my + mh - 120.0).max(my));
    }
    let place = Some((x, y, size.0, size.1));
    new_window(&app, Win { tabs: vec![t], active: Some(tab), adopt: Some(state), ..Default::default() }, place).map_err(|e| e.to_string())?;
    retitle(&app, &src);
    Ok("moved".into())
}

#[tauri::command]
fn close_now(window: Window, s: St) {
    if let Some(w) = s.wins.lock().unwrap().get_mut(window.label()) {
        w.force = true;
    }
    let _ = window.close();
}

#[derive(Serialize)]
struct Stamp {
    id: String,
    name: String,
    src: String,
}

// async: läuft im Hintergrund, große Bilder oder ein Netzlaufwerk blockieren das Fenster nicht
#[tauri::command]
async fn stamps_list(app: AppHandle, s: St<'_>) -> Result<Vec<Stamp>, String> {
    let dir = stamp_dir(&app, &s);
    std::fs::create_dir_all(&dir).map_err(|_| format!("Stempelordner nicht erreichbar: {}", dir.display()))?;
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.to_lowercase().ends_with(".png"))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names
        .into_iter()
        .filter_map(|n| {
            let b = std::fs::read(dir.join(&n)).ok()?;
            Some(Stamp {
                name: n[..n.len() - 4].to_string(),
                src: format!("data:image/png;base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b)),
                id: n,
            })
        })
        .collect())
}

#[tauri::command]
fn stamp_add(app: AppHandle, s: St, name: String, png: String) -> Result<String, String> {
    let dir = stamp_dir(&app, &s);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let base: String = name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { ' ' } else { c }).collect::<String>().trim().chars().take(80).collect();
    let base = if base.is_empty() { "Stempel".to_string() } else { base };
    let mut n = format!("{base}.png");
    let mut i = 2;
    while dir.join(&n).exists() {
        n = format!("{base} ({i}).png");
        i += 1;
    }
    let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, png.split(',').last().unwrap_or("")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(&n), raw).map_err(|e| e.to_string())?;
    Ok(n)
}

/// Verschiebt einen Stempel in den Unterordner „Entfernt“ (nichts geht verloren)
#[tauri::command]
fn stamp_remove(app: AppHandle, s: St, id: String) -> Result<(), String> {
    let dir = stamp_dir(&app, &s);
    let name = Path::new(&id).file_name().ok_or("Ungültiger Name")?;
    let bin = dir.join("Entfernt");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    std::fs::rename(dir.join(name), bin.join(name)).map_err(|e| e.to_string())
}

#[tauri::command]
async fn stamp_dir_choose(app: AppHandle, window: Window, s: St<'_>) -> Result<Option<String>, String> {
    let d = app.dialog().file().set_parent(&window).set_title("Stempelordner wählen (z. B. Netzlaufwerk für alle)");
    let r = tauri::async_runtime::spawn_blocking(move || d.blocking_pick_folder()).await.map_err(|e| e.to_string())?;
    let Some(p) = r.and_then(|p| p.into_path().ok()) else { return Ok(None) };
    let v = {
        let mut set = s.settings.lock().unwrap();
        set["stampDir"] = json!(p.to_string_lossy());
        set.clone()
    };
    save_settings(&app, &v);
    Ok(Some(p.to_string_lossy().to_string()))
}

#[tauri::command]
fn stamp_dir_open(app: AppHandle, s: St) -> Result<(), String> {
    let dir = stamp_dir(&app, &s);
    let _ = std::fs::create_dir_all(&dir);
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn settings_set(app: AppHandle, s: St, patch: Value) {
    let v = {
        let mut set = s.settings.lock().unwrap();
        if let (Some(obj), Some(p)) = (set.as_object_mut(), patch.as_object()) {
            for (k, val) in p {
                obj.insert(k.clone(), val.clone());
            }
        }
        set.clone()
    };
    save_settings(&app, &v);
}

/// Selbsttest: Oberfläche meldet ihr Ergebnis, der Kern prüft die gespeicherte Datei nach
#[tauri::command]
async fn selftest_done(app: AppHandle, s: St<'_>, result: Value, path: Option<String>) -> Result<(), String> {
    let mut r = result;
    if let Some(p) = path {
        match std::fs::read(&p) {
            Ok(b) => match worker(&s)?.open(b, None).await {
                Ok(i) => r["reopened_pages"] = json!(i.pages.len()),
                Err(e) => { r["ok"] = json!(false); r["error"] = json!(e); }
            },
            Err(e) => { r["ok"] = json!(false); r["error"] = json!(e.to_string()); }
        }
    }
    println!("SELFTEST {r}");
    let ok = r["ok"].as_bool().unwrap_or(false);
    app.exit(if ok { 0 } else { 1 });
    Ok(())
}

/* ---------- Updates (über GitHub-Releases, signiert) ---------- */

#[derive(Serialize)]
struct UpdateInfo {
    version: String,
    current: String,
    notes: Option<String>,
}

#[tauri::command]
async fn update_check(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let u = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| format!("Update-Prüfung fehlgeschlagen: {e}"))?;
    Ok(u.map(|u| UpdateInfo { version: u.version.clone(), current: u.current_version.clone(), notes: u.body.clone() }))
}

/// Lädt das Update, prüft die Signatur, installiert und startet neu
#[tauri::command]
async fn update_install(app: AppHandle, window: Window, s: St<'_>) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;
    if s.wins.lock().unwrap().values().any(|w| w.dirty()) {
        return Err("Bitte zuerst alle geöffneten Dokumente speichern oder schließen.".into());
    }
    let u = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?.ok_or("Kein Update verfügbar")?;
    let mut got: u64 = 0;
    let label = window.label().to_string();
    u.download_and_install(
        |chunk, total| {
            got += chunk as u64;
            let _ = window.emit_to(&label, "update-progress", json!({ "got": got, "total": total }));
        },
        || {},
    )
    .await
    .map_err(|e| format!("Update fehlgeschlagen: {e}"))?;
    app.restart();
}

/* ---------- Start ---------- */

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let selftest = std::env::args().any(|a| a == "--selftest");
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            initial, doc_open, doc_new, doc_import, fields, page_text, print_prepare, print_now, doc_close, recent_list, render, doc_save, open_dialog, open_new_window, set_dirty, close_now,
            tab_activate, tab_close, tab_move,
            stamps_list, stamp_add, stamp_remove, stamp_dir_choose, stamp_dir_open, settings_set, selftest_done, update_check, update_install
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            // PDFium suchen: im App-Paket, sonst im Projektordner (Entwicklung)
            let candidates = [
                app.path().resource_dir().ok().map(|d| pdf::lib_in(&d.join("pdfium"))),
                Some(pdf::lib_in(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("pdfium"))),
            ];
            let lib = candidates.into_iter().flatten().find(|p| p.exists());
            let (worker, err) = match lib {
                Some(p) => match pdf::Worker::start(p) {
                    Ok(w) => (Some(w), None),
                    Err(e) => (None, Some(e)),
                },
                None => (None, Some("Die PDF-Bibliothek (PDFium) fehlt im Programmordner.".into())),
            };
            let mut settings: Value = std::fs::read(settings_path(&handle)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}));
            if selftest {
                settings = json!({ "stampDir": std::env::temp_dir().join("werkbank-selftest-stempel").to_string_lossy() });
            }
            app.manage(AppState {
                pdf: worker,
                pdf_error: err,
                wins: Mutex::new(HashMap::new()),
                settings: Mutex::new(settings),
                selftest,
                counter: Mutex::new(0),
                update_checked: Mutex::new(false),
            });
            let early: Vec<PathBuf> = std::mem::take(&mut *EARLY_FILES.lock().unwrap());
            if !early.is_empty() {
                for p in early {
                    open_in_app(&handle, p);
                }
            } else if !cfg!(target_os = "macos") || pdf_from_args().is_some() || selftest {
                new_window(&handle, Win { file: pdf_from_args(), ..Default::default() }, None)?;
            } else {
                // macOS: kurz warten, ob die Datei per „Öffnen mit“ kommt
                let h = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(350));
                    let h2 = h.clone();
                    let _ = h.run_on_main_thread(move || {
                        if h2.webview_windows().is_empty() {
                            let _ = new_window(&h2, Win::default(), None);
                        }
                    });
                });
            }
            if selftest {
                let h = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    println!("SELFTEST {{\"ok\":false,\"error\":\"Zeitüberschreitung\"}}");
                    h.exit(2);
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let s = window.state::<AppState>();
                let ask = s.wins.lock().unwrap().get(window.label()).is_some_and(|w| w.dirty() && !w.force);
                if ask {
                    api.prevent_close();
                    let _ = window.emit_to(window.label(), "close-requested", ());
                }
            }
            if let WindowEvent::Destroyed = event {
                let s = window.state::<AppState>();
                let docs: Vec<u32> = s.wins.lock().unwrap().remove(window.label()).map(|w| w.tabs.iter().flat_map(|t| t.docs()).collect()).unwrap_or_default();
                if let Some(w) = s.pdf.as_ref() {
                    for d in docs {
                        w.close(d);
                    }
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("PDF Werkbank konnte nicht starten");

    app.run(|handle, event| {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let RunEvent::Opened { urls } = &event {
            for u in urls {
                if let Ok(p) = u.to_file_path() {
                    open_in_app(handle, p);
                }
            }
        }
        let _ = (handle, &event);
    });
}
