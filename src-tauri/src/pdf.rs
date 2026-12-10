//! PDF-Kern: PDFium öffnet, zeichnet und speichert.
//!
//! PDFium ist nicht thread-sicher, deshalb läuft alles in EINEM Arbeits-Thread.
//! Die Tauri-Befehle schicken Aufträge per Kanal dorthin und warten auf die Antwort.

use pdfium_render::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::os::raw::{c_int, c_ulong, c_void};
use std::path::Path;
use std::sync::mpsc;
use tokio::sync::oneshot;

/* ---------- Datentypen zwischen Oberfläche und Kern ---------- */

#[derive(Serialize, Clone)]
pub struct PageSize {
    pub w: f32,
    pub h: f32,
}

#[derive(Serialize)]
pub struct OpenInfo {
    pub doc: u32,
    pub pages: Vec<PageSize>,
    pub signed: bool,
}

/// Eine Anmerkung, wie sie die Oberfläche anlegt. Koordinaten in Punkt (1/72 Zoll),
/// gemessen von links oben auf der Seite, so wie sie angezeigt wird (Drehung inklusive).
#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Ann {
    Text { page: i32, x: f64, y: f64, size: f64, color: String, text: String },
    Img { page: i32, x: f64, y: f64, w: f64, h: f64, png: String },
    /// Umriss eines Stiftstrichs (Polygon), fertig berechnet von der Oberfläche.
    /// `opacity` < 1 und `multiply` für Textmarker.
    Ink {
        page: i32,
        color: String,
        outline: Vec<[f64; 2]>,
        #[serde(default = "one")]
        opacity: f64,
        #[serde(default)]
        multiply: bool,
    },
    /// Formen (Pfeil, Rechteck, Kreis, Haken …) als Linienzüge mit runder Kontur
    Shape { page: i32, color: String, width: f64, lines: Vec<Vec<[f64; 2]>> },
}
fn one() -> f64 {
    1.0
}

/// Seitenaufbau beim Speichern: Originalseite (mit Zusatzdrehung in Vierteln) oder neue leere Seite
#[derive(Deserialize, Debug, Clone)]
pub struct PageSpec {
    pub orig: Option<i32>,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub rot: i32,
    /// Seite stammt aus einem anderen geöffneten PDF (angehängt)
    #[serde(default)]
    pub src: Option<u32>,
}

/// Ein Formularfeld, Rechteck in Anzeige-Punkten (links, oben, Breite, Höhe)
/// Ein Textstück der Seite (meist eine Zeile) mit Lage in Seitenpunkten: [x, y, Breite, Höhe]
#[derive(Serialize, Debug)]
pub struct TextRun {
    pub t: String,
    pub r: [f64; 4],
}

#[derive(Serialize, Debug)]
pub struct Field {
    pub idx: i32,
    pub kind: &'static str,
    pub name: String,
    pub value: String,
    pub checked: bool,
    pub options: Vec<String>,
    pub sel: i32,
    pub multiline: bool,
    pub readonly: bool,
    pub rect: [f64; 4],
}

/// Geänderter Feldwert; `page` ist der Seitenindex im gespeicherten Dokument
#[derive(Deserialize, Debug, Clone)]
pub struct FormEdit {
    pub page: i32,
    pub idx: i32,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub sel: Option<i32>,
}

/// Alles, was beim Speichern (oder Drucken) ins PDF geschrieben wird
#[derive(Debug, Clone, Default)]
pub struct Edits {
    pub layout: Option<Vec<PageSpec>>,
    pub anns: Vec<Ann>,
    pub forms: Vec<FormEdit>,
}

impl Ann {
    fn page(&self) -> i32 {
        match self {
            Ann::Text { page, .. } | Ann::Img { page, .. } | Ann::Ink { page, .. } | Ann::Shape { page, .. } => *page,
        }
    }
}

#[derive(Serialize)]
pub struct Saved {
    #[serde(skip)]
    pub bytes: Vec<u8>,
    pub incremental: bool,
}

/* ---------- Arbeits-Thread ---------- */

enum Job {
    Open(Vec<u8>, Option<String>, oneshot::Sender<Result<OpenInfo, String>>),
    Render(u32, i32, i32, i32, oneshot::Sender<Result<Vec<u8>, String>>),
    Fields(u32, i32, i32, oneshot::Sender<Result<Vec<Field>, String>>),
    Text(u32, i32, i32, oneshot::Sender<Result<Vec<TextRun>, String>>),
    Save(u32, Edits, oneshot::Sender<Result<Saved, String>>),
    Flatten(u32, Edits, oneshot::Sender<Result<OpenInfo, String>>),
    Blank(f64, f64, oneshot::Sender<Result<Vec<u8>, String>>),
    Close(u32),
}

#[derive(Clone)]
pub struct Worker {
    tx: mpsc::Sender<Job>,
    /// Ergebnis des Ladens von PDFium; wird erst bei Bedarf abgewartet
    ready: std::sync::Arc<std::sync::Mutex<(Option<mpsc::Receiver<Result<(), String>>>, Option<String>)>>,
}

impl Worker {
    pub fn start(lib_path: std::path::PathBuf) -> Result<Worker, String> {
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("pdfium".into())
            .spawn(move || {
                let lib = match Pdfium::bind_to_library(&lib_path) {
                    Ok(l) => l,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("PDFium nicht gefunden ({}): {e:?}", lib_path.display())));
                        return;
                    }
                };
                unsafe { lib.FPDF_InitLibrary() };
                let _ = ready_tx.send(Ok(()));
                let mut core = Core { lib: lib.as_ref(), docs: HashMap::new(), next: 1 };
                for job in rx {
                    match job {
                        Job::Open(b, pw, r) => { let _ = r.send(core.open(b, pw)); }
                        Job::Render(d, p, w, rot, r) => { let _ = r.send(core.render(d, p, w, rot)); }
                        Job::Fields(d, p, rot, r) => { let _ = r.send(core.fields(d, p, rot)); }
                        Job::Text(d, p, rot, r) => { let _ = r.send(core.text(d, p, rot)); }
                        Job::Save(d, e, r) => { let _ = r.send(core.save(d, &e)); }
                        Job::Flatten(d, e, r) => { let _ = r.send(core.flatten(d, &e)); }
                        Job::Blank(w, h, r) => { let _ = r.send(core.blank(w, h)); }
                        Job::Close(d) => core.close(d),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        // Nicht warten: PDFium lädt, während das Fenster aufgebaut wird
        Ok(Worker { tx, ready: std::sync::Arc::new(std::sync::Mutex::new((Some(ready_rx), None))) })
    }

    /// Fehler beim Laden von PDFium (wartet beim ersten Aufruf, bis PDFium geladen ist)
    pub fn error(&self) -> Option<String> {
        let mut g = self.ready.lock().unwrap();
        if let Some(rx) = g.0.take() {
            g.1 = match rx.recv() {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e),
                Err(e) => Some(e.to_string()),
            };
        }
        g.1.clone()
    }

    async fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<Result<T, String>>) -> Job) -> Result<T, String> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(make(tx)).map_err(|_| self.error().unwrap_or_else(|| "PDF-Kern läuft nicht".to_string()))?;
        rx.await.map_err(|_| "PDF-Kern antwortet nicht".to_string())?
    }
    pub async fn open(&self, bytes: Vec<u8>, password: Option<String>) -> Result<OpenInfo, String> {
        self.ask(|r| Job::Open(bytes, password, r)).await
    }
    pub async fn fields(&self, doc: u32, page: i32, rot: i32) -> Result<Vec<Field>, String> {
        self.ask(|r| Job::Fields(doc, page, rot, r)).await
    }
    pub async fn text(&self, doc: u32, page: i32, rot: i32) -> Result<Vec<TextRun>, String> {
        self.ask(|r| Job::Text(doc, page, rot, r)).await
    }
    /// Druckfassung: alle Änderungen eingearbeitet, als eigenes (temporäres) Dokument geöffnet
    pub async fn flatten(&self, doc: u32, edits: Edits) -> Result<OpenInfo, String> {
        self.ask(|r| Job::Flatten(doc, edits, r)).await
    }
    pub async fn render(&self, doc: u32, page: i32, width: i32, rot: i32) -> Result<Vec<u8>, String> {
        self.ask(|r| Job::Render(doc, page, width, rot, r)).await
    }
    pub async fn save(&self, doc: u32, edits: Edits) -> Result<Saved, String> {
        self.ask(|r| Job::Save(doc, edits, r)).await
    }
    pub async fn blank(&self, w: f64, h: f64) -> Result<Vec<u8>, String> {
        self.ask(|r| Job::Blank(w, h, r)).await
    }
    pub fn close(&self, doc: u32) {
        let _ = self.tx.send(Job::Close(doc));
    }
}

/* ---------- Kern (läuft nur im Arbeits-Thread) ---------- */

struct Doc {
    /// Originaldaten; PDFium liest direkt daraus, deshalb unverändert behalten
    bytes: Box<[u8]>,
    handle: FPDF_DOCUMENT,
    password: Option<String>,
    form: FormEnv,
}

/// Formular-Umgebung von PDFium (nötig zum Lesen und Ausfüllen von Feldern)
struct FormEnv {
    _info: Box<FPDF_FORMFILLINFO>,
    handle: FPDF_FORMHANDLE,
}
impl FormEnv {
    unsafe fn new(l: &dyn PdfiumLibraryBindings, doc: FPDF_DOCUMENT) -> Self {
        let mut info: Box<FPDF_FORMFILLINFO> = Box::new(std::mem::zeroed());
        info.version = 1;
        let handle = l.FPDFDOC_InitFormFillEnvironment(doc, &mut *info);
        FormEnv { _info: info, handle }
    }
    unsafe fn exit(&self, l: &dyn PdfiumLibraryBindings) {
        if !self.handle.is_null() {
            l.FPDFDOC_ExitFormFillEnvironment(self.handle);
        }
    }
}

pub struct Core<'a> {
    pub lib: &'a dyn PdfiumLibraryBindings,
    docs: HashMap<u32, Doc>,
    next: u32,
}

const FPDF_ANNOT: c_int = 0x01;
const FPDF_INCREMENTAL: FPDF_DWORD = 1;
const FPDF_NO_INCREMENTAL: FPDF_DWORD = 2;
const BITMAP_BGRA: c_int = 4;
const FILLMODE_WINDING: c_int = 2;
const ANNOT_WIDGET: c_int = 20;
const FIELD_CHECK: c_int = 2;
const FIELD_RADIO: c_int = 3;
const FIELD_COMBO: c_int = 4;
const FIELD_LIST: c_int = 5;
const FIELD_TEXT: c_int = 6;
pub const ERR_PASSWORD: &str = "PASSWORT";
pub const ERR_PASSWORD_WRONG: &str = "PASSWORT_FALSCH";

impl<'a> Core<'a> {
    pub fn new(lib: &'a dyn PdfiumLibraryBindings) -> Self {
        Core { lib, docs: HashMap::new(), next: 1 }
    }

    pub fn open(&mut self, bytes: Vec<u8>, password: Option<String>) -> Result<OpenInfo, String> {
        let bytes = bytes.into_boxed_slice();
        let l = self.lib;
        let handle = unsafe { l.FPDF_LoadMemDocument64(&bytes, password.as_deref()) };
        if handle.is_null() {
            return Err(match unsafe { l.FPDF_GetLastError() } {
                4 if password.is_some() => ERR_PASSWORD_WRONG.into(),
                4 => ERR_PASSWORD.into(),
                2 | 3 => "Die Datei ist kein lesbares PDF.".into(),
                n => format!("PDF konnte nicht geöffnet werden (Fehler {n})."),
            });
        }
        let n = unsafe { l.FPDF_GetPageCount(handle) };
        let mut pages = Vec::with_capacity(n.max(0) as usize);
        for i in 0..n {
            unsafe {
                let p = l.FPDF_LoadPage(handle, i);
                pages.push(PageSize { w: l.FPDF_GetPageWidthF(p), h: l.FPDF_GetPageHeightF(p) });
                l.FPDF_ClosePage(p);
            }
        }
        let signed = unsafe { l.FPDF_GetSignatureCount(handle) } > 0;
        let id = self.next;
        self.next += 1;
        let form = unsafe { FormEnv::new(l, handle) };
        self.docs.insert(id, Doc { bytes, handle, password, form });
        Ok(OpenInfo { doc: id, pages, signed })
    }

    pub fn close(&mut self, id: u32) {
        if let Some(d) = self.docs.remove(&id) {
            unsafe {
                d.form.exit(self.lib);
                self.lib.FPDF_CloseDocument(d.handle);
            }
        }
    }

    /// Leeres PDF mit einer Seite (Maße in Punkt)
    pub fn blank(&self, w: f64, h: f64) -> Result<Vec<u8>, String> {
        let l = self.lib;
        unsafe {
            let d = l.FPDF_CreateNewDocument();
            let p = l.FPDFPage_New(d, 0, w, h);
            l.FPDF_ClosePage(p);
            let r = save_doc(l, d, 0);
            l.FPDF_CloseDocument(d);
            r
        }
    }

    /// Seite als JPEG in der gewünschten Pixelbreite, optional um `rot` Viertel im Uhrzeigersinn gedreht
    pub fn render(&mut self, id: u32, index: i32, width: i32, rot: i32) -> Result<Vec<u8>, String> {
        let l = self.lib;
        let d = self.docs.get(&id).ok_or("Dokument nicht geöffnet")?;
        unsafe {
            let page = l.FPDF_LoadPage(d.handle, index);
            if page.is_null() {
                return Err("Seite nicht gefunden".into());
            }
            let rot = rot.rem_euclid(4);
            let (mut pw, mut ph) = (l.FPDF_GetPageWidthF(page), l.FPDF_GetPageHeightF(page));
            if rot % 2 == 1 {
                std::mem::swap(&mut pw, &mut ph);
            }
            let w = width.clamp(16, 8000);
            let h = ((w as f32) * ph / pw).round().clamp(16.0, 12000.0) as i32;
            let bmp = l.FPDFBitmap_CreateEx(w, h, BITMAP_BGRA, std::ptr::null_mut(), 0);
            if bmp.is_null() {
                l.FPDF_ClosePage(page);
                return Err("Zu wenig Speicher zum Anzeigen".into());
            }
            l.FPDFBitmap_FillRect(bmp, 0, 0, w, h, 0xFFFF_FFFF);
            l.FPDF_RenderPageBitmap(bmp, page, 0, 0, w, h, rot, FPDF_ANNOT);
            // Mit Formular-Umgebung zeichnet PDFium Formularfelder nur über FFLDraw
            if !d.form.handle.is_null() {
                l.FORM_OnAfterLoadPage(page, d.form.handle);
                l.FPDF_FFLDraw(d.form.handle, bmp, page, 0, 0, w, h, rot, FPDF_ANNOT);
                l.FORM_OnBeforeClosePage(page, d.form.handle);
            }
            let stride = l.FPDFBitmap_GetStride(bmp) as usize;
            let buf = std::slice::from_raw_parts(l.FPDFBitmap_GetBuffer(bmp) as *const u8, stride * h as usize);
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h as usize {
                let row = &buf[y * stride..y * stride + w as usize * 4];
                for px in row.chunks_exact(4) {
                    rgb.extend_from_slice(&[px[2], px[1], px[0]]);
                }
            }
            l.FPDFBitmap_Destroy(bmp);
            l.FPDF_ClosePage(page);
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
                .encode(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8)
                .map_err(|e| e.to_string())?;
            Ok(out)
        }
    }

    /// Legt die Anmerkungen fest ins PDF. Zuerst inkrementell (Original bleibt Byte für Byte
    /// erhalten, digitale Signaturen bleiben gültig); klappt das nicht, wird komplett neu geschrieben.
    pub fn save(&mut self, id: u32, e: &Edits) -> Result<Saved, String> {
        let d = self.docs.get(&id).ok_or("Dokument nicht geöffnet")?;
        let (bytes, pw) = (d.bytes.clone(), d.password.clone());
        let pw = pw.as_deref();
        let (inc, counts, pages) = self.apply_and_save(&bytes, pw, e, FPDF_INCREMENTAL)?;
        if inc.starts_with(&bytes) && self.check(&inc, pw, &counts, pages) {
            return Ok(Saved { bytes: inc, incremental: true });
        }
        let (full, counts, pages) = self.apply_and_save(&bytes, pw, e, FPDF_NO_INCREMENTAL)?;
        if !self.check(&full, pw, &counts, pages) {
            return Err("Die Änderungen ließen sich nicht sauber ins PDF schreiben.".into());
        }
        Ok(Saved { bytes: full, incremental: false })
    }

    /// Prüft, ob in der gespeicherten Datei auf jeder Seite die erwartete Objektanzahl steht
    fn check(&self, out: &[u8], pw: Option<&str>, counts: &HashMap<i32, c_int>, pages: c_int) -> bool {
        let l = self.lib;
        unsafe {
            let d = l.FPDF_LoadMemDocument64(out, pw);
            if d.is_null() {
                return false;
            }
            let mut ok = l.FPDF_GetPageCount(d) == pages;
            for (&i, &want) in counts {
                let p = l.FPDF_LoadPage(d, i);
                if p.is_null() || l.FPDFPage_CountObjects(p) != want {
                    ok = false;
                }
                if !p.is_null() {
                    l.FPDF_ClosePage(p);
                }
            }
            l.FPDF_CloseDocument(d);
            ok
        }
    }

    /// Druckfassung als eigenes Dokument (wird nach dem Drucken wieder geschlossen)
    pub fn flatten(&mut self, id: u32, e: &Edits) -> Result<OpenInfo, String> {
        let d = self.docs.get(&id).ok_or("Dokument nicht geöffnet")?;
        let (bytes, pw) = (d.bytes.clone(), d.password.clone());
        let (out, _, _) = self.apply_and_save(&bytes, pw.as_deref(), e, FPDF_NO_INCREMENTAL)?;
        self.open(out, pw)
    }

    /// Formularfelder einer Seite; Rechtecke passend zur Anzeige mit Zusatzdrehung `rot`
    /// Text der Seite zum Markieren und Kopieren: Textstücke mit Lage (wie die Seite angezeigt wird)
    pub fn text(&mut self, id: u32, index: i32, rot: i32) -> Result<Vec<TextRun>, String> {
        let l = self.lib;
        let d = self.docs.get(&id).ok_or("Dokument nicht geöffnet")?;
        let mut out = Vec::new();
        unsafe {
            let page = l.FPDF_LoadPage(d.handle, index);
            if page.is_null() {
                return Err("Seite nicht gefunden".into());
            }
            let tp = l.FPDFText_LoadPage(page);
            if !tp.is_null() {
                let rot = rot.rem_euclid(4);
                let (mut pw, mut ph) = (l.FPDF_GetPageWidthF(page) as f64, l.FPDF_GetPageHeightF(page) as f64);
                if rot % 2 == 1 {
                    std::mem::swap(&mut pw, &mut ph);
                }
                let (sw, sh) = ((pw * GEO_SCALE).round() as c_int, (ph * GEO_SCALE).round() as c_int);
                let dev = |x: f64, y: f64| {
                    let (mut dx, mut dy) = (0, 0);
                    l.FPDF_PageToDevice(page, 0, 0, sw, sh, rot, x, y, &mut dx, &mut dy);
                    (dx as f64 / GEO_SCALE, dy as f64 / GEO_SCALE)
                };
                let n = l.FPDFText_CountRects(tp, 0, -1);
                for i in 0..n.max(0) {
                    let (mut le, mut to, mut ri, mut bo) = (0.0, 0.0, 0.0, 0.0);
                    if !l.is_true(l.FPDFText_GetRect(tp, i, &mut le, &mut to, &mut ri, &mut bo)) {
                        continue;
                    }
                    let len = l.FPDFText_GetBoundedText(tp, le, to, ri, bo, std::ptr::null_mut(), 0);
                    if len <= 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; len as usize + 1];
                    let got = l.FPDFText_GetBoundedText(tp, le, to, ri, bo, buf.as_mut_ptr(), buf.len() as c_int).max(0) as usize;
                    buf.truncate(got);
                    while buf.last() == Some(&0) {
                        buf.pop();
                    }
                    let t: String = String::from_utf16_lossy(&buf).replace(['\r', '\n', '\u{2}'], "");
                    if t.trim().is_empty() {
                        continue;
                    }
                    let (ax, ay) = dev(le, to);
                    let (bx, by) = dev(ri, bo);
                    out.push(TextRun { t, r: [ax.min(bx), ay.min(by), (bx - ax).abs(), (by - ay).abs()] });
                }
                l.FPDFText_ClosePage(tp);
            }
            l.FPDF_ClosePage(page);
        }
        Ok(out)
    }

    pub fn fields(&mut self, id: u32, index: i32, rot: i32) -> Result<Vec<Field>, String> {
        let l = self.lib;
        let d = self.docs.get(&id).ok_or("Dokument nicht geöffnet")?;
        let form = d.form.handle;
        let mut out = Vec::new();
        if form.is_null() {
            return Ok(out);
        }
        unsafe {
            let page = l.FPDF_LoadPage(d.handle, index);
            if page.is_null() {
                return Err("Seite nicht gefunden".into());
            }
            let rot = rot.rem_euclid(4);
            let (mut pw, mut ph) = (l.FPDF_GetPageWidthF(page) as f64, l.FPDF_GetPageHeightF(page) as f64);
            if rot % 2 == 1 {
                std::mem::swap(&mut pw, &mut ph);
            }
            let (sw, sh) = ((pw * GEO_SCALE).round() as c_int, (ph * GEO_SCALE).round() as c_int);
            for i in 0..l.FPDFPage_GetAnnotCount(page) {
                let a = l.FPDFPage_GetAnnot(page, i);
                if a.is_null() {
                    continue;
                }
                let kind = if l.FPDFAnnot_GetSubtype(a) as c_int == ANNOT_WIDGET {
                    match l.FPDFAnnot_GetFormFieldType(form, a) {
                        FIELD_CHECK => Some("check"),
                        FIELD_RADIO => Some("radio"),
                        FIELD_COMBO => Some("combo"),
                        FIELD_LIST => Some("list"),
                        FIELD_TEXT => Some("text"),
                        _ => None,
                    }
                } else {
                    None
                };
                let mut r = FS_RECTF { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
                if let Some(kind) = kind.filter(|_| l.is_true(l.FPDFAnnot_GetRect(a, &mut r))) {
                    let dev = |x: f32, y: f32| {
                        let (mut dx, mut dy) = (0, 0);
                        l.FPDF_PageToDevice(page, 0, 0, sw, sh, rot, x as f64, y as f64, &mut dx, &mut dy);
                        (dx as f64 / GEO_SCALE, dy as f64 / GEO_SCALE)
                    };
                    let (ax, ay) = dev(r.left, r.top);
                    let (bx, by) = dev(r.right, r.bottom);
                    let flags = l.FPDFAnnot_GetFormFieldFlags(form, a);
                    let n = l.FPDFAnnot_GetOptionCount(form, a).max(0);
                    let options: Vec<String> = (0..n).map(|k| wstr(|b, len| l.FPDFAnnot_GetOptionLabel(form, a, k, b, len))).collect();
                    let sel = (0..n).find(|&k| l.is_true(l.FPDFAnnot_IsOptionSelected(form, a, k))).unwrap_or(-1);
                    let value = wstr(|b, len| l.FPDFAnnot_GetFormFieldValue(form, a, b, len));
                    let checked = is_checked(l, form, a, kind == "check");
                    out.push(Field {
                        idx: i,
                        kind,
                        name: wstr(|b, len| l.FPDFAnnot_GetFormFieldName(form, a, b, len)),
                        value,
                        checked,
                        options,
                        sel,
                        multiline: kind == "text" && flags & (1 << 12) != 0,
                        readonly: flags & 1 != 0,
                        rect: [ax.min(bx), ay.min(by), (bx - ax).abs(), (by - ay).abs()],
                    });
                }
                l.FPDFPage_CloseAnnot(a);
            }
            l.FPDF_ClosePage(page);
        }
        Ok(out)
    }

    /// Lädt das Original frisch, baut Seiten um, füllt Formulare, setzt Anmerkungen und speichert
    fn apply_and_save(&self, bytes: &[u8], pw: Option<&str>, e: &Edits, flags: FPDF_DWORD) -> Result<(Vec<u8>, HashMap<i32, c_int>, c_int), String> {
        let l = self.lib;
        let anns = &e.anns;
        let mut counts = HashMap::new();
        unsafe {
            let doc = l.FPDF_LoadMemDocument64(bytes, pw);
            if doc.is_null() {
                return Err("PDF konnte zum Speichern nicht geladen werden".into());
            }
            if let Some(lay) = &e.layout {
                let src = |id: u32| self.docs.get(&id).map(|d| d.handle);
                if let Err(err) = apply_layout(l, doc, lay, &src) {
                    l.FPDF_CloseDocument(doc);
                    return Err(err);
                }
            }
            if !e.forms.is_empty() {
                fill_forms(l, doc, &e.forms);
            }
            let mut pages: Vec<i32> = anns.iter().map(|a| a.page()).collect();
            pages.sort_unstable();
            pages.dedup();
            for pi in pages {
                let page = l.FPDF_LoadPage(doc, pi);
                if page.is_null() {
                    continue;
                }
                let geo = Geo::new(l, page);
                // Anmerkungen in der Reihenfolge der Oberfläche; Textmarker zuerst (liegt unter allem)
                let mut list: Vec<&Ann> = anns.iter().filter(|a| a.page() == pi).collect();
                list.sort_by_key(|a| !matches!(a, Ann::Ink { multiply: true, .. }));
                for a in list {
                    if let Err(e) = self.add(doc, page, &geo, a) {
                        eprintln!("Anmerkung übersprungen: {e}");
                    }
                }
                l.FPDFPage_GenerateContent(page);
                counts.insert(pi, l.FPDFPage_CountObjects(page));
                l.FPDF_ClosePage(page);
            }
            let pages = l.FPDF_GetPageCount(doc);
            let r = save_doc(l, doc, flags);
            l.FPDF_CloseDocument(doc);
            r.map(|b| (b, counts, pages))
        }
    }

    unsafe fn add(&self, doc: FPDF_DOCUMENT, page: FPDF_PAGE, g: &Geo, a: &Ann) -> Result<(), String> {
        let l = self.lib;
        match a {
            Ann::Text { x, y, size, color, text, .. } => {
                let (r, gg, b) = hex(color);
                let (c, s) = g.angle(*x, *y);
                for (k, line) in text.split('\n').enumerate() {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let obj = l.FPDFPageObj_NewTextObj(doc, "Helvetica", *size as f32);
                    if obj.is_null() {
                        return Err("Textobjekt".into());
                    }
                    let wide: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
                    l.FPDFText_SetText(obj, wide.as_ptr() as FPDF_WIDESTRING);
                    l.FPDFPageObj_SetFillColor(obj, r, gg, b, 255);
                    let (bx, by) = g.map(*x, *y + size * (0.93 + 1.2 * k as f64));
                    l.FPDFPageObj_Transform(obj, c, s, -s, c, bx, by);
                    l.FPDFPage_InsertObject(page, obj);
                }
                Ok(())
            }
            Ann::Img { x, y, w, h, png, .. } => {
                let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, png.split(',').last().unwrap_or(""))
                    .map_err(|e| e.to_string())?;
                let img = image::load_from_memory(&raw).map_err(|e| e.to_string())?.to_rgba8();
                let (iw, ih) = img.dimensions();
                let mut bgra = img.into_raw();
                for px in bgra.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
                let bmp = l.FPDFBitmap_CreateEx(iw as c_int, ih as c_int, BITMAP_BGRA, bgra.as_mut_ptr() as *mut c_void, (iw * 4) as c_int);
                let obj = l.FPDFPageObj_NewImageObj(doc);
                if bmp.is_null() || obj.is_null() {
                    return Err("Bildobjekt".into());
                }
                let ok = l.FPDFImageObj_SetBitmap(std::ptr::null_mut(), 0, obj, bmp);
                l.FPDFBitmap_Destroy(bmp);
                if !l.is_true(ok) {
                    return Err("Bild konnte nicht übernommen werden".into());
                }
                let (c, s) = g.angle(*x, *y + h);
                let (bx, by) = g.map(*x, *y + h);
                l.FPDFPageObj_Transform(obj, w * c, w * s, -h * s, h * c, bx, by);
                l.FPDFPage_InsertObject(page, obj);
                Ok(())
            }
            Ann::Ink { color, outline, opacity, multiply, .. } => {
                if outline.len() < 3 {
                    return Ok(());
                }
                let (r, gg, b) = hex(color);
                let (sx, sy) = g.map(outline[0][0], outline[0][1]);
                let obj = l.FPDFPageObj_CreateNewPath(sx as f32, sy as f32);
                for p in &outline[1..] {
                    let (px, py) = g.map(p[0], p[1]);
                    l.FPDFPath_LineTo(obj, px as f32, py as f32);
                }
                l.FPDFPath_Close(obj);
                l.FPDFPageObj_SetFillColor(obj, r, gg, b, (opacity.clamp(0.05, 1.0) * 255.0).round() as u32);
                if *multiply {
                    l.FPDFPageObj_SetBlendMode(obj, "Multiply");
                }
                l.FPDFPath_SetDrawMode(obj, FILLMODE_WINDING, 0);
                l.FPDFPage_InsertObject(page, obj);
                Ok(())
            }
            Ann::Shape { color, width, lines, .. } => {
                let (r, gg, b) = hex(color);
                let mut obj: FPDF_PAGEOBJECT = std::ptr::null_mut();
                for line in lines.iter().filter(|l| l.len() >= 2) {
                    let (sx, sy) = g.map(line[0][0], line[0][1]);
                    if obj.is_null() {
                        obj = l.FPDFPageObj_CreateNewPath(sx as f32, sy as f32);
                    } else {
                        l.FPDFPath_MoveTo(obj, sx as f32, sy as f32);
                    }
                    for p in &line[1..] {
                        let (px, py) = g.map(p[0], p[1]);
                        l.FPDFPath_LineTo(obj, px as f32, py as f32);
                    }
                }
                if obj.is_null() {
                    return Ok(());
                }
                l.FPDFPageObj_SetStrokeColor(obj, r, gg, b, 255);
                l.FPDFPageObj_SetStrokeWidth(obj, width.clamp(0.2, 40.0) as f32);
                l.FPDFPageObj_SetLineJoin(obj, 1);
                l.FPDFPageObj_SetLineCap(obj, 1);
                l.FPDFPath_SetDrawMode(obj, 0, 1);
                l.FPDFPage_InsertObject(page, obj);
                Ok(())
            }
        }
    }
}

/// Seiten löschen, leere Seiten einfügen, Seiten drehen – Reihenfolge der Originalseiten bleibt
unsafe fn apply_layout(l: &dyn PdfiumLibraryBindings, doc: FPDF_DOCUMENT, lay: &[PageSpec], src: &dyn Fn(u32) -> Option<FPDF_DOCUMENT>) -> Result<(), String> {
    let origs: Vec<i32> = lay.iter().filter(|p| p.src.is_none()).filter_map(|p| p.orig).collect();
    if origs.windows(2).any(|w| w[0] >= w[1]) {
        return Err("Seitenreihenfolge wird noch nicht unterstützt".into());
    }
    let n = l.FPDF_GetPageCount(doc);
    for i in (0..n).rev() {
        if !origs.contains(&i) {
            l.FPDFPage_Delete(doc, i);
        }
    }
    for (idx, p) in lay.iter().enumerate() {
        match (p.orig, p.src) {
            (None, _) => {
                let pg = l.FPDFPage_New(doc, idx as c_int, p.w, p.h);
                if pg.is_null() {
                    return Err("Seite konnte nicht eingefügt werden".into());
                }
                l.FPDF_ClosePage(pg);
            }
            (Some(o), Some(s)) => {
                let h = src(s).ok_or("Das angehängte PDF ist nicht mehr geöffnet")?;
                if !l.is_true(l.FPDF_ImportPagesByIndex(doc, h, &o, 1, idx as c_int)) {
                    return Err("Seite aus dem angehängten PDF konnte nicht übernommen werden".into());
                }
            }
            _ => {}
        }
    }
    for (idx, p) in lay.iter().enumerate() {
        if p.orig.is_some() && p.rot.rem_euclid(4) != 0 {
            let pg = l.FPDF_LoadPage(doc, idx as c_int);
            if !pg.is_null() {
                l.FPDFPage_SetRotation(pg, (l.FPDFPage_GetRotation(pg) + p.rot).rem_euclid(4));
                l.FPDF_ClosePage(pg);
            }
        }
    }
    Ok(())
}

/// Formularwerte über PDFiums Formular-Logik setzen, damit auch das Erscheinungsbild neu erzeugt wird
unsafe fn fill_forms(l: &dyn PdfiumLibraryBindings, doc: FPDF_DOCUMENT, forms: &[FormEdit]) {
    let env = FormEnv::new(l, doc);
    let h = env.handle;
    if h.is_null() {
        return;
    }
    let mut pages: Vec<i32> = forms.iter().map(|f| f.page).collect();
    pages.sort_unstable();
    pages.dedup();
    for pi in pages {
        let page = l.FPDF_LoadPage(doc, pi);
        if page.is_null() {
            continue;
        }
        l.FORM_OnAfterLoadPage(page, h);
        for f in forms.iter().filter(|f| f.page == pi) {
            let a = l.FPDFPage_GetAnnot(page, f.idx);
            if a.is_null() {
                continue;
            }
            match l.FPDFAnnot_GetFormFieldType(h, a) {
                FIELD_TEXT => {
                    if let Some(v) = &f.value {
                        l.FORM_SetFocusedAnnot(h, a);
                        l.FORM_SelectAllText(h, page);
                        let wide: Vec<u16> = v.encode_utf16().chain(std::iter::once(0)).collect();
                        l.FORM_ReplaceSelection(h, page, wide.as_ptr() as FPDF_WIDESTRING);
                        l.FORM_ForceToKillFocus(h);
                    }
                }
                t @ (FIELD_CHECK | FIELD_RADIO) => {
                    if let Some(want) = f.checked {
                        let is = is_checked(l, h, a, t == FIELD_CHECK);
                        if is != want && (t == FIELD_CHECK || want) {
                            let mut r = FS_RECTF { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
                            l.FPDFAnnot_GetRect(a, &mut r);
                            let (cx, cy) = (((r.left + r.right) / 2.0) as f64, ((r.top + r.bottom) / 2.0) as f64);
                            l.FORM_OnMouseMove(h, page, 0, cx, cy);
                            l.FORM_OnLButtonDown(h, page, 0, cx, cy);
                            l.FORM_OnLButtonUp(h, page, 0, cx, cy);
                            if is_checked(l, h, a, t == FIELD_CHECK) != want {
                                // Ersatzweg: Feld fokussieren und Leertaste
                                l.FORM_SetFocusedAnnot(h, a);
                                l.FORM_OnChar(h, page, ' ' as c_int, 0);
                            }
                            l.FORM_ForceToKillFocus(h);
                        }
                    }
                }
                FIELD_COMBO | FIELD_LIST => {
                    if let Some(s) = f.sel.filter(|s| *s >= 0) {
                        l.FORM_SetFocusedAnnot(h, a);
                        l.FORM_SetIndexSelected(h, page, s, 1);
                        l.FORM_ForceToKillFocus(h);
                    }
                }
                _ => {}
            }
            l.FPDFPage_CloseAnnot(a);
        }
        l.FORM_OnBeforeClosePage(page, h);
        l.FPDF_ClosePage(page);
    }
    env.exit(l);
}

/// Angekreuzt? PDFium meldet das bei Ankreuzfeldern nicht immer zuverlässig, der Feldwert hilft nach
unsafe fn is_checked(l: &dyn PdfiumLibraryBindings, form: FPDF_FORMHANDLE, a: FPDF_ANNOTATION, checkbox: bool) -> bool {
    if l.is_true(l.FPDFAnnot_IsChecked(form, a)) {
        return true;
    }
    checkbox && {
        let v = wstr(|b, len| l.FPDFAnnot_GetFormFieldValue(form, a, b, len));
        !v.is_empty() && v != "Off"
    }
}

/// UTF-16-Text aus einer PDFium-Abfrage (erst Länge holen, dann Inhalt)
unsafe fn wstr(f: impl Fn(*mut FPDF_WCHAR, c_ulong) -> c_ulong) -> String {
    let n = f(std::ptr::null_mut(), 0) as usize;
    if n <= 2 {
        return String::new();
    }
    let mut buf = vec![0 as FPDF_WCHAR; n / 2];
    f(buf.as_mut_ptr(), n as c_ulong);
    while buf.last() == Some(&0) {
        buf.pop();
    }
    String::from_utf16_lossy(&buf.iter().map(|&c| c as u16).collect::<Vec<_>>())
}

unsafe fn save_doc(l: &dyn PdfiumLibraryBindings, doc: FPDF_DOCUMENT, flags: FPDF_DWORD) -> Result<Vec<u8>, String> {
    let mut w = Writer { fw: FPDF_FILEWRITE { version: 1, WriteBlock: Some(write_block) }, buf: Vec::new() };
    let ok = l.FPDF_SaveAsCopy(doc, &mut w.fw as *mut FPDF_FILEWRITE, flags);
    if l.is_true(ok) {
        Ok(w.buf)
    } else {
        Err("PDFium konnte nicht speichern".into())
    }
}

/// Umrechnung Anzeige (links oben, Punkt) → PDF-Koordinaten, inklusive Seitendrehung und CropBox
struct Geo<'a> {
    l: &'a dyn PdfiumLibraryBindings,
    page: FPDF_PAGE,
    w: c_int,
    h: c_int,
}
const GEO_SCALE: f64 = 50.0;
impl<'a> Geo<'a> {
    unsafe fn new(l: &'a dyn PdfiumLibraryBindings, page: FPDF_PAGE) -> Self {
        let w = (l.FPDF_GetPageWidthF(page) as f64 * GEO_SCALE).round() as c_int;
        let h = (l.FPDF_GetPageHeightF(page) as f64 * GEO_SCALE).round() as c_int;
        Geo { l, page, w, h }
    }
    fn map(&self, x: f64, y: f64) -> (f64, f64) {
        let (mut px, mut py) = (0.0, 0.0);
        unsafe {
            self.l.FPDF_DeviceToPage(self.page, 0, 0, self.w, self.h, 0, (x * GEO_SCALE).round() as c_int, (y * GEO_SCALE).round() as c_int, &mut px, &mut py);
        }
        (px, py)
    }
    /// cos/sin der Richtung „nach rechts auf der angezeigten Seite“ im PDF-Raum
    fn angle(&self, x: f64, y: f64) -> (f64, f64) {
        let (ax, ay) = self.map(x, y);
        let (bx, by) = self.map(x + 100.0, y);
        let a = (by - ay).atan2(bx - ax);
        let (c, s) = (a.cos(), a.sin());
        (round_unit(c), round_unit(s))
    }
}
fn round_unit(v: f64) -> f64 {
    if v.abs() < 1e-9 { 0.0 } else if (v.abs() - 1.0).abs() < 1e-9 { v.signum() } else { v }
}

fn hex(c: &str) -> (u32, u32, u32) {
    let c = c.trim_start_matches('#');
    let p = |i: usize| u32::from_str_radix(c.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    (p(0), p(2), p(4))
}

#[repr(C)]
struct Writer {
    fw: FPDF_FILEWRITE,
    buf: Vec<u8>,
}
unsafe extern "C" fn write_block(this: *mut FPDF_FILEWRITE, data: *const c_void, size: c_ulong) -> c_int {
    let w = &mut *(this as *mut Writer);
    w.buf.extend_from_slice(std::slice::from_raw_parts(data as *const u8, size as usize));
    1
}

/// Pfad zur PDFium-Bibliothek in einem Ordner
pub fn lib_in(dir: &Path) -> std::path::PathBuf {
    dir.join(Pdfium::pdfium_platform_library_name())
}

/* ---------- Tests: cargo test -- --nocapture ---------- */
#[cfg(test)]
mod tests {
    use super::*;

    fn pdfium() -> Box<dyn PdfiumLibraryBindings> {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("pdfium");
        let lib = Pdfium::bind_to_library(lib_in(&dir)).expect("PDFium laden");
        unsafe { lib.FPDF_InitLibrary() };
        lib
    }

    /// Kleines PDF mit Formular: Textfeld, Ankreuzfeld, Auswahlliste
    fn form_pdf() -> Vec<u8> {
        let objs = [
            "<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[4 0 R 5 0 R 6 0 R]/DA(/Helv 0 Tf 0 g)/DR<</Font<</Helv 7 0 R>>>>>>>>".to_string(),
            "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Annots[4 0 R 5 0 R 6 0 R]/Resources<<>>/Contents 8 0 R>>".into(),
            "<</Type/Annot/Subtype/Widget/FT/Tx/T(Name)/Rect[100 700 400 730]/DA(/Helv 14 Tf 0 0 0.6 rg)/F 4/P 3 0 R/MK<</BG[0.93 0.95 1]>>>>".into(),
            "<</Type/Annot/Subtype/Widget/FT/Btn/T(Geprueft)/Rect[100 650 120 670]/F 4/P 3 0 R/AS/Off/V/Off/MK<</CA(4)/BC[0 0 0]>>/DA(/ZaDb 0 Tf 0 g)/AP<</N<</Ja 9 0 R/Off 10 0 R>>>>>>".into(),
            "<</Type/Annot/Subtype/Widget/FT/Ch/Ff 131072/T(Farbe)/Opt[(Rot)(Gruen)(Blau)]/Rect[100 600 300 620]/DA(/Helv 12 Tf 0 g)/F 4/P 3 0 R>>".into(),
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".into(),
            "<</Length 0>>\nstream\n\nendstream".into(),
            "<</Type/XObject/Subtype/Form/BBox[0 0 20 20]/Length 18>>\nstream\n0 g 4 4 12 12 re f\nendstream".into(),
            "<</Type/XObject/Subtype/Form/BBox[0 0 20 20]/Length 0>>\nstream\n\nendstream".into(),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offs = vec![];
        for (i, o) in objs.iter().enumerate() {
            offs.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
        }
        let x = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offs {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{x}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    #[test]
    fn formular_anhaengen_formen() {
        let lib = pdfium();
        let mut core = Core::new(lib.as_ref());
        let a = core.open(form_pdf(), None).unwrap();
        let f = core.fields(a.doc, 0, 0).unwrap();
        println!("{f:#?}");
        assert_eq!(f.iter().map(|x| x.kind).collect::<Vec<_>>(), ["text", "check", "combo"]);
        assert!((f[0].rect[0] - 100.0).abs() < 0.5 && (f[0].rect[1] - 112.0).abs() < 0.5, "Rechteck oben links");
        assert_eq!(f[2].options, ["Rot", "Gruen", "Blau"]);

        // zweites PDF zum Anhängen
        let b = core.open(core.blank(842.0, 595.0).unwrap(), None).unwrap();
        let e = Edits {
            layout: Some(vec![
                PageSpec { orig: Some(0), w: 595.0, h: 842.0, rot: 0, src: None },
                PageSpec { orig: Some(0), w: 842.0, h: 595.0, rot: 0, src: Some(b.doc) },
            ]),
            anns: vec![
                Ann::Shape { page: 0, color: "#c62828".into(), width: 2.5, lines: vec![vec![[90.0, 300.0], [300.0, 300.0], [300.0, 380.0], [90.0, 380.0], [90.0, 300.0]], vec![[320.0, 340.0], [460.0, 340.0]], vec![[445.0, 330.0], [460.0, 340.0], [445.0, 350.0]]] },
                Ann::Text { page: 1, x: 40.0, y: 40.0, size: 20.0, color: "#111111".into(), text: "Angehängte Seite".into() },
            ],
            forms: vec![
                FormEdit { page: 0, idx: 0, value: Some("Max Müller".into()), checked: None, sel: None },
                FormEdit { page: 0, idx: 1, value: None, checked: Some(true), sel: None },
                FormEdit { page: 0, idx: 2, value: None, checked: None, sel: Some(2) },
            ],
        };
        let s = core.save(a.doc, &e).unwrap();
        println!("Formular inkrementell: {}", s.incremental);
        std::fs::write(std::env::temp_dir().join("werkbank-formular.pdf"), &s.bytes).unwrap();
        let o = core.open(s.bytes.clone(), None).unwrap();
        assert_eq!(o.pages.len(), 2);
        assert!((o.pages[1].w - 842.0).abs() < 1.0);
        let f2 = core.fields(o.doc, 0, 0).unwrap();
        assert_eq!(f2[0].value, "Max Müller");
        assert!(f2[1].checked, "Haken gesetzt");
        assert_eq!(f2[2].sel, 2);
        let tmp = std::env::temp_dir();
        for i in 0..2 {
            std::fs::write(tmp.join(format!("werkbank-formular-seite{}.jpg", i + 1)), core.render(o.doc, i, 700, 0).unwrap()).unwrap();
        }
        // Druckfassung
        let p = core.flatten(a.doc, &e).unwrap();
        assert_eq!(p.pages.len(), 2);
    }

    /// Passwortgeschütztes PDF (nur wenn qpdf installiert ist)
    #[test]
    fn passwort() {
        let tmp = std::env::temp_dir();
        let (src, enc) = (tmp.join("werkbank-pw-src.pdf"), tmp.join("werkbank-pw-enc.pdf"));
        std::fs::write(&src, form_pdf()).unwrap();
        let ok = std::process::Command::new("qpdf").args(["--encrypt", "geheim", "geheim", "256", "--"]).arg(&src).arg(&enc).status().map(|s| s.success()).unwrap_or(false);
        if !ok {
            println!("qpdf fehlt – Test übersprungen");
            return;
        }
        let lib = pdfium();
        let mut core = Core::new(lib.as_ref());
        let bytes = std::fs::read(&enc).unwrap();
        assert_eq!(core.open(bytes.clone(), None).err().as_deref(), Some(ERR_PASSWORD));
        assert_eq!(core.open(bytes.clone(), Some("falsch".into())).err().as_deref(), Some(ERR_PASSWORD_WRONG));
        let d = core.open(bytes.clone(), Some("geheim".into())).unwrap();
        let e = Edits { anns: vec![Ann::Text { page: 0, x: 60.0, y: 60.0, size: 18.0, color: "#c62828".into(), text: "Mit Passwort".into() }], forms: vec![FormEdit { page: 0, idx: 0, value: Some("Geheim".into()), checked: None, sel: None }], ..Default::default() };
        let s = core.save(d.doc, &e).unwrap();
        println!("Passwort-PDF inkrementell: {}", s.incremental);
        assert_eq!(core.open(s.bytes.clone(), None).err().as_deref(), Some(ERR_PASSWORD), "bleibt geschützt");
        let o = core.open(s.bytes, Some("geheim".into())).unwrap();
        assert_eq!(core.fields(o.doc, 0, 0).unwrap()[0].value, "Geheim");
    }

    #[test]
    fn speichern_inkrementell_und_gedreht() {
        let lib = pdfium();
        let mut core = Core::new(lib.as_ref());

        // Test-PDF: Seite 1 hochkant, Seite 2 um 90° gedreht
        let src = unsafe {
            let l = lib.as_ref();
            let d = l.FPDF_CreateNewDocument();
            let p1 = l.FPDFPage_New(d, 0, 595.0, 842.0);
            let r = l.FPDFPageObj_CreateNewPath(50.0, 50.0);
            l.FPDFPath_LineTo(r, 545.0, 50.0);
            l.FPDFPath_LineTo(r, 545.0, 792.0);
            l.FPDFPath_LineTo(r, 50.0, 792.0);
            l.FPDFPath_Close(r);
            l.FPDFPageObj_SetFillColor(r, 230, 230, 230, 255);
            l.FPDFPath_SetDrawMode(r, FILLMODE_WINDING, 0);
            l.FPDFPage_InsertObject(p1, r);
            l.FPDFPage_GenerateContent(p1);
            l.FPDF_ClosePage(p1);
            let p2 = l.FPDFPage_New(d, 1, 595.0, 842.0);
            l.FPDFPage_SetRotation(p2, 1);
            l.FPDFPage_GenerateContent(p2);
            l.FPDF_ClosePage(p2);
            let mut w = Writer { fw: FPDF_FILEWRITE { version: 1, WriteBlock: Some(write_block) }, buf: vec![] };
            l.FPDF_SaveAsCopy(d, &mut w.fw as *mut FPDF_FILEWRITE, 0);
            l.FPDF_CloseDocument(d);
            w.buf
        };

        let info = core.open(src.clone(), None).unwrap();
        assert_eq!(info.pages.len(), 2);
        assert!((info.pages[1].w - 842.0).abs() < 1.0, "gedrehte Seite ist quer");

        // Unterschriftsbild mit Transparenz
        let mut img = image::RgbaImage::new(200, 80);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let on = ((y as f32) - 40.0 - 20.0 * ((x as f32) / 15.0).sin()).abs() < 4.0;
            *p = if on { image::Rgba([31, 58, 147, 255]) } else { image::Rgba([0, 0, 0, 0]) };
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let png = format!("data:image/png;base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png));

        let outline = |cx: f64, cy: f64| (0..40).map(|i| { let a = i as f64 / 40.0 * std::f64::consts::TAU; [cx + 30.0 * a.cos(), cy + 12.0 * a.sin()] }).collect::<Vec<_>>();
        let anns = vec![
            Ann::Text { page: 0, x: 60.0, y: 60.0, size: 18.0, color: "#c62828".into(), text: "Prüfung äöü ß € – Zeile 1\nZeile 2".into() },
            Ann::Img { page: 0, x: 320.0, y: 700.0, w: 200.0, h: 80.0, png: png.clone() },
            Ann::Ink { page: 0, color: "#1f3a93".into(), outline: outline(150.0, 400.0), opacity: 1.0, multiply: false },
            Ann::Ink { page: 0, color: "#ffd400".into(), outline: outline(110.0, 72.0).iter().map(|p| [p[0] * 1.0 + 40.0, p[1]]).collect(), opacity: 0.45, multiply: true },
            Ann::Text { page: 1, x: 40.0, y: 40.0, size: 20.0, color: "#111111".into(), text: "Oben links auf der Querseite".into() },
            Ann::Img { page: 1, x: 600.0, y: 480.0, w: 200.0, h: 80.0, png },
        ];
        let saved = core.save(info.doc, &Edits { anns, ..Default::default() }).unwrap();
        println!("inkrementell: {}, {} → {} Bytes", saved.incremental, src.len(), saved.bytes.len());
        assert!(saved.bytes.len() > src.len());

        // Ergebnis zum Anschauen als JPEG ablegen
        let out = core.open(saved.bytes, None).unwrap();

        // Text zum Markieren: Wörter samt Umlauten kommen mit sinnvoller Lage zurück
        let runs = core.text(out.doc, 0, 0).unwrap();
        let all: String = runs.iter().map(|r| r.t.as_str()).collect::<Vec<_>>().join("|");
        println!("Text Seite 1: {all}");
        assert!(all.contains("Prüfung äöü ß €") && all.contains("Zeile 2"), "{all}");
        let z1 = runs.iter().find(|r| r.t.contains("Prüfung")).unwrap();
        assert!(z1.r[0] > 50.0 && z1.r[0] < 70.0 && z1.r[1] > 50.0 && z1.r[1] < 80.0 && z1.r[2] > 50.0, "{:?}", z1.r);
        // gedreht: Breite und Höhe tauschen sich
        let rot = core.text(out.doc, 0, 1).unwrap();
        let z1r = rot.iter().find(|r| r.t.contains("Prüfung")).unwrap();
        assert!(z1r.r[3] > z1r.r[2], "{:?}", z1r.r);
        let tmp = std::env::temp_dir();
        for i in 0..2 {
            let jpg = core.render(out.doc, i, 900, 0).unwrap();
            let p = tmp.join(format!("werkbank-test-seite{}.jpg", i + 1));
            std::fs::write(&p, jpg).unwrap();
            println!("Vorschau: {}", p.display());
        }

        // Seitenaufbau: Seite 2 löschen, leere Seite davor einfügen, Seite 1 drehen, beschriften
        let lay = vec![
            PageSpec { orig: None, w: 595.0, h: 842.0, rot: 0, src: None },
            PageSpec { orig: Some(0), w: 842.0, h: 595.0, rot: 1, src: None },
        ];
        let anns2 = vec![
            Ann::Text { page: 0, x: 60.0, y: 60.0, size: 22.0, color: "#00875a".into(), text: "Neue leere Seite".into() },
            Ann::Text { page: 1, x: 40.0, y: 40.0, size: 22.0, color: "#c62828".into(), text: "Gedreht oben links".into() },
        ];
        let s2 = core.save(info.doc, &Edits { layout: Some(lay), anns: anns2, forms: vec![] }).unwrap();
        println!("Layout inkrementell: {}", s2.incremental);
        let o2 = core.open(s2.bytes, None).unwrap();
        assert_eq!(o2.pages.len(), 2);
        assert!((o2.pages[1].w - 842.0).abs() < 1.0, "Seite 1 ist jetzt quer");
        for i in 0..2 {
            let p = tmp.join(format!("werkbank-layout-seite{}.jpg", i + 1));
            std::fs::write(&p, core.render(o2.doc, i, 700, 0).unwrap()).unwrap();
            println!("Vorschau: {}", p.display());
        }
        assert!(core.blank(595.0, 842.0).unwrap().starts_with(b"%PDF"));
    }
}
