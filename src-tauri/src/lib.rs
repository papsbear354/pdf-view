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

#[derive(Default)]
struct Win {
    file: Option<PathBuf>,
    doc: Option<u32>,
    dirty: bool,
    force: bool,
    ready: bool,
    /// Fenster soll mit einem neuen, leeren Dokument starten
    blank: bool,
    /// Zusätzlich geöffnete PDFs (angehängte Seiten, Druckfassungen) – werden mit dem Fenster geschlossen
    extra: Vec<u32>,
}

struct AppState {
    pdf: Option<pdf::Worker>,
    pdf_error: Option<String>,
    wins: Mutex<HashMap<String, Win>>,
    settings: Mutex<Value>,
    selftest: bool,
    counter: Mutex<u32>,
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

fn new_window(app: &AppHandle, file: Option<PathBuf>, blank: bool) -> tauri::Result<WebviewWindow> {
    let s = app.state::<AppState>();
    let label = {
        let mut c = s.counter.lock().unwrap();
        *c += 1;
        format!("w{}", *c)
    };
    s.wins.lock().unwrap().insert(label.clone(), Win { file, blank, ..Default::default() });
    WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title("PDF Werkbank")
        .inner_size(1320.0, 900.0)
        .min_inner_size(420.0, 400.0)
        .visible(!s.selftest)
        .build()
}

/// Datei öffnen: in einem leeren Fenster, sonst in einem neuen
fn open_in_app(app: &AppHandle, path: PathBuf) {
    let s = app.state::<AppState>();
    let target = {
        let mut wins = s.wins.lock().unwrap();
        let free = wins.iter_mut().find(|(_, w)| w.file.is_none() && !w.dirty);
        free.map(|(label, w)| {
            w.file = Some(path.clone());
            (label.clone(), w.ready)
        })
    };
    match target {
        Some((label, ready)) => {
            if let Some(win) = app.get_webview_window(&label) {
                if ready {
                    let _ = win.emit_to(&label, "load", path.to_string_lossy().to_string());
                }
                let _ = win.set_focus();
            }
        }
        None => {
            let _ = new_window(app, Some(path), false);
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
}

#[tauri::command]
fn initial(app: AppHandle, window: Window, s: St) -> Initial {
    let (file, blank) = {
        let mut wins = s.wins.lock().unwrap();
        let w = wins.entry(window.label().to_string()).or_default();
        w.ready = true;
        (w.file.as_ref().map(|p| p.to_string_lossy().to_string()), std::mem::take(&mut w.blank))
    };
    Initial {
        file,
        blank,
        error: s.pdf_error.clone(),
        stamp_dir: stamp_dir(&app, &s).to_string_lossy().to_string(),
        settings: s.settings.lock().unwrap().clone(),
        platform: std::env::consts::OS,
        selftest: s.selftest,
        version: app.package_info().version.to_string(),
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

/// Schließt das bisherige Dokument eines Fensters samt Zusatz-PDFs und setzt das neue
fn replace_doc(s: &AppState, w: &pdf::Worker, label: &str, doc: u32, file: Option<PathBuf>) {
    let old = {
        let mut wins = s.wins.lock().unwrap();
        let win = wins.entry(label.to_string()).or_default();
        win.file = file;
        win.dirty = false;
        let mut old = std::mem::take(&mut win.extra);
        old.extend(win.doc.replace(doc));
        old
    };
    for o in old {
        w.close(o);
    }
}

#[tauri::command]
async fn doc_open(app: AppHandle, window: Window, s: St<'_>, path: String, password: Option<String>) -> Result<Opened, String> {
    let p = PathBuf::from(&path);
    let bytes = std::fs::read(&p).map_err(|e| file_error(&e))?;
    let w = worker(&s)?;
    let info = w.open(bytes, password).await?;
    replace_doc(&s, w, window.label(), info.doc, Some(p.clone()));
    remember(&app, &s, &p);
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let _ = window.set_title(&format!("{name} – PDF Werkbank"));
    Ok(Opened { doc: info.doc, name, path, pages: info.pages, signed: info.signed })
}

#[tauri::command]
async fn render(s: St<'_>, doc: u32, page: i32, width: i32, rot: Option<i32>) -> Result<Response, String> {
    Ok(Response::new(worker(&s)?.render(doc, page, width, rot.unwrap_or(0)).await?))
}

/// Neues, leeres Dokument (A4) – wird beim ersten Speichern per „Speichern unter“ abgelegt
#[tauri::command]
async fn doc_new(window: Window, s: St<'_>) -> Result<Opened, String> {
    let w = worker(&s)?;
    let bytes = w.blank(595.0, 842.0).await?;
    let info = w.open(bytes, None).await?;
    replace_doc(&s, w, window.label(), info.doc, None);
    let name = "Neues Dokument.pdf".to_string();
    let _ = window.set_title(&format!("{name} – PDF Werkbank"));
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
async fn doc_import(app: AppHandle, window: Window, s: St<'_>, path: Option<String>, password: Option<String>) -> Result<Option<Opened>, String> {
    let p = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let d = app.dialog().file().add_filter("PDF", &["pdf"]).set_title("PDF anhängen");
            match tauri::async_runtime::spawn_blocking(move || d.blocking_pick_file()).await.map_err(|e| e.to_string())?.and_then(|p| p.into_path().ok()) {
                Some(p) => p,
                None => return Ok(None),
            }
        }
    };
    let bytes = std::fs::read(&p).map_err(|e| file_error(&e))?;
    let info = worker(&s)?.open(bytes, password).await?;
    if let Some(w) = s.wins.lock().unwrap().get_mut(window.label()) {
        w.extra.push(info.doc);
    }
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(Some(Opened { doc: info.doc, name, path: p.to_string_lossy().to_string(), pages: info.pages, signed: info.signed }))
}

#[tauri::command]
async fn fields(s: St<'_>, doc: u32, page: i32, rot: Option<i32>) -> Result<Vec<pdf::Field>, String> {
    worker(&s)?.fields(doc, page, rot.unwrap_or(0)).await
}

fn edits(anns: Vec<pdf::Ann>, layout: Option<Vec<pdf::PageSpec>>, forms: Option<Vec<pdf::FormEdit>>) -> pdf::Edits {
    pdf::Edits { layout, anns, forms: forms.unwrap_or_default() }
}

/// Druckfassung mit allen Änderungen; die Oberfläche zeichnet die Seiten und ruft dann `print_now`
#[tauri::command]
async fn print_prepare(window: Window, s: St<'_>, anns: Vec<pdf::Ann>, layout: Option<Vec<pdf::PageSpec>>, forms: Option<Vec<pdf::FormEdit>>) -> Result<Opened, String> {
    let doc = s.wins.lock().unwrap().get(window.label()).and_then(|w| w.doc).ok_or("Kein Dokument geöffnet")?;
    let info = worker(&s)?.flatten(doc, edits(anns, layout, forms)).await?;
    if let Some(w) = s.wins.lock().unwrap().get_mut(window.label()) {
        w.extra.push(info.doc);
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
        w.extra.retain(|d| *d != doc);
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
async fn doc_save(app: AppHandle, window: Window, s: St<'_>, anns: Vec<pdf::Ann>, layout: Option<Vec<pdf::PageSpec>>, forms: Option<Vec<pdf::FormEdit>>, save_as: bool) -> Result<Option<SaveResult>, String> {
    let (doc, file) = {
        let wins = s.wins.lock().unwrap();
        let w = wins.get(window.label()).ok_or("Fenster unbekannt")?;
        (w.doc.ok_or("Kein Dokument geöffnet")?, w.file.clone())
    };
    let saved = worker(&s)?.save(doc, edits(anns, layout, forms)).await?;
    let target = if save_as || file.is_none() {
        let mut d = app.dialog().file().add_filter("PDF", &["pdf"]).set_file_name("Neues Dokument.pdf");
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
    {
        let mut wins = s.wins.lock().unwrap();
        if let Some(w) = wins.get_mut(window.label()) {
            w.file = Some(target.clone());
            w.dirty = false;
        }
    }
    remember(&app, &s, &target);
    let name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let _ = window.set_title(&format!("{name} – PDF Werkbank"));
    Ok(Some(SaveResult { name, path: target.to_string_lossy().to_string(), incremental: saved.incremental }))
}

#[tauri::command]
async fn open_dialog(app: AppHandle) -> Result<Option<String>, String> {
    let d = app.dialog().file().add_filter("PDF", &["pdf"]);
    let r = tauri::async_runtime::spawn_blocking(move || d.blocking_pick_file()).await.map_err(|e| e.to_string())?;
    Ok(r.and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().to_string()))
}

#[tauri::command]
fn open_new_window(app: AppHandle, path: Option<String>) -> Result<(), String> {
    let path_is_none = path.is_none();
    new_window(&app, path.map(PathBuf::from), path_is_none).map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_dirty(window: Window, s: St, dirty: bool) {
    if let Some(w) = s.wins.lock().unwrap().get_mut(window.label()) {
        w.dirty = dirty;
    }
    let t = window.title().unwrap_or_default();
    let t = t.trim_start_matches("• ");
    let _ = window.set_title(&if dirty { format!("• {t}") } else { t.to_string() });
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

#[tauri::command]
fn stamps_list(app: AppHandle, s: St) -> Result<Vec<Stamp>, String> {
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
async fn stamp_dir_choose(app: AppHandle, s: St<'_>) -> Result<Option<String>, String> {
    let d = app.dialog().file().set_title("Stempelordner wählen (z. B. Netzlaufwerk für alle)");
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
    if s.wins.lock().unwrap().values().any(|w| w.dirty) {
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
            initial, doc_open, doc_new, doc_import, fields, print_prepare, print_now, doc_close, recent_list, render, doc_save, open_dialog, open_new_window, set_dirty, close_now,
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
            });
            if !cfg!(target_os = "macos") || pdf_from_args().is_some() || selftest {
                new_window(&handle, pdf_from_args(), false)?;
            } else {
                // macOS: kurz warten, ob die Datei per „Öffnen mit“ kommt
                let h = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(350));
                    let h2 = h.clone();
                    let _ = h.run_on_main_thread(move || {
                        if h2.webview_windows().is_empty() {
                            let _ = new_window(&h2, None, false);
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
                let ask = s.wins.lock().unwrap().get(window.label()).is_some_and(|w| w.dirty && !w.force);
                if ask {
                    api.prevent_close();
                    let _ = window.emit_to(window.label(), "close-requested", ());
                }
            }
            if let WindowEvent::Destroyed = event {
                let s = window.state::<AppState>();
                let docs: Vec<u32> = s.wins.lock().unwrap().remove(window.label()).map(|w| w.doc.into_iter().chain(w.extra).collect()).unwrap_or_default();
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
