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
}

impl Ann {
    fn page(&self) -> i32 {
        match self {
            Ann::Text { page, .. } | Ann::Img { page, .. } | Ann::Ink { page, .. } => *page,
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
    Open(Vec<u8>, oneshot::Sender<Result<OpenInfo, String>>),
    Render(u32, i32, i32, i32, oneshot::Sender<Result<Vec<u8>, String>>),
    Save(u32, Option<Vec<PageSpec>>, Vec<Ann>, oneshot::Sender<Result<Saved, String>>),
    Blank(f64, f64, oneshot::Sender<Result<Vec<u8>, String>>),
    Close(u32),
}

#[derive(Clone)]
pub struct Worker {
    tx: mpsc::Sender<Job>,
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
                        Job::Open(b, r) => { let _ = r.send(core.open(b)); }
                        Job::Render(d, p, w, rot, r) => { let _ = r.send(core.render(d, p, w, rot)); }
                        Job::Save(d, l, a, r) => { let _ = r.send(core.save(d, l.as_deref(), &a)); }
                        Job::Blank(w, h, r) => { let _ = r.send(core.blank(w, h)); }
                        Job::Close(d) => core.close(d),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|e| e.to_string())??;
        Ok(Worker { tx })
    }

    async fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<Result<T, String>>) -> Job) -> Result<T, String> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(make(tx)).map_err(|_| "PDF-Kern läuft nicht".to_string())?;
        rx.await.map_err(|_| "PDF-Kern antwortet nicht".to_string())?
    }
    pub async fn open(&self, bytes: Vec<u8>) -> Result<OpenInfo, String> {
        self.ask(|r| Job::Open(bytes, r)).await
    }
    pub async fn render(&self, doc: u32, page: i32, width: i32, rot: i32) -> Result<Vec<u8>, String> {
        self.ask(|r| Job::Render(doc, page, width, rot, r)).await
    }
    pub async fn save(&self, doc: u32, layout: Option<Vec<PageSpec>>, anns: Vec<Ann>) -> Result<Saved, String> {
        self.ask(|r| Job::Save(doc, layout, anns, r)).await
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

impl<'a> Core<'a> {
    pub fn new(lib: &'a dyn PdfiumLibraryBindings) -> Self {
        Core { lib, docs: HashMap::new(), next: 1 }
    }

    pub fn open(&mut self, bytes: Vec<u8>) -> Result<OpenInfo, String> {
        let bytes = bytes.into_boxed_slice();
        let l = self.lib;
        let handle = unsafe { l.FPDF_LoadMemDocument64(&bytes, None) };
        if handle.is_null() {
            return Err(match unsafe { l.FPDF_GetLastError() } {
                4 => "Das PDF ist mit einem Passwort geschützt – das wird noch nicht unterstützt.".into(),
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
        self.docs.insert(id, Doc { bytes, handle });
        Ok(OpenInfo { doc: id, pages, signed })
    }

    pub fn close(&mut self, id: u32) {
        if let Some(d) = self.docs.remove(&id) {
            unsafe { self.lib.FPDF_CloseDocument(d.handle) };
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
    pub fn save(&mut self, id: u32, layout: Option<&[PageSpec]>, anns: &[Ann]) -> Result<Saved, String> {
        let bytes = self.docs.get(&id).ok_or("Dokument nicht geöffnet")?.bytes.clone();
        let (inc, counts, pages) = self.apply_and_save(&bytes, layout, anns, FPDF_INCREMENTAL)?;
        if inc.starts_with(&bytes) && self.check(&inc, &counts, pages) {
            return Ok(Saved { bytes: inc, incremental: true });
        }
        let (full, counts, pages) = self.apply_and_save(&bytes, layout, anns, FPDF_NO_INCREMENTAL)?;
        if !self.check(&full, &counts, pages) {
            return Err("Die Änderungen ließen sich nicht sauber ins PDF schreiben.".into());
        }
        Ok(Saved { bytes: full, incremental: false })
    }

    /// Prüft, ob in der gespeicherten Datei auf jeder Seite die erwartete Objektanzahl steht
    fn check(&self, out: &[u8], counts: &HashMap<i32, c_int>, pages: c_int) -> bool {
        let l = self.lib;
        unsafe {
            let d = l.FPDF_LoadMemDocument64(out, None);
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

    fn apply_and_save(&self, bytes: &[u8], layout: Option<&[PageSpec]>, anns: &[Ann], flags: FPDF_DWORD) -> Result<(Vec<u8>, HashMap<i32, c_int>, c_int), String> {
        let l = self.lib;
        let mut counts = HashMap::new();
        unsafe {
            let doc = l.FPDF_LoadMemDocument64(bytes, None);
            if doc.is_null() {
                return Err("PDF konnte zum Speichern nicht geladen werden".into());
            }
            if let Some(lay) = layout {
                if let Err(e) = apply_layout(l, doc, lay) {
                    l.FPDF_CloseDocument(doc);
                    return Err(e);
                }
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
                for a in anns.iter().filter(|a| a.page() == pi) {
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
        }
    }
}

/// Seiten löschen, leere Seiten einfügen, Seiten drehen – Reihenfolge der Originalseiten bleibt
unsafe fn apply_layout(l: &dyn PdfiumLibraryBindings, doc: FPDF_DOCUMENT, lay: &[PageSpec]) -> Result<(), String> {
    let origs: Vec<i32> = lay.iter().filter_map(|p| p.orig).collect();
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
        if p.orig.is_none() {
            let pg = l.FPDFPage_New(doc, idx as c_int, p.w, p.h);
            if pg.is_null() {
                return Err("Seite konnte nicht eingefügt werden".into());
            }
            l.FPDF_ClosePage(pg);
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

    #[test]
    fn speichern_inkrementell_und_gedreht() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("pdfium");
        let lib = Pdfium::bind_to_library(lib_in(&dir)).expect("PDFium laden");
        unsafe { lib.FPDF_InitLibrary() };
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

        let info = core.open(src.clone()).unwrap();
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
        let saved = core.save(info.doc, None, &anns).unwrap();
        println!("inkrementell: {}, {} → {} Bytes", saved.incremental, src.len(), saved.bytes.len());
        assert!(saved.bytes.len() > src.len());

        // Ergebnis zum Anschauen als JPEG ablegen
        let out = core.open(saved.bytes).unwrap();
        let tmp = std::env::temp_dir();
        for i in 0..2 {
            let jpg = core.render(out.doc, i, 900, 0).unwrap();
            let p = tmp.join(format!("werkbank-test-seite{}.jpg", i + 1));
            std::fs::write(&p, jpg).unwrap();
            println!("Vorschau: {}", p.display());
        }

        // Seitenaufbau: Seite 2 löschen, leere Seite davor einfügen, Seite 1 drehen, beschriften
        let lay = vec![
            PageSpec { orig: None, w: 595.0, h: 842.0, rot: 0 },
            PageSpec { orig: Some(0), w: 842.0, h: 595.0, rot: 1 },
        ];
        let anns2 = vec![
            Ann::Text { page: 0, x: 60.0, y: 60.0, size: 22.0, color: "#00875a".into(), text: "Neue leere Seite".into() },
            Ann::Text { page: 1, x: 40.0, y: 40.0, size: 22.0, color: "#c62828".into(), text: "Gedreht oben links".into() },
        ];
        let s2 = core.save(info.doc, Some(&lay), &anns2).unwrap();
        println!("Layout inkrementell: {}", s2.incremental);
        let o2 = core.open(s2.bytes).unwrap();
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
