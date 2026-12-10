// PDF Werkbank – Oberfläche. PDFium (Rust) zeichnet die Seiten und speichert; hier liegen die Werkzeuge.
import { getStroke } from './vendor/perfect-freehand.js';

const T = window.__TAURI__;
const inv = (cmd, args) => T.core.invoke(cmd, args);
const me = T.webviewWindow.getCurrentWebviewWindow();

const $ = s => document.querySelector(s);
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const DPR = () => Math.min(window.devicePixelRatio || 1, 2.5);
const COLORS = ['#111111', '#1f3a93', '#c62828', '#00875a'];
const MARKER_COLORS = ['#ffd400', '#7ee081', '#ff8fc7', '#7cc7ff'];

/* Stiftarten: Breite in Punkt, Druckverhalten, Deckkraft */
const PENS = {
  kuli:   { name: 'Kuli',       w: 0.9, color: '#1f3a93', thinning: 0.2,  smoothing: 0.5, streamline: 0.45, opacity: 1 },
  fueller:{ name: 'Füller',     w: 1.4, color: '#1b2a6b', thinning: 0.75, smoothing: 0.6, streamline: 0.35, opacity: 1 },
  blei:   { name: 'Bleistift',  w: 0.8, color: '#4d4d4d', thinning: 0.35, smoothing: 0.4, streamline: 0.3,  opacity: 0.75 },
  filz:   { name: 'Filzstift',  w: 2.4, color: '#111111', thinning: 0,    smoothing: 0.6, streamline: 0.5,  opacity: 1 },
  marker: { name: 'Textmarker', w: 9,   color: '#ffd400', thinning: 0,    smoothing: 0.7, streamline: 0.6,  opacity: 0.45, multiply: true, flat: true },
};
/* Formen: Pfeil, Linie, Rahmen, Kreis, Haken, Kreuz */
const SHAPES = {
  arrow: { name: 'Pfeil', icon: 'M3 21L21 3M12 3h9v9' },
  line: { name: 'Linie', icon: 'M3 21L21 3' },
  rect: { name: 'Rahmen', icon: 'M3 5h18v14H3z' },
  ellipse: { name: 'Kreis', icon: 'M12 4a9 8 0 1 0 0.01 0z' },
  check: { name: 'Haken', icon: 'M3 12l6 6L21 5' },
  cross: { name: 'Kreuz', icon: 'M4 4l16 16M20 4L4 20' },
};
const HINTS = {
  select: 'Klicken wählt aus, Ziehen verschiebt, Entf löscht · PDF-Text markieren: darüberziehen, dann kopieren',
  text: 'Auf die Seite klicken und lostippen',
  pen: 'Schreiben mit Stift, Maus oder Finger – Tasten 1–5 wechseln die Stiftart, die Stifttaste radiert',
  shape: 'Auf der Seite ziehen – Haken und Kreuz auch per Klick. Tasten 1–6 wechseln die Form',
  erase: 'Über Stiftstriche und Formen fahren, um sie zu löschen',
  stamp: 'Stempel rechts wählen und auf die Seite tippen – oder direkt auf die Seite ziehen',
};

// doc.pages: { orig: Originalseite | null (neu), w, h (angezeigt), rot (Zusatzdrehung in Vierteln) }
const doc = { id: 0, name: '', path: '', pages: [], origCount: 0, signed: false };
let anns = [], hist = [], tool = 'select', Z = 1, sel = null, editing = null, armed = null, dirty = false, nid = 1, cur = 0;
let init = {}, stamps = [], pinned = false, penOnly = false;
const srcs = {};
const pen = { kind: 'kuli', set: {} }, txt = { size: 12, color: '#111111' };
const shape = { kind: 'arrow', color: '#c62828', w: 2 };
const dateSt = { title: 'GEPRÜFT', name: '', color: '#c62828', off: false };
// Formularfelder: geladen je Originalseite+Drehung, geänderte Werte je Originalseite+Feld
let fieldCache = {}, fv = {};
const penOf = k => ({ ...PENS[k], ...(pen.set[k] || {}) });

/* ---------- Hilfen ---------- */
const toast = (m, ms = 2800) => { const t = $('#toast'); t.textContent = m; t.classList.add('on'); clearTimeout(toast.t); toast.t = setTimeout(() => t.classList.remove('on'), ms); };
const find = id => anns.find(a => a.id === id);
function setDirty(v) { if (dirty === v || !doc.id) return; dirty = v; inv('set_dirty', { tab: doc.id, dirty: v }).catch(() => {}); status(); drawTabs(); }
const state = () => JSON.stringify({ a: anns, p: doc.pages });
const snap = () => { hist.push(state()); if (hist.length > 200) hist.shift(); setDirty(true); };
const settings = patch => inv('settings_set', { patch }).catch(() => {});

/* ---------- Stempel ---------- */
const loadImg = src => new Promise((ok, no) => { const i = new Image(); i.onload = () => ok(i); i.onerror = no; i.src = src; });
function cleanImage(img, rmWhite) {
  const sc = Math.min(1, 1400 / Math.max(img.width, img.height));
  const c = document.createElement('canvas'); c.width = Math.max(1, Math.round(img.width * sc)); c.height = Math.max(1, Math.round(img.height * sc));
  const x = c.getContext('2d'); x.drawImage(img, 0, 0, c.width, c.height);
  const d = x.getImageData(0, 0, c.width, c.height), p = d.data;
  let x0 = c.width, y0 = c.height, x1 = -1, y1 = -1;
  for (let i = 0; i < p.length; i += 4) {
    if (rmWhite) { const m = Math.min(p[i], p[i + 1], p[i + 2]); if (m > 235) p[i + 3] = 0; else if (m > 200) p[i + 3] = Math.min(p[i + 3], Math.round((235 - m) / 35 * 255)); }
    if (p[i + 3] > 12) { const k = i / 4, px = k % c.width, py = (k - px) / c.width; if (px < x0) x0 = px; if (px > x1) x1 = px; if (py < y0) y0 = py; if (py > y1) y1 = py; }
  }
  x.putImageData(d, 0, 0);
  if (x1 < 0) return null;
  const o = document.createElement('canvas'); o.width = x1 - x0 + 1; o.height = y1 - y0 + 1;
  o.getContext('2d').drawImage(c, x0, y0, o.width, o.height, 0, 0, o.width, o.height);
  return { src: o.toDataURL('image/png'), w: o.width, h: o.height };
}
// Datumsstempel: wird bei jedem Laden mit dem heutigen Datum neu gezeichnet
function dateStampImage() {
  const c = document.createElement('canvas'), x = c.getContext('2d'), k = 2;
  const date = new Date().toLocaleDateString('de-DE', { day: '2-digit', month: '2-digit', year: 'numeric' });
  const lines = [[dateSt.title.trim(), `bold ${30 * k}px Helvetica, Arial, sans-serif`], [date, `${26 * k}px Helvetica, Arial, sans-serif`]];
  if (dateSt.name.trim()) lines.push([dateSt.name.trim(), `${20 * k}px Helvetica, Arial, sans-serif`]);
  const used = lines.filter(l => l[0]);
  let w = 0; used.forEach(([t, f]) => { x.font = f; w = Math.max(w, x.measureText(t).width); });
  const pad = 18 * k, lh = [38, 32, 26].map(v => v * k);
  c.width = Math.ceil(w + pad * 2); c.height = Math.ceil(used.reduce((s, _, i) => s + lh[i], 0) + pad * 1.3);
  x.strokeStyle = x.fillStyle = dateSt.color; x.lineWidth = 4 * k;
  x.beginPath(); x.roundRect(2 * k, 2 * k, c.width - 4 * k, c.height - 4 * k, 10 * k); x.stroke();
  x.textAlign = 'center'; x.textBaseline = 'alphabetic';
  let y = pad * .55; used.forEach(([t, f], i) => { x.font = f; y += lh[i]; x.fillText(t, c.width / 2, y - 8 * k); });
  return { src: c.toDataURL('image/png'), w: c.width, h: c.height };
}
async function loadStamps() {
  try {
    const list = await inv('stamps_list');
    stamps = await Promise.all(list.map(async s => { const i = await loadImg(s.src); srcs[s.id] = s.src; return { ...s, w: i.width, h: i.height }; }));
  } catch (e) { stamps = []; toast(String(e)); }
  const d = dateStampImage(); srcs.__date = d.src;
  if (!dateSt.off) stamps.unshift({ id: '__date', name: 'Datumsstempel (heute)', src: d.src, w: d.w, h: d.h, special: true });
  if (armed && !stamps.some(s => s.id === armed)) armed = null;
  drawCards();
}
function drawCards() {
  $('#cards').innerHTML = stamps.length
    ? stamps.map(s => `<div class="card" tabindex="0" role="button" data-s="${esc(s.id)}" aria-pressed="${armed === s.id}"><div class="pv"><img alt="" src="${s.src}"></div><span>${esc(s.name)}</span><button class="x" data-del="${esc(s.id)}" title="${s.special ? 'Datumsstempel ausblenden' : 'Aus dem Ordner entfernen (landet im Unterordner „Entfernt“)'}" aria-label="Entfernen">×</button></div>`).join('')
      + (stamps.filter(s => !s.special).length < 1 ? '<p class="none">Eigene Unterschriften und Stempel: unten als Bild hinzufügen.</p>' : '')
    : '';
  const ds = $('#dstamp');
  if (ds && dateSt.off) {
    ds.innerHTML = '<button class="btn" id="dsOn">Datumsstempel wieder anzeigen</button>';
    $('#dsOn').onclick = () => { dateSt.off = false; settings({ dateStamp: dateSt }); loadStamps(); };
  } else if (ds && !ds.contains(document.activeElement)) {
    ds.innerHTML = `<label>Datumsstempel – Zeile 1 <input type="text" id="dsTitle" value="${esc(dateSt.title)}"></label><label>Name (optional) <input type="text" id="dsName" value="${esc(dateSt.name)}" placeholder="z. B. M. Muster"></label><div class="row">${['#c62828', '#1f3a93', '#00875a', '#111111'].map(c => `<button class="sw" style="background:${c}" data-dc="${c}" aria-pressed="${dateSt.color === c}" aria-label="Farbe ${c}"></button>`).join('')}</div>`;
    const upd = () => { dateSt.title = $('#dsTitle').value; dateSt.name = $('#dsName').value; refreshDate(); };
    $('#dsTitle').oninput = upd; $('#dsName').oninput = upd;
    $('#dsTitle').onchange = $('#dsName').onchange = () => settings({ dateStamp: dateSt });
    ds.querySelectorAll('[data-dc]').forEach(b => b.onclick = () => { dateSt.color = b.dataset.dc; settings({ dateStamp: dateSt }); refreshDate(); drawCards(); });
  }
  $('#stampDir').textContent = 'Ordner: ' + (init.stamp_dir || '');
}
function refreshDate() {
  const d = dateStampImage(), s = stamps.find(x => x.id === '__date'); srcs.__date = d.src;
  if (s) { Object.assign(s, { src: d.src, w: d.w, h: d.h }); const im = document.querySelector('.card[data-s="__date"] img'); if (im) im.src = d.src; }
}
function armStamp(id) { armed = armed === id ? null : id; if (armed) setTool('stamp'); drawCards(); }
// Ziehen per Pointer (HTML-Drag&Drop ist in der Windows-WebView abgeschaltet)
let cardDrag = null;
$('#cards').addEventListener('pointerdown', e => {
  const c = e.target.closest('.card'); if (!c || e.target.closest('[data-del]')) return;
  cardDrag = { id: c.dataset.s, x: e.clientX, y: e.clientY, ghost: null };
});
addEventListener('pointermove', e => {
  if (!cardDrag) return;
  if (!cardDrag.ghost && Math.hypot(e.clientX - cardDrag.x, e.clientY - cardDrag.y) > 6) {
    const g = document.createElement('img'); g.className = 'ghost'; g.src = srcs[cardDrag.id]; document.body.append(g); cardDrag.ghost = g;
  }
  if (cardDrag.ghost) { cardDrag.ghost.style.left = e.clientX + 'px'; cardDrag.ghost.style.top = e.clientY + 'px'; }
});
addEventListener('pointerup', e => {
  if (!cardDrag) return;
  const d = cardDrag; cardDrag = null;
  if (d.ghost) {
    d.ghost.remove();
    const pg = document.elementFromPoint(e.clientX, e.clientY)?.closest('.pg');
    if (pg) { const p = ptOf(e, pg); placeStamp(d.id, +pg.dataset.i, p.x, p.y); }
    return;
  }
  armStamp(d.id);
});
$('#cards').addEventListener('click', async e => {
  const del = e.target.closest('[data-del]'); if (!del) return;
  if (del.dataset.del === '__date') { dateSt.off = true; settings({ dateStamp: dateSt }); if (armed === '__date') armed = null; toast('Datumsstempel ausgeblendet – unten wieder einschaltbar'); loadStamps(); return; }
  try { await inv('stamp_remove', { id: del.dataset.del }); toast('Stempel in den Unterordner „Entfernt“ verschoben'); } catch (err) { toast(String(err)); }
  loadStamps();
});
$('#cards').addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); const c = e.target.closest('.card'); if (c) armStamp(c.dataset.s); } });
$('#addImg').onclick = () => $('#imgIn').click();
$('#imgIn').onchange = async e => {
  let last = null;
  for (const f of e.target.files) {
    try {
      const u = URL.createObjectURL(f); const r = cleanImage(await loadImg(u), $('#rmWhite').checked); URL.revokeObjectURL(u);
      if (!r) { toast(`${f.name}: Bild ist leer`); continue; }
      last = await inv('stamp_add', { name: f.name.replace(/\.[^.]+$/, ''), png: r.src });
    } catch (err) { toast(`${f.name} konnte nicht gelesen werden`); }
  }
  e.target.value = '';
  await loadStamps();
  if (last) { armed = null; armStamp(last); }
};
$('#dirChoose').onclick = async () => { try { const d = await inv('stamp_dir_choose'); if (d) { init.stamp_dir = d; await loadStamps(); toast('Stempelordner geändert'); } } catch (e) { toast(String(e)); } };
$('#dirOpen').onclick = () => inv('stamp_dir_open').catch(e => toast(String(e)));

/* ---------- Dokument ---------- */
/* ---------- Reiter: mehrere PDFs je Fenster ---------- */
// Jeder Reiter hält den kompletten Bearbeitungsstand; die globalen Variablen zeigen immer den aktiven Reiter.
let tabs = [];
const EMPTY = $('#pages').innerHTML;
const curTab = () => tabs.find(t => t.id === doc.id);
function stash() {
  const t = curTab(); if (!t) return;
  if (editing) document.activeElement?.blur();
  const v = $('#view');
  Object.assign(t, { doc: { ...doc }, anns, hist, cur, dirty, fieldCache, fv, Z, sx: v.scrollLeft, sy: v.scrollTop });
}
function show(t) {
  Object.assign(doc, t.doc); anns = t.anns; hist = t.hist; cur = t.cur || 0; dirty = !!t.dirty; fieldCache = t.fieldCache; fv = t.fv;
  sel = null; editing = null; drag = null;
  document.body.classList.remove('nodoc');
  $('#docName').textContent = doc.name;
  const b = $('#banner'); b.hidden = !doc.signed;
  b.textContent = doc.signed ? 'Dieses PDF ist digital signiert. Änderungen werden angehängt – der signierte Stand bleibt erhalten, Prüfprogramme zeigen aber „nach Signatur geändert“.' : '';
  if (t.Z) { Z = t.Z; build(); const v = $('#view'); v.scrollLeft = t.sx || 0; v.scrollTop = t.sy || 0; } else { build(); fit(); }
  side(); status(); drawTabs();
  inv('tab_activate', { tab: doc.id }).catch(() => {});
}
function showEmpty() {
  Object.assign(doc, { id: 0, name: '', path: '', pages: [], origCount: 0, signed: false });
  anns = []; hist = []; sel = null; editing = null; cur = 0; dirty = false; fieldCache = {}; fv = {};
  io.disconnect(); ioT.disconnect();
  document.body.classList.add('nodoc'); $('#pages').innerHTML = EMPTY; $('#thumbs').innerHTML = ''; $('#docName').textContent = ''; $('#banner').hidden = true;
  side(); status(); drawTabs(); drawRecent();
}
function activate(id) { if (id === doc.id) return; const t = tabs.find(x => x.id === id); if (!t) return; stash(); show(t); }
function addTab(t) {
  stash();
  const i = tabs.findIndex(x => x.id === doc.id);
  tabs.splice(i < 0 ? tabs.length : i + 1, 0, t); show(t);
}
function useDoc(r) {
  addTab({ id: r.doc, doc: { id: r.doc, name: r.name, path: r.path, signed: r.signed, origCount: r.pages.length, pages: r.pages.map((p, i) => ({ orig: i, w: p.w, h: p.h, rot: 0 })) }, anns: [], hist: [], cur: 0, dirty: false, fieldCache: {}, fv: {}, Z: 0 });
}
// Reiter aus der Liste nehmen (Dokument bleibt offen, z. B. weil es in ein anderes Fenster wandert)
function dropTab(id) {
  const i = tabs.findIndex(x => x.id === id); if (i < 0) return;
  tabs.splice(i, 1);
  if (id !== doc.id) { drawTabs(); return; }
  doc.id = 0;
  const next = tabs[Math.min(i, tabs.length - 1)];
  if (next) show(next); else showEmpty();
}
async function closeTab(id, ask = true) {
  const t = tabs.find(x => x.id === id); if (!t) return false;
  if (ask && (id === doc.id ? dirty : t.dirty)) {
    activate(id);
    const a = await askSave(doc.name);
    if (a === 'cancel' || (a === 'save' && !(await save()))) return false;
  }
  if (id === doc.id && editing) document.activeElement?.blur();
  await inv('tab_close', { tab: id }).catch(() => {});
  dropTab(id); return true;
}
function drawTabs() {
  document.body.classList.toggle('has-tabs', tabs.length > 0);
  $('#tabs').innerHTML = tabs.map(t => {
    const on = t.id === doc.id, d = on ? doc : t.doc, dt = on ? dirty : t.dirty;
    return `<div class="tab${on ? ' on' : ''}${dt ? ' dirty' : ''}" role="tab" aria-selected="${on}" data-tab="${t.id}" title="${esc(d.path || d.name)}${dt ? ' – ungespeichert' : ''}"><span class="tn">${esc(d.name)}</span><button class="tx" data-close="${t.id}" title="Reiter schließen" aria-label="Reiter schließen">×</button></div>`;
  }).join('');
}
// Zustand eines Reiters für ein anderes Fenster (inkl. eingefrorener Stempelbilder)
function tabState(t) {
  const sr = {}, take = list => list.forEach(a => { if (a.sid && srcs[a.sid]) sr[a.sid] = srcs[a.sid]; });
  const hist = t.hist.slice(-60); take(t.anns); hist.forEach(h => { try { take(JSON.parse(h).a); } catch {} });
  return { doc: t.doc, anns: t.anns, hist, cur: t.cur, dirty: t.dirty, fieldCache: t.fieldCache, fv: t.fv, srcs: sr };
}
function adoptTab(st) {
  Object.assign(srcs, st.srcs || {});
  const ids = [...st.anns, ...st.hist.flatMap(h => { try { return JSON.parse(h).a; } catch { return []; } })].map(a => +String(a.id).slice(1) || 0);
  nid = Math.max(nid, ...ids, 0) + 1;
  addTab({ id: st.doc.id, doc: st.doc, anns: st.anns, hist: st.hist, cur: st.cur, dirty: st.dirty, fieldCache: st.fieldCache || {}, fv: st.fv || {}, Z: 0 });
}
// Reiter in ein anderes Fenster: auf das Fenster unter dem Mauszeiger (drop) oder in ein neues daneben
async function moveTab(id, drop) {
  if (id === doc.id) stash();
  const t = tabs.find(x => x.id === id); if (!t) return;
  let r;
  try { r = await inv('tab_move', { tab: id, state: tabState(t), drop }); } catch (e) { toast(String(e), 5000); return; }
  if (r !== 'moved') { toast('Zum Vergleichen ein zweites PDF öffnen – dann einen Reiter aus dem Fenster ziehen', 4500); return; }
  dropTab(id);
}
$('#tabs').addEventListener('click', e => { const x = e.target.closest('[data-close]'); if (x) { e.stopPropagation(); closeTab(+x.dataset.close); } });
$('#tabs').addEventListener('auxclick', e => { const t = e.target.closest('.tab'); if (t && e.button === 1) closeTab(+t.dataset.tab); });
$('#tabAdd').onclick = () => openDialog();
// Ziehen: innerhalb der Leiste umsortieren, nach unten oder aus dem Fenster hinaus = eigenes Fenster
let tabDrag = null;
$('#tabs').addEventListener('pointerdown', e => {
  const el = e.target.closest('.tab'); if (!el || e.button !== 0 || e.target.closest('[data-close]')) return;
  tabDrag = { id: +el.dataset.tab, el, x: e.clientX, y: e.clientY, moved: false, out: false, ghost: null };
  el.setPointerCapture(e.pointerId);
});
$('#tabs').addEventListener('pointermove', e => {
  const d = tabDrag; if (!d) return;
  if (!d.moved) { if (Math.hypot(e.clientX - d.x, e.clientY - d.y) < 6) return; d.moved = true; d.el.classList.add('drag'); }
  const bar = $('#tabbar').getBoundingClientRect();
  d.out = e.clientY > bar.bottom + 40 || e.clientY < 0 || e.clientX < 0 || e.clientX > innerWidth || e.clientY > innerHeight;
  if (d.out) {
    if (!d.ghost) {
      // Vorschau: das neue Fenster im Kleinformat, in den Proportionen des aktuellen
      const w = 220, h = Math.round(w * innerHeight / innerWidth);
      d.ghost = document.createElement('div'); d.ghost.className = 'tabghost';
      d.ghost.innerHTML = `<div class="gw" style="width:${w}px;height:${h}px"><div class="gt"><i></i><i></i><i></i><b>${esc(d.el.querySelector('.tn').textContent)}</b></div><div class="gp"><div></div></div></div><span></span>`;
      document.body.append(d.ghost);
    }
    d.ghost.querySelector('span').textContent = tabs.length > 1 ? 'Loslassen: eigenes Fenster – oder auf ein anderes Werkbank-Fenster ziehen' : 'Auf ein anderes Werkbank-Fenster ziehen';
    d.ghost.classList.toggle('only', tabs.length < 2);
    d.ghost.style.left = e.clientX + 'px'; d.ghost.style.top = e.clientY + 'px';
  } else {
    d.ghost?.remove(); d.ghost = null;
    const over = [...$('#tabs').children].find(t => { const r = t.getBoundingClientRect(); return t !== d.el && e.clientX >= r.left && e.clientX <= r.right; });
    if (over) { const r = over.getBoundingClientRect(); if (e.clientX < r.left + r.width / 2) over.before(d.el); else over.after(d.el); }
  }
});
const endTabDrag = e => {
  const d = tabDrag; if (!d) return; tabDrag = null;
  d.ghost?.remove(); d.el.classList.remove('drag');
  if (!d.moved) { activate(d.id); return; }
  const order = [...$('#tabs').children].map(t => +t.dataset.tab);
  tabs.sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
  if (d.out && e.type === 'pointerup') moveTab(d.id, true); else drawTabs();
};
$('#tabs').addEventListener('pointerup', endTabDrag); $('#tabs').addEventListener('pointercancel', endTabDrag);
function nextTab(dir) { if (tabs.length < 2) return; const i = tabs.findIndex(t => t.id === doc.id); activate(tabs[(i + dir + tabs.length) % tabs.length].id); }
// Fragt bei geschützten PDFs nach dem Passwort und versucht es erneut
async function withPassword(name, fn) {
  let password = null;
  for (;;) {
    try { return await fn(password); }
    catch (e) {
      const m = String(e);
      if (m !== 'PASSWORT' && m !== 'PASSWORT_FALSCH') throw e;
      password = await askPassword(name, m === 'PASSWORT_FALSCH');
      if (password == null) return null;
    }
  }
}
function askPassword(name, wrong) {
  const d = $('#pwDlg'), inp = $('#pwIn');
  $('#pwText').textContent = wrong ? 'Das Passwort stimmt nicht. Bitte noch einmal.' : `„${name}“ ist mit einem Passwort geschützt.`;
  inp.value = ''; d.hidden = false; setTimeout(() => inp.focus(), 30);
  return new Promise(ok => {
    const done = v => { d.hidden = true; d.querySelector('form').onsubmit = null; $('#pwCancel').onclick = null; ok(v); };
    d.querySelector('form').onsubmit = e => { e.preventDefault(); done(inp.value); };
    $('#pwCancel').onclick = () => done(null);
  });
}
const baseName = p => String(p).split(/[\\/]/).pop();
async function openPath(path) {
  // Schon offen? Dann nur hinwechseln
  const open = tabs.find(t => (t.id === doc.id ? doc.path : t.doc.path) === path);
  if (open) { activate(open.id); return; }
  try { const r = await withPassword(baseName(path), password => inv('doc_open', { path, password })); if (r) useDoc(r); } catch (e) { toast(String(e), 5000); }
  drawRecent();
}
async function drawRecent() {
  let list = [];
  try { list = (await inv('recent_list')) || []; } catch {}
  $('#recentList').innerHTML = list.length ? '<hr><div class="recent-h">Zuletzt geöffnet</div>' + list.slice(0, 8).map(r => `<button role="menuitem" class="recent" data-recent="${esc(r.path)}" title="${esc(r.path)}"><span>${esc(r.name)}</span></button>`).join('') : '';
  const re = $('#recentEmpty'); if (re) re.innerHTML = list.length ? '<p class="muted">Zuletzt geöffnet</p>' + list.slice(0, 6).map(r => `<button data-recent="${esc(r.path)}" title="${esc(r.path)}">${esc(r.name)}</button>`).join('') : '';
}
document.addEventListener('click', e => { const b = e.target.closest('[data-recent]'); if (b) { closeMenus(); openPath(b.dataset.recent); } });
// Seiten aus einem anderen PDF nach der aktuellen Seite einfügen
async function importPdf(path = null) {
  if (!doc.id) return;
  try {
    const r = await withPassword(path ? baseName(path) : 'PDF', password => inv('doc_import', { tab: doc.id, path, password }));
    if (!r) return;
    snap(); const at = cur + 1, n = r.pages.length;
    doc.pages.splice(at, 0, ...r.pages.map((p, i) => ({ orig: i, src: r.doc, w: p.w, h: p.h, rot: 0 })));
    anns.forEach(a => { if (a.page >= at) a.page += n; });
    build(); status(); setTimeout(() => goPage(at), 50);
    toast(`${n} Seite${n === 1 ? '' : 'n'} aus „${r.name}“ eingefügt`);
  } catch (e) { toast(String(e), 5000); }
}
async function newDoc() {
  try { useDoc(await inv('doc_new')); toast('Neues Dokument – beim Speichern wird nach Ort und Namen gefragt'); } catch (e) { toast(String(e)); }
}
async function openDialog() { try { const p = await inv('open_dialog'); if (p) openPath(p); } catch (e) { toast(String(e)); } }
// Startfläche wird bei jedem leeren Fenster neu gezeichnet – daher Klicks über das Dokument verteilen
document.addEventListener('click', e => { if (e.target.closest('#emptyOpen')) openDialog(); else if (e.target.closest('#emptyNew')) newDoc(); });
const layoutChanged = () => doc.pages.length !== doc.origCount || doc.pages.some((p, i) => p.orig !== i || p.rot % 4 || p.src);

/* ---------- Seiten anzeigen ---------- */
const io = new IntersectionObserver(es => es.forEach(e => { e.target._vis = e.isIntersecting; if (e.isIntersecting) renderPage(+e.target.dataset.i); }), { root: $('#view'), rootMargin: '900px 0px' });
const ioT = new IntersectionObserver(es => es.forEach(e => { if (e.isIntersecting) renderThumb(+e.target.dataset.i); }), { root: $('#thumbs'), rootMargin: '400px 0px' });
function build() {
  io.disconnect(); ioT.disconnect();
  $('#pages').innerHTML = doc.pages.map((p, i) => `<div class="pg${p.orig == null ? ' blank' : ''}" data-i="${i}"><img alt=""><div class="tl"></div><div class="ov"></div><div class="fl"></div></div>`).join('');
  $('#thumbs').innerHTML = doc.pages.map((p, i) => `<button class="th" data-i="${i}"><img alt="" style="aspect-ratio:${p.w}/${p.h}">${i + 1}</button>`).join('');
  document.querySelectorAll('.pg').forEach(p => io.observe(p));
  document.querySelectorAll('.th').forEach(t => ioT.observe(t));
  layout();
}
async function renderPage(i) {
  const pg = document.querySelector(`.pg[data-i="${i}"]`), p = doc.pages[i]; if (!pg || !p || p.orig == null) return;
  loadFields(i); loadText(i);
  const w = Math.round(p.w * Z * DPR()), key = `${p.src || 0}/${p.orig}/${p.rot}/${w}`;
  if (pg.dataset.rk === key) return;
  pg.dataset.rk = key; const id = doc.id;
  try {
    const buf = await inv('render', { doc: p.src || id, page: p.orig, width: w, rot: p.rot });
    if (id !== doc.id || pg.dataset.rk !== key) return;
    const img = pg.querySelector('img'), old = img.src;
    img.src = URL.createObjectURL(new Blob([buf], { type: 'image/jpeg' }));
    if (old.startsWith('blob:')) URL.revokeObjectURL(old);
  } catch (e) { pg.dataset.rk = ''; console.error(e); }
}
async function renderThumb(i) {
  const t = document.querySelector(`.th[data-i="${i}"]`), p = doc.pages[i]; if (!t || !p || t.dataset.done || p.orig == null) return;
  t.dataset.done = 1;
  try { const buf = await inv('render', { doc: p.src || doc.id, page: p.orig, width: Math.round(96 * DPR()), rot: p.rot }); t.querySelector('img').src = URL.createObjectURL(new Blob([buf], { type: 'image/jpeg' })); }
  catch { t.dataset.done = ''; }
}
function layout() {
  document.querySelectorAll('.pg').forEach(el => { const p = doc.pages[el.dataset.i]; el.style.width = p.w * Z + 'px'; el.style.height = p.h * Z + 'px'; });
  $('#zoomLbl').textContent = Math.round(Z * 100) + ' %'; drawAnns(); drawFields();
  document.querySelectorAll('.pg').forEach(pg => drawText(+pg.dataset.i));
}

/* ---------- Text markieren und kopieren ---------- */
// Unsichtbarer Text über dem Seitenbild – die Auswahl kopiert man wie gewohnt (Strg/Cmd+C, Rechtsklick)
const textCache = {};
const tkey = p => `${p.src || doc.id}/${p.orig}/${p.rot}`;
async function loadText(i) {
  const p = doc.pages[i]; if (!p || p.orig == null) return;
  const k = tkey(p); if (textCache[k]) return;
  textCache[k] = [];
  try { textCache[k] = (await inv('page_text', { doc: p.src || doc.id, page: p.orig, rot: p.rot })) || []; } catch (e) { console.error(e); }
  drawText(i);
}
const measure = document.createElement('canvas').getContext('2d');
function drawText(i) {
  const pg = document.querySelector(`.pg[data-i="${i}"]`), p = doc.pages[i]; if (!pg || !p) return;
  const tl = pg.querySelector('.tl'), runs = p.orig == null ? [] : textCache[tkey(p)] || [];
  if (tl.dataset.z === String(Z) && tl.dataset.k === tkey(p) && tl.childElementCount) return;
  // nicht neu aufbauen, solange hier gerade etwas markiert ist
  const s = getSelection(); if (s.rangeCount && !s.isCollapsed && tl.contains(s.anchorNode)) return;
  tl.dataset.z = String(Z); tl.dataset.k = tkey(p);
  const out = [];
  runs.forEach((r, n) => {
    const [x, y, w, h] = r.r; if (!(w > 0 && h > 0)) return;
    if (r.m == null) { measure.font = '100px sans-serif'; r.m = measure.measureText(r.t).width || 1; }
    const fs = h * Z, sx = (w * Z) / (r.m * fs / 100), pad = fs * .6;
    const sp = document.createElement('span'); sp.textContent = r.t;
    // oben/unten aufgepolstert: Zwischenräume zwischen Zeilen treffen noch die Zeile
    // …und nach rechts bis zum Seitenrand, damit ein Zug hinter das Zeilenende nicht ans Seitenende springt
    // links ein Stück Rand, damit man auch knapp vor dem ersten Buchstaben ansetzen kann
    const right = Math.max(0, (p.w - x - w) * Z) / sx, left = Math.min(x, h * 3) * Z;
    sp.style.cssText = `left:${x * Z - left}px;top:${y * Z - pad}px;font-size:${fs}px;padding:${pad}px ${right}px ${pad}px ${left / sx}px;transform:scaleX(${sx})`;
    out.push(sp);
    // Zeilenwechsel bzw. Leerzeichen, damit der kopierte Text lesbar bleibt
    const nx = runs[n + 1]; if (nx) out.push(Math.abs(nx.r[1] - y) > h * .5 ? document.createElement('br') : document.createTextNode(' '));
  });
  tl.replaceChildren(...out);
}

/* ---------- Formularfelder ---------- */
const fkey = (p, f) => `${p.orig}:${f.idx}`;
async function loadFields(i) {
  const p = doc.pages[i]; if (!p || p.orig == null || p.src) return;
  const k = `${p.orig}/${p.rot}`; if (fieldCache[k]) return;
  fieldCache[k] = [];
  try { fieldCache[k] = (await inv('fields', { doc: doc.id, page: p.orig, rot: p.rot })) || []; } catch (e) { console.error(e); }
  if (fieldCache[k].length) { drawFields(); if (!loadFields.told) { loadFields.told = true; toast('Dieses PDF hat Formularfelder – einfach hineinklicken und ausfüllen'); } }
}
function fieldVal(p, f) { const e = fv[fkey(p, f)] || {}; return { value: e.value ?? f.value, checked: e.checked ?? f.checked, sel: e.sel ?? f.sel, edited: !!fv[fkey(p, f)] }; }
function drawFields() {
  document.querySelectorAll('.pg').forEach(pg => {
    const i = +pg.dataset.i, p = doc.pages[i], fl = pg.querySelector('.fl');
    if (!p || !fl || fl.contains(document.activeElement)) return;
    const list = p.orig == null || p.src ? [] : fieldCache[`${p.orig}/${p.rot}`] || [];
    fl.replaceChildren(...list.map(f => {
      const v = fieldVal(p, f), [x, y, w, h] = f.rect, fs = Math.max(7, Math.min(h * .62, 13)) * Z;
      let el;
      if (f.kind === 'check' || f.kind === 'radio') { el = document.createElement('input'); el.type = 'checkbox'; el.className = 'fld chk' + (f.kind === 'radio' ? ' radio' : ''); el.checked = v.checked; }
      else if (f.kind === 'combo' || f.kind === 'list') { el = document.createElement('select'); el.className = 'fld'; el.innerHTML = (v.sel < 0 ? '<option value="-1"></option>' : '') + f.options.map((o, k) => `<option value="${k}">${esc(o)}</option>`).join(''); el.value = String(v.sel); }
      else { el = document.createElement(f.multiline ? 'textarea' : 'input'); el.className = 'fld'; el.value = v.value; el.spellcheck = false; }
      if (v.edited) el.classList.add('edited');
      el.title = f.name; el.disabled = f.readonly; el.dataset.f = f.idx;
      Object.assign(el.style, { left: x * Z + 'px', top: y * Z + 'px', width: w * Z + 'px', height: h * Z + 'px', fontSize: fs + 'px' });
      const set = patch => { fv[fkey(p, f)] = { ...(fv[fkey(p, f)] || {}), ...patch }; el.classList.add('edited'); setDirty(true); };
      el.oninput = el.onchange = () => {
        if (el.type === 'checkbox') {
          if (f.kind === 'radio') {
            if (!el.checked) { el.checked = true; return; }
            list.filter(o => o.kind === 'radio' && o.name === f.name && o !== f).forEach(o => { fv[fkey(p, o)] = { checked: false }; });
            set({ checked: true }); drawFields();
          } else set({ checked: el.checked });
        } else if (el.tagName === 'SELECT') set({ sel: +el.value });
        else set({ value: el.value });
      };
      return el;
    }));
  });
}
// Für das Speichern: geänderte Felder mit ihrem Seitenindex im neuen Dokument
function formEdits() {
  const out = [];
  doc.pages.forEach((p, i) => {
    if (p.orig == null || p.src) return;
    for (const [k, e] of Object.entries(fv)) {
      const [o, idx] = k.split(':').map(Number);
      if (o !== p.orig) continue;
      const f = Object.entries(fieldCache).filter(([c]) => c.startsWith(o + '/')).flatMap(([, v]) => v).find(x => x.idx === idx);
      if (f?.kind === 'radio' && !e.checked) continue;
      out.push({ page: i, idx, value: e.value ?? null, checked: e.checked ?? null, sel: e.sel ?? null });
    }
  });
  return out;
}
let rT; const rerender = () => { clearTimeout(rT); rT = setTimeout(() => document.querySelectorAll('.pg').forEach(p => { if (p._vis) renderPage(+p.dataset.i); }), 140); };
function setZoom(z, keep) {
  if (!doc.id) return;
  const v = $('#view'), ax = keep ? keep.x : v.clientWidth / 2, ay = keep ? keep.y : v.clientHeight / 2;
  const fx = (v.scrollLeft + ax) / Z, fy = (v.scrollTop + ay) / Z;
  Z = Math.max(.25, Math.min(5, z)); layout();
  v.scrollLeft = fx * Z - ax; v.scrollTop = fy * Z - ay;
  rerender(); status();
}
const fit = () => { if (!doc.pages.length) return; const w = $('#view').clientWidth - (innerWidth < 720 ? 32 : 48); setZoom(Math.min(1.6, w / Math.max(...doc.pages.map(s => s.w)))); };
$('#zoomIn').onclick = () => setZoom(Z * 1.2); $('#zoomOut').onclick = () => setZoom(Z / 1.2); $('#zoomFit').onclick = fit;
$('#view').addEventListener('wheel', e => { if (!e.ctrlKey) return; e.preventDefault(); const r = $('#view').getBoundingClientRect(); setZoom(Z * Math.exp(-e.deltaY / 300), { x: e.clientX - r.left, y: e.clientY - r.top }); }, { passive: false });
$('#thumbs').addEventListener('click', e => { const b = e.target.closest('.th'); if (b) goPage(+b.dataset.i); });
const goPage = i => document.querySelector(`.pg[data-i="${i}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
$('#view').addEventListener('scroll', () => { const v = $('#view'), mid = v.scrollTop + v.clientHeight / 3; let c = 0; document.querySelectorAll('.pg').forEach(p => { if (p.offsetTop <= mid) c = +p.dataset.i; }); if (c !== cur) { cur = c; status(); document.querySelector(`.th[data-i="${c}"]`)?.scrollIntoView({ block: 'nearest' }); } });

/* ---------- Seiten bearbeiten ---------- */
function pageAdd() {
  const p = doc.pages[cur]; snap();
  doc.pages.splice(cur + 1, 0, { orig: null, w: p.w, h: p.h, rot: 0 });
  anns.forEach(a => { if (a.page > cur) a.page++; });
  build(); status(); setTimeout(() => goPage(cur + 1), 50); toast(`Leere Seite ${cur + 2} eingefügt`);
}
function pageDel() {
  if (doc.pages.length < 2) { toast('Die letzte Seite kann nicht gelöscht werden'); return; }
  snap(); const i = cur;
  doc.pages.splice(i, 1);
  anns = anns.filter(a => a.page !== i); anns.forEach(a => { if (a.page > i) a.page--; });
  sel = null; cur = Math.min(i, doc.pages.length - 1); build(); side(); status(); toast(`Seite ${i + 1} gelöscht – Strg+Z holt sie zurück`);
}
// Dreht die angezeigte Seite um eine Vierteldrehung (dir 1 = rechts) und nimmt die Anmerkungen mit
function pageRot(dir) {
  const i = cur, p = doc.pages[i], W = p.w, H = p.h; snap();
  const f = dir > 0 ? (x, y) => [H - y, x] : (x, y) => [y, W - x];
  for (const a of anns.filter(a => a.page === i)) {
    if (a.type === 'ink') a.pts = a.pts.map(([x, y, q]) => [...f(x, y), q]);
    else if (a.type === 'shape') { [a.x1, a.y1] = f(a.x1, a.y1); [a.x2, a.y2] = f(a.x2, a.y2); }
    else { const bw = a.type === 'img' ? a.w : 0, bh = a.type === 'img' ? a.h : a.size; const [cx, cy] = f(a.x + bw / 2, a.y + bh / 2); a.x = cx - bw / 2; a.y = cy - bh / 2; }
  }
  if (p.orig == null) Object.assign(p, { w: H, h: W }); else Object.assign(p, { w: H, h: W, rot: (p.rot + dir + 4) % 4 });
  build(); status();
}

/* ---------- Anmerkungen ---------- */
function outline(a) {
  const k = PENS[a.kind] || PENS.fueller;
  return getStroke(a.pts, { size: a.w * 2, thinning: k.thinning, smoothing: k.smoothing, streamline: k.streamline, simulatePressure: a.sim && k.thinning > 0, last: true, start: { cap: !k.flat }, end: { cap: !k.flat } });
}
// Linienzüge einer Form in Seitenpunkten
function shapeLines(a) {
  const { x1, y1, x2, y2 } = a, dx = x2 - x1, dy = y2 - y1;
  switch (a.kind) {
    case 'line': return [[[x1, y1], [x2, y2]]];
    case 'arrow': {
      const L = Math.hypot(dx, dy) || 1, ux = dx / L, uy = dy / L, hl = Math.min(L * .45, 6 + a.w * 4);
      return [[[x1, y1], [x2, y2]], [[x2 - ux * hl - uy * hl * .6, y2 - uy * hl + ux * hl * .6], [x2, y2], [x2 - ux * hl + uy * hl * .6, y2 - uy * hl - ux * hl * .6]]];
    }
    case 'rect': return [[[x1, y1], [x2, y1], [x2, y2], [x1, y2], [x1, y1]]];
    case 'ellipse': { const cx = (x1 + x2) / 2, cy = (y1 + y2) / 2, rx = Math.abs(dx) / 2, ry = Math.abs(dy) / 2; return [Array.from({ length: 65 }, (_, k) => { const t = k / 64 * Math.PI * 2; return [cx + rx * Math.cos(t), cy + ry * Math.sin(t)]; })]; }
    case 'check': return [[[x1, y1 + dy * .55], [x1 + dx * .38, y2], [x2, y1]]];
    case 'cross': return [[[x1, y1], [x2, y2]], [[x2, y1], [x1, y2]]];
  }
  return [];
}
const linesD = ls => ls.map(l => 'M' + l.map(p => p[0].toFixed(2) + ' ' + p[1].toFixed(2)).join('L')).join('');
function polyD(o) {
  if (o.length < 3) return '';
  const m = (a, b) => [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2], f = n => n.toFixed(2);
  const s = m(o[0], o[1]); let d = `M${f(s[0])} ${f(s[1])}`;
  for (let i = 1; i <= o.length; i++) { const a = o[i % o.length], c = m(a, o[(i + 1) % o.length]); d += `Q${f(a[0])} ${f(a[1])} ${f(c[0])} ${f(c[1])}`; }
  return d + 'Z';
}
function mk(a) {
  const s = doc.pages[a.page];
  if (a.type === 'shape') {
    const NS = 'http://www.w3.org/2000/svg', g = document.createElementNS(NS, 'svg'), d = linesD(shapeLines(a));
    g.setAttribute('class', 'ink an' + (sel === a.id ? ' sel' : '')); g.setAttribute('viewBox', `0 0 ${s.w} ${s.h}`); g.dataset.id = a.id;
    const p = document.createElementNS(NS, 'path'); p.setAttribute('d', d); p.setAttribute('fill', 'none'); p.setAttribute('stroke', a.color); p.setAttribute('stroke-width', a.w); p.setAttribute('stroke-linecap', 'round'); p.setAttribute('stroke-linejoin', 'round');
    const hit = document.createElementNS(NS, 'path'); hit.setAttribute('d', d); hit.setAttribute('class', 'hit'); hit.setAttribute('stroke-width', Math.max(a.w, 10 / Z));
    g.append(p, hit); return g;
  }
  if (a.type === 'ink') {
    const g = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    g.setAttribute('class', 'ink an' + (sel === a.id ? ' sel' : '')); g.setAttribute('viewBox', `0 0 ${s.w} ${s.h}`); g.dataset.id = a.id;
    if (a.multiply) g.style.mixBlendMode = 'multiply';
    const p = document.createElementNS('http://www.w3.org/2000/svg', 'path'); p.setAttribute('d', polyD(outline(a))); p.setAttribute('fill', a.color);
    if (a.opacity < 1) p.setAttribute('fill-opacity', a.opacity);
    g.append(p); return g;
  }
  const d = document.createElement('div'); d.dataset.id = a.id; d.style.left = a.x * Z + 'px'; d.style.top = a.y * Z + 'px';
  if (a.type === 'text') { d.className = 'an txt' + (sel === a.id ? ' sel' : ''); d.style.fontSize = a.size * Z + 'px'; d.style.color = a.color; d.textContent = a.text; }
  else { d.className = 'an img' + (sel === a.id ? ' sel' : ''); d.style.width = a.w * Z + 'px'; d.style.height = a.h * Z + 'px'; const im = document.createElement('img'); im.alt = ''; im.src = srcs[a.sid] || ''; d.append(im, Object.assign(document.createElement('i'), { className: 'h' })); }
  return d;
}
function drawAnns(only) {
  document.querySelectorAll('.pg').forEach(p => {
    const i = +p.dataset.i; if (only != null && only !== i) return;
    const ov = p.querySelector('.ov'); if (editing && ov.contains(document.activeElement)) return;
    // Textmarker zuerst, damit Schrift und Striche darüber liegen
    ov.replaceChildren(...anns.filter(a => a.page === i).sort((x, y) => (y.multiply ? 1 : 0) - (x.multiply ? 1 : 0)).map(mk));
  });
}
// Laufende Textbearbeitung sauber abschließen (leere Felder verschwinden)
function endEdit() {
  if (!editing) return; const id = editing; editing = null;
  const el = document.querySelector(`.txt[data-id="${id}"]`); if (el) { el.onblur = null; el.blur(); }
  const a = find(id); if (a && !a.text.trim()) { anns = anns.filter(x => x !== a); if (sel === id) sel = null; }
}
function startEdit(id) {
  if (editing && editing !== id) endEdit();
  editing = id; sel = id; drawAnns(); const el = document.querySelector(`.txt[data-id="${id}"]`); if (!el) return;
  try { el.contentEditable = 'plaintext-only'; } catch { el.contentEditable = 'true'; }
  if (el.contentEditable !== 'plaintext-only') el.contentEditable = 'true';
  el.focus(); const r = document.createRange(); r.selectNodeContents(el); r.collapse(false); const s = getSelection(); s.removeAllRanges(); s.addRange(r);
  el.oninput = () => { const a = find(id); if (a) { a.text = el.innerText.replace(/\n$/, ''); setDirty(true); } };
  el.onkeydown = e => { if (e.key === 'Escape') el.blur(); };
  el.onblur = () => { if (editing !== id) return; endEdit(); drawAnns(); side(); status(); };
  side();
}

/* ---------- Werkzeuge & Zeiger ---------- */
function setTool(t) {
  tool = t; document.body.classList.remove('t-select', 't-text', 't-pen', 't-shape', 't-erase', 't-stamp'); document.body.classList.add('t-' + t);
  document.querySelectorAll('#tools .tb').forEach(b => b.setAttribute('aria-pressed', b.dataset.t === t));
  if (t !== 'select' && t !== 'text') { sel = null; drawAnns(); }
  side(); status();
}
$('#tools').addEventListener('click', e => { const b = e.target.closest('[data-t]'); if (b) setTool(b.dataset.t); });
const ptOf = (e, pg) => { const r = pg.getBoundingClientRect(); return { x: (e.clientX - r.left) / Z, y: (e.clientY - r.top) / Z }; };
// Bild-Stempel bleiben vollständig auf der Seite
function keepOnPage(a) {
  const p = doc.pages[a.page]; if (!p || a.type !== 'img') return;
  if (a.w > p.w) { a.h = a.h * p.w / a.w; a.w = p.w; }
  if (a.h > p.h) { a.w = a.w * p.h / a.h; a.h = p.h; }
  a.x = Math.max(0, Math.min(p.w - a.w, a.x)); a.y = Math.max(0, Math.min(p.h - a.h, a.y));
}
function placeStamp(sid, page, x, y) {
  const s = stamps.find(t => t.id === sid); if (!s || !doc.id) return;
  // Datumsstempel: Bild einfrieren, damit spätere Änderungen nichts Gesetztes verändern
  if (s.special) { sid = '__d' + Date.now().toString(36) + nid; srcs[sid] = s.src; }
  const w = s.special ? Math.min(130, s.w / 4) : s.w >= s.h * 1.8 ? 150 : 90, h = w * s.h / s.w; snap();
  const a = { id: 'a' + nid++, type: 'img', page, sid, x: x - w / 2, y: y - h / 2, w, h };
  keepOnPage(a); anns.push(a); sel = a.id; setTool('select'); drawAnns(); status();
}
function eraseAt(i, p) {
  const r = 5 / Z; let hit = false;
  anns = anns.filter(a => {
    if ((a.type !== 'ink' && a.type !== 'shape') || a.page !== i) return true;
    const near = a.type === 'ink' ? a.pts.some(q => Math.hypot(q[0] - p.x, q[1] - p.y) < r + a.w)
      : shapeLines(a).some(l => l.some((q, k) => k > 0 && segDist(p, l[k - 1], q) < r + a.w));
    if (near) hit = true; return !near;
  });
  if (hit) { setDirty(true); drawAnns(i); status(); }
}
function segDist(p, a, b) {
  const dx = b[0] - a[0], dy = b[1] - a[1], L = dx * dx + dy * dy, t = L ? Math.max(0, Math.min(1, ((p.x - a[0]) * dx + (p.y - a[1]) * dy) / L)) : 0;
  return Math.hypot(p.x - a[0] - t * dx, p.y - a[1] - t * dy);
}
let drag = null;
$('#view').addEventListener('pointerdown', e => {
  const pg = e.target.closest('.pg'); if (!pg || !doc.id) return;
  const i = +pg.dataset.i, p = ptOf(e, pg), el = e.target.closest('[data-id]'), a = el && find(el.dataset.id);
  if (editing && a && a.id === editing) return;
  const penEraser = e.pointerType === 'pen' && (e.buttons & 32);
  if (tool === 'erase' || penEraser) { e.preventDefault(); hist.push(state()); drag = { mode: 'erase', pg, i }; pg.setPointerCapture(e.pointerId); eraseAt(i, p); return; }
  if (tool === 'pen') {
    if (penOnly && e.pointerType !== 'pen') return;
    e.preventDefault(); snap();
    const k = penOf(pen.kind), sim = e.pointerType !== 'pen';
    const n = { id: 'a' + nid++, type: 'ink', page: i, kind: pen.kind, pts: [[p.x, p.y, sim ? .5 : e.pressure || .5]], color: k.color, w: k.w, sim, opacity: k.opacity, multiply: !!k.multiply };
    anns.push(n); drag = { mode: 'ink', a: n, pg }; pg.setPointerCapture(e.pointerId); drawAnns(i); return;
  }
  if (tool === 'shape') {
    e.preventDefault(); snap();
    const n = { id: 'a' + nid++, type: 'shape', page: i, kind: shape.kind, x1: p.x, y1: p.y, x2: p.x, y2: p.y, color: shape.color, w: shape.w };
    anns.push(n); drag = { mode: 'shape', a: n, pg }; pg.setPointerCapture(e.pointerId); return;
  }
  if (tool === 'text') {
    e.preventDefault(); if (a && a.type === 'text') { startEdit(a.id); return; }
    endEdit(); snap(); const n = { id: 'a' + nid++, type: 'text', page: i, x: p.x, y: p.y - txt.size * .6, text: '', size: txt.size, color: txt.color };
    anns.push(n); setTimeout(() => startEdit(n.id)); return;
  }
  if (tool === 'stamp') { if (armed) placeStamp(armed, i, p.x, p.y); else toast('Erst rechts einen Stempel auswählen'); return; }
  if (!a) { sel = null; drawAnns(); side(); return; }
  e.preventDefault();
  if (sel === a.id && a.type === 'text' && !e.target.classList.contains('h') && e.detail > 1) { startEdit(a.id); return; }
  sel = a.id; drawAnns(i); side();
  drag = { mode: e.target.classList.contains('h') ? 'size' : 'move', a, pg, x0: e.clientX, y0: e.clientY, o: JSON.parse(JSON.stringify(a)), before: state(), moved: false };
  pg.setPointerCapture(e.pointerId);
});
$('#view').addEventListener('pointermove', e => {
  if (!drag) return; const { a, pg } = drag;
  if (drag.mode === 'erase') { eraseAt(drag.i, ptOf(e, pg)); return; }
  if (drag.mode === 'shape') {
    const p = ptOf(e, pg); a.x2 = p.x; a.y2 = p.y;
    if (e.shiftKey && (a.kind === 'rect' || a.kind === 'ellipse' || a.kind === 'check' || a.kind === 'cross')) { const m = Math.max(Math.abs(a.x2 - a.x1), Math.abs(a.y2 - a.y1)); a.x2 = a.x1 + Math.sign(a.x2 - a.x1 || 1) * m; a.y2 = a.y1 + Math.sign(a.y2 - a.y1 || 1) * m; }
    drawAnns(a.page); return;
  }
  if (drag.mode === 'ink') {
    const evs = e.getCoalescedEvents ? e.getCoalescedEvents() : [e];
    for (const ev of evs.length ? evs : [e]) { const p = ptOf(ev, pg), l = a.pts[a.pts.length - 1]; if (Math.hypot(p.x - l[0], p.y - l[1]) > .4 / Z) a.pts.push([p.x, p.y, a.sim ? .5 : ev.pressure || .5]); }
    drawAnns(a.page); return;
  }
  const dx = (e.clientX - drag.x0) / Z, dy = (e.clientY - drag.y0) / Z;
  if (!drag.moved) { if (Math.hypot(dx, dy) * Z < 3) return; drag.moved = true; hist.push(drag.before); setDirty(true); }
  if (drag.mode === 'size') { a.w = Math.max(12, drag.o.w + dx); a.h = a.w * drag.o.h / drag.o.w; }
  else if (a.type === 'ink') a.pts = drag.o.pts.map(([x, y, q]) => [x + dx, y + dy, q]);
  else if (a.type === 'shape') Object.assign(a, { x1: drag.o.x1 + dx, y1: drag.o.y1 + dy, x2: drag.o.x2 + dx, y2: drag.o.y2 + dy });
  else { a.x = drag.o.x + dx; a.y = drag.o.y + dy; }
  keepOnPage(a);
  drawAnns(a.page);
});
const endDrag = () => {
  if (!drag) return;
  if (drag.mode === 'erase' && hist.length && hist[hist.length - 1] === state()) hist.pop();
  if (drag.mode === 'shape') {
    const a = drag.a, small = Math.hypot(a.x2 - a.x1, a.y2 - a.y1) < 4;
    // Klick ohne Ziehen: Haken/Kreuz in Standardgröße, sonst verwerfen
    if (small && (a.kind === 'check' || a.kind === 'cross')) Object.assign(a, { x1: a.x1 - 8, y1: a.y1 - 8, x2: a.x1 + 8, y2: a.y1 + 8 });
    else if (small) { anns = anns.filter(x => x !== a); hist.pop(); }
    drawAnns(a.page);
  }
  drag = null; side(); status();
};
$('#view').addEventListener('pointerup', endDrag); $('#view').addEventListener('pointercancel', endDrag);
$('#view').addEventListener('dblclick', e => { const el = e.target.closest('.txt'); if (el && tool === 'select') startEdit(el.dataset.id); });
function del() { if (!sel) return; snap(); anns = anns.filter(a => a.id !== sel); sel = null; drawAnns(); side(); status(); }
function undo() {
  if (!hist.length) { toast('Nichts zum Rückgängigmachen'); return; }
  const s = JSON.parse(hist.pop()), pagesChanged = JSON.stringify(s.p) !== JSON.stringify(doc.pages);
  anns = s.a; doc.pages = s.p; sel = null; editing = null;
  if (pagesChanged) { cur = Math.min(cur, doc.pages.length - 1); build(); } else drawAnns();
  side(); status();
}
$('#undoBtn').onclick = undo;

/* ---------- Seitenleiste ---------- */
const sideWanted = () => pinned || ['pen', 'text', 'stamp', 'shape'].includes(tool) || !!sel;
function penPreview(k) {
  const p = PENS[k], pts = []; for (let i = 0; i <= 24; i++) { const t = i / 24; pts.push([6 + 58 * t, 15 + 7 * Math.sin(t * 6.3), .25 + .75 * Math.sin(t * Math.PI)]); }
  const o = getStroke(pts, { size: Math.min(p.w * 2, 12) * 1.6, thinning: p.thinning, smoothing: p.smoothing, streamline: p.streamline, start: { cap: !p.flat }, end: { cap: !p.flat }, last: true });
  return `<svg viewBox="0 0 70 30" aria-hidden="true"><path d="${polyD(o)}" fill="${penOf(k).color}" fill-opacity="${p.opacity}"/></svg>`;
}
function side() {
  document.body.classList.toggle('side-open', sideWanted());
  $('#sideBtn').setAttribute('aria-pressed', pinned);
  const a = sel && find(sel), P = $('#props'); let h = '';
  document.body.classList.toggle('stamps-on', tool === 'stamp' || (a && a.type === 'img'));
  const sw = (list, cur, attr) => list.map(c => `<button class="sw" style="background:${c}" data-${attr}="${c}" aria-pressed="${cur === c}" aria-label="Farbe ${c}"></button>`).join('');
  if (a && a.type === 'ink') {
    h = `<h2>${esc((PENS[a.kind] || PENS.fueller).name)}-Strich</h2><div class="row">${sw(a.multiply ? MARKER_COLORS : COLORS, a.color, 'pc')}</div><div class="row"><label>Stärke <input type="range" id="penW" min="0.4" max="${a.multiply ? 20 : 6}" step="0.1" value="${a.w}"></label></div><div class="row"><button class="btn" id="delBtn">Löschen</button></div>`;
  } else if (tool === 'pen') {
    const k = penOf(pen.kind);
    h = `<h2>Stift</h2><div class="kinds">${Object.keys(PENS).map((id, n) => `<button class="kind" data-kind="${id}" aria-pressed="${pen.kind === id}" title="${esc(PENS[id].name)} (${n + 1})">${penPreview(id)}${esc(PENS[id].name)}</button>`).join('')}</div>`
      + `<div class="row">${sw(k.multiply ? MARKER_COLORS : COLORS, k.color, 'pc')}</div><div class="row"><label>Stärke <input type="range" id="penW" min="0.4" max="${k.multiply ? 20 : 6}" step="0.1" value="${k.w}"></label></div>`
      + `<div class="row"><label><input type="checkbox" id="penOnly" ${penOnly ? 'checked' : ''}> Nur der Stift schreibt (Finger scrollt)</label></div><p class="note">Druckstufen von Grafiktablett und Surface-Stift werden übernommen.</p>`;
  } else if (tool === 'shape' || (a && a.type === 'shape')) {
    const o = a && a.type === 'shape' ? a : shape;
    h = `<h2>${a ? esc(SHAPES[a.kind].name) : 'Formen'}</h2>` + (a ? '' : `<div class="kinds">${Object.keys(SHAPES).map((k, n) => `<button class="kind" data-shape="${k}" aria-pressed="${shape.kind === k}" title="${esc(SHAPES[k].name)} (${n + 1})"><svg viewBox="-2 -2 28 28" aria-hidden="true"><path d="${SHAPES[k].icon}" fill="none" stroke="${shape.color}" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>${esc(SHAPES[k].name)}</button>`).join('')}</div>`)
      + `<div class="row">${sw(COLORS, o.color, 'sc')}</div><div class="row"><label>Stärke <input type="range" id="shW" min="0.5" max="8" step="0.25" value="${o.w}"></label></div>`
      + (a ? `<div class="row"><button class="btn" id="delBtn">Löschen</button></div>` : `<p class="note">Ziehen zeichnet die Form, mit Umschalt quadratisch. Haken und Kreuz gehen auch per Klick.</p>`);
  } else if (tool === 'text' || (a && a.type === 'text')) {
    const o = a && a.type === 'text' ? a : txt;
    h = `<h2>Text</h2><div class="row"><label>Größe <input type="number" id="txS" min="6" max="96" value="${o.size}"> pt</label></div><div class="row">${sw(COLORS, o.color, 'tc')}</div>`
      + (a ? `<div class="row"><button class="btn" id="delBtn">Löschen</button></div>` : `<p class="note">Klick auf die Seite legt ein Textfeld an. Mehrzeilig mit Enter.</p>`);
  } else if (a && a.type === 'img') {
    h = `<h2>Stempel</h2><p class="muted">${Math.round(a.w)} × ${Math.round(a.h)} pt auf Seite ${a.page + 1}. Ecke unten rechts zieht die Größe.</p><div class="row"><button class="btn" id="allBtn">Auf alle Seiten setzen</button><button class="btn" id="delBtn">Löschen</button></div>`;
  } else h = `<h2>Auswahl</h2><p class="muted">Nichts ausgewählt. Tasten: V Auswählen, T Text, P Stift, F Formen, E Radierer, S Stempel.</p>`;
  P.innerHTML = h;
  const setPen = patch => { pen.set[pen.kind] = { ...(pen.set[pen.kind] || {}), ...patch }; settings({ pens: pen.set }); };
  P.querySelectorAll('[data-kind]').forEach(b => b.onclick = () => { pen.kind = b.dataset.kind; settings({ penKind: pen.kind }); side(); });
  P.querySelectorAll('[data-pc]').forEach(b => b.onclick = () => { if (a && a.type === 'ink') { snap(); a.color = b.dataset.pc; drawAnns(); } else setPen({ color: b.dataset.pc }); side(); });
  P.querySelectorAll('[data-tc]').forEach(b => b.onclick = () => { if (a && a.type === 'text') { snap(); a.color = b.dataset.tc; drawAnns(); } else { txt.color = b.dataset.tc; settings({ textColor: txt.color }); } side(); });
  const pw = $('#penW'); if (pw) { pw.oninput = () => { const v = +pw.value; if (a && a.type === 'ink') { a.w = v; setDirty(true); drawAnns(); } else pen.set[pen.kind] = { ...(pen.set[pen.kind] || {}), w: v }; }; pw.onchange = () => { if (!a) setPen({}); else side(); }; }
  const po = $('#penOnly'); if (po) po.onchange = () => { penOnly = po.checked; document.body.classList.toggle('penonly', penOnly); settings({ penOnly }); };
  const ts = $('#txS'); if (ts) ts.onchange = () => { const v = Math.max(6, Math.min(96, +ts.value || 12)); if (a && a.type === 'text') { snap(); a.size = v; drawAnns(); } else { txt.size = v; settings({ textSize: v }); } };
  P.querySelectorAll('[data-shape]').forEach(b => b.onclick = () => { shape.kind = b.dataset.shape; settings({ shape }); side(); status(); });
  P.querySelectorAll('[data-sc]').forEach(b => b.onclick = () => { if (a && a.type === 'shape') { snap(); a.color = b.dataset.sc; drawAnns(); } else { shape.color = b.dataset.sc; settings({ shape }); } side(); });
  const shw = $('#shW'); if (shw) { shw.oninput = () => { if (a && a.type === 'shape') { a.w = +shw.value; setDirty(true); drawAnns(); } else shape.w = +shw.value; }; shw.onchange = () => { if (!a) settings({ shape }); }; }
  const db = $('#delBtn'); if (db) db.onclick = del;
  const ab = $('#allBtn'); if (ab) ab.onclick = () => { snap(); let n = 0; doc.pages.forEach((s, i) => { if (i !== a.page && !anns.some(x => x.page === i && x.sid === a.sid)) { anns.push({ ...a, id: 'a' + nid++, page: i }); n++; } }); drawAnns(); status(); toast(`${n} weitere Seite${n === 1 ? '' : 'n'} gestempelt`); };
  $('#saveNote').textContent = !doc.id ? 'Noch kein Dokument geöffnet.' : doc.path ? `„Speichern“ schreibt direkt in „${doc.name}“. Bei DocuWare „Bearbeiten“: speichern und das Fenster schließen – DocuWare lädt die Datei wieder hoch.` : 'Neues Dokument – beim ersten Speichern fragt die Werkbank nach Ort und Namen.';
}
$('#sideBtn').onclick = () => { pinned = !sideWanted(); if (!pinned && sideWanted()) { sel = null; if (['pen', 'text', 'stamp', 'shape'].includes(tool)) setTool('select'); drawAnns(); } side(); settings({ sidePinned: pinned }); };
function status() {
  $('#stPage').innerHTML = doc.id ? `Seite <b>${cur + 1}</b> von ${doc.pages.length}` : '';
  $('#stCount').textContent = doc.id ? `${anns.length} Element${anns.length === 1 ? '' : 'e'}` : '';
  $('#stDirty').innerHTML = doc.id ? (dirty ? '<b>Ungespeicherte Änderungen</b>' : 'Gespeichert') : '';
  $('#stHint').textContent = doc.id ? (tool === 'pen' ? `${PENS[pen.kind].name} – ` : tool === 'shape' ? `${SHAPES[shape.kind].name} – ` : '') + HINTS[tool] : '';
  document.querySelectorAll('.th').forEach(t => t.classList.toggle('on', +t.dataset.i === cur));
}

/* ---------- Menüs ---------- */
function closeMenus() { document.querySelectorAll('.menu .pop').forEach(p => { p.hidden = true; p.previousElementSibling.setAttribute('aria-expanded', 'false'); }); }
document.querySelectorAll('.menu > [aria-haspopup]').forEach(b => b.onclick = e => {
  e.stopPropagation(); const pop = b.nextElementSibling, open = pop.hidden; closeMenus();
  if (open) { if (pop.contains($('#recentList'))) drawRecent(); if (pop.id === 'morePop') buildMore(); pop.hidden = false; b.setAttribute('aria-expanded', 'true'); pop.querySelector('button:not([disabled])')?.focus(); }
});
document.addEventListener('pointerdown', e => { if (!e.target.closest('.menu')) closeMenus(); });
document.querySelectorAll('.pop').forEach(p => p.addEventListener('click', e => { const b = e.target.closest('[data-cmd]'); if (b) { closeMenus(); command(b.dataset.cmd); } }));
/* ---------- Überlauf: was nicht in die Kopfleiste passt, wandert ins ⋯-Menü ---------- */
// Reihenfolge = was zuerst ausgelagert wird
const OVF = ['#zoomGrp', '#printBtn', '#sideBtn', '#pageMenu', '#tools'];
let moreTargets = [];
function fitHeader() {
  const h = $('header'), more = $('#moreMenu');
  OVF.forEach(s => $(s).classList.remove('ovf')); more.hidden = false;
  let n = 0;
  while (h.scrollWidth > h.clientWidth + 1 && n < OVF.length) $(OVF[n++]).classList.add('ovf');
  more.hidden = n === 0;
  if (n === 0 && !$('#morePop').hidden) closeMenus();
}
function buildMore() {
  moreTargets = []; const out = [];
  const item = (b, label, extra = '') => {
    const m = /^(.*?)\s*\(([^)]+)\)$/.exec(label) || [0, label, ''];
    moreTargets.push(b);
    return `<button role="menuitem" data-mi="${moreTargets.length - 1}"${b.getAttribute('aria-pressed') === 'true' ? ' class="on"' : ''}>${esc(m[1])}${extra}${m[2] ? `<kbd>${esc(m[2])}</kbd>` : ''}</button>`;
  };
  for (const s of OVF) {
    const el = $(s); if (!el.classList.contains('ovf')) continue;
    if (out.length) out.push('<hr>');
    if (s === '#pageMenu') { out.push(...[...el.querySelectorAll('.pop [data-cmd]')].map(b => b.outerHTML)); continue; }
    const bs = el.matches('button') ? [el] : [...el.querySelectorAll('button')];
    for (const b of bs) out.push(item(b, b.title || b.getAttribute('aria-label') || b.textContent.trim(), b.id === 'zoomFit' ? ` – ${esc($('#zoomLbl').textContent)}` : ''));
  }
  $('#morePop').innerHTML = out.join('');
}
$('#morePop').addEventListener('click', e => { const b = e.target.closest('[data-mi]'); if (!b) return; closeMenus(); moreTargets[+b.dataset.mi]?.click(); });
new ResizeObserver(() => fitHeader()).observe($('header'));
function command(c) {
  const needDoc = !['new', 'open', 'close', 'update'].includes(c);
  if (needDoc && !doc.id) return;
  ({ new: newDoc, open: openDialog, save: () => save(), 'save-as': () => save(true), 'save-close': saveClose, close: () => me.close(), import: () => importPdf(), print: printDoc,
     'tab-close': () => closeTab(doc.id), 'tab-split': () => moveTab(doc.id, false),
     update: () => checkUpdate(true), 'page-add': pageAdd, 'page-del': pageDel, 'page-rot-r': () => pageRot(1), 'page-rot-l': () => pageRot(-1) })[c]?.();
}

/* ---------- Speichern & Schließen ---------- */
function wire(a) {
  if (a.type === 'text') return { type: 'text', page: a.page, x: a.x, y: a.y, size: a.size, color: a.color, text: a.text };
  if (a.type === 'img') return { type: 'img', page: a.page, x: a.x, y: a.y, w: a.w, h: a.h, png: srcs[a.sid] || '' };
  if (a.type === 'shape') return { type: 'shape', page: a.page, color: a.color, width: a.w, lines: shapeLines(a) };
  return { type: 'ink', page: a.page, color: a.color, opacity: a.opacity ?? 1, multiply: !!a.multiply, outline: outline(a).map(([x, y]) => [x, y]) };
}
const edits = () => ({
  anns: anns.filter(a => a.type !== 'text' || a.text.trim()).map(wire),
  layout: layoutChanged() ? doc.pages.map(p => ({ orig: p.orig, w: p.w, h: p.h, rot: p.rot, src: p.src || null })) : null,
  forms: formEdits(),
});
// Drucken: Druckfassung mit allen Änderungen erzeugen, Seiten als Bilder (150 dpi) einsetzen, Druckdialog öffnen
async function printDoc() {
  if (!doc.id) return;
  if (editing) document.activeElement?.blur();
  toast('Druck wird vorbereitet …', 8000);
  let r;
  try {
    r = await inv('print_prepare', { tab: doc.id, ...edits() });
    const area = $('#printArea');
    area.querySelectorAll('img').forEach(i => URL.revokeObjectURL(i.src));
    const imgs = await Promise.all(r.pages.map(async (p, i) => {
      const buf = await inv('render', { doc: r.doc, page: i, width: Math.round(p.w / 72 * 150), rot: 0 });
      const im = new Image(); im.alt = ''; im.src = URL.createObjectURL(new Blob([buf], { type: 'image/jpeg' })); await im.decode().catch(() => {});
      const d = document.createElement('div'); d.className = 'pp'; d.append(im); return d;
    }));
    area.replaceChildren(...imgs);
    toast('Druckdialog wird geöffnet', 1500);
    await inv('print_now');
  } catch (e) { toast('Drucken fehlgeschlagen: ' + e, 6000); }
  finally { if (r) inv('doc_close', { doc: r.doc }).catch(() => {}); }
}
let saving = false;
async function save(asNew) {
  if (!doc.id || saving) return false;
  if (editing) document.activeElement?.blur();
  saving = true; $('#saveBtn').disabled = true;
  try {
    const r = await inv('doc_save', { tab: doc.id, ...edits(), saveAs: !!asNew || !doc.path });
    if (!r) return false;
    doc.name = r.name; doc.path = r.path; $('#docName').textContent = r.name;
    setDirty(false); side(); drawTabs();
    toast(r.incremental ? `Gespeichert in „${r.name}“ (Original bleibt erhalten, Änderungen angehängt)` : `Gespeichert in „${r.name}“`);
    return true;
  } catch (e) { toast('Speichern fehlgeschlagen: ' + e, 6000); return false; }
  finally { saving = false; $('#saveBtn').disabled = false; }
}
// Speichern & schließen: schließt den Reiter – beim letzten Reiter das Fenster (für DocuWare „Bearbeiten“)
async function saveClose() {
  if (dirty && !(await save())) return;
  if (tabs.length > 1) closeTab(doc.id, false); else inv('close_now');
}
$('#saveBtn').onclick = () => save(); $('#printBtn').onclick = () => printDoc();
const dlg = $('#closeDlg');
function askSave(name) {
  $('#cdText').textContent = `„${name}“ wurde bearbeitet.`; dlg.hidden = false; $('#cdSave').focus();
  return new Promise(ok => {
    const done = v => { dlg.hidden = true; $('#cdCancel').onclick = $('#cdDiscard').onclick = $('#cdSave').onclick = null; ok(v); };
    $('#cdCancel').onclick = () => done('cancel'); $('#cdDiscard').onclick = () => done('discard'); $('#cdSave').onclick = () => done('save');
  });
}
// Fenster schließen: für jeden ungespeicherten Reiter nachfragen
me.listen('close-requested', async () => {
  if (!dlg.hidden) return;
  for (const t of [...tabs]) {
    if (!(t.id === doc.id ? dirty : t.dirty)) continue;
    activate(t.id);
    const a = await askSave(doc.name);
    if (a === 'cancel' || (a === 'save' && !(await save()))) return;
  }
  inv('close_now');
});
me.listen('load', e => openPath(e.payload));
me.listen('tab-adopt', e => adoptTab(e.payload));
me.onDragDropEvent(e => { if (e.payload.type === 'drop') { const p = e.payload.paths.find(x => /\.pdf$/i.test(x)); if (p) openPath(p); } });

addEventListener('keydown', e => {
  const mod = e.ctrlKey || e.metaKey, k = e.key.toLowerCase();
  if (!dlg.hidden) { if (e.key === 'Escape') $('#cdCancel').click(); return; }
  if (!$('#pwDlg').hidden) { if (e.key === 'Escape') $('#pwCancel').click(); return; }
  if (e.key === 'Escape' && document.querySelector('.pop:not([hidden])')) { closeMenus(); return; }
  if (mod && k === 's') { e.preventDefault(); save(e.shiftKey); return; }
  if (mod && k === 'o') { e.preventDefault(); openDialog(); return; }
  if (mod && k === 'n') { e.preventDefault(); newDoc(); return; }
  if (mod && k === 'p') { e.preventDefault(); printDoc(); return; }
  if (mod && e.key === 'Enter') { e.preventDefault(); saveClose(); return; }
  if (mod && k === 'w') { e.preventDefault(); if (doc.id) closeTab(doc.id); else me.close(); return; }
  if ((e.ctrlKey && e.key === 'Tab') || (mod && (e.key === 'PageDown' || e.key === 'PageUp'))) { e.preventDefault(); nextTab(e.shiftKey || e.key === 'PageUp' ? -1 : 1); return; }
  if (mod && (k === '+' || k === '=')) { e.preventDefault(); setZoom(Z * 1.2); return; }
  if (mod && k === '-') { e.preventDefault(); setZoom(Z / 1.2); return; }
  if (mod && k === '0') { e.preventDefault(); fit(); return; }
  if (document.activeElement?.isContentEditable || /INPUT|TEXTAREA|SELECT/.test(document.activeElement?.tagName)) return;
  if (mod && k === 'z') { e.preventDefault(); undo(); return; }
  if (e.key === 'Delete' || e.key === 'Backspace') { e.preventDefault(); del(); return; }
  if (e.key === 'Escape') { sel = null; armed = null; drawAnns(); drawCards(); side(); return; }
  if (mod || e.altKey || !doc.id) return;
  if (k === 'r') { pageRot(e.shiftKey ? -1 : 1); return; }
  if (tool === 'shape' && /^[1-6]$/.test(e.key)) { shape.kind = Object.keys(SHAPES)[+e.key - 1]; settings({ shape }); side(); status(); return; }
  if (tool === 'pen' && /^[1-5]$/.test(e.key)) { pen.kind = Object.keys(PENS)[+e.key - 1]; settings({ penKind: pen.kind }); side(); status(); return; }
  const m = { v: 'select', t: 'text', p: 'pen', f: 'shape', e: 'erase', s: 'stamp' }[k]; if (m) setTool(m);
});
let rz; addEventListener('resize', () => { clearTimeout(rz); rz = setTimeout(() => { if (innerWidth < 720) fit(); }, 200); });

/* ---------- Updates ---------- */
// Prüft bei jedem Programmstart (im ersten Fenster) und auf Wunsch über das Datei-Menü
async function checkUpdate(manual) {
  if (init.selftest) return;
  if (!manual && !init.check_update) return;
  if (manual) toast('Suche nach Updates …');
  try {
    const u = await inv('update_check');
    if (!u) { if (manual) toast(`PDF Werkbank ${init.version} ist aktuell`); return; }
    $('#updText').textContent = `PDF Werkbank ${u.version} ist verfügbar (installiert: ${u.current}).` + (u.notes ? ' ' + u.notes.split('\n')[0].slice(0, 140) : '');
    $('#updBar').hidden = false;
    $('#updLater').onclick = () => { $('#updBar').hidden = true; };
    $('#updGo').onclick = installUpdate;
  } catch (e) { if (manual) toast(String(e), 6000); else console.warn(e); }
}
async function installUpdate() {
  if (dirty && !(await save())) { toast('Erst speichern, dann aktualisieren'); return; }
  $('#updGo').disabled = $('#updLater').disabled = true;
  $('#updText').textContent = 'Update wird geladen …';
  const off = await me.listen('update-progress', e => {
    const { got, total } = e.payload;
    $('#updText').textContent = total ? `Update wird geladen … ${Math.round(got / total * 100)} %` : `Update wird geladen … ${(got / 1e6).toFixed(1)} MB`;
  });
  try { await inv('update_install'); }
  catch (e) { toast(String(e), 7000); $('#updText').textContent = 'Update fehlgeschlagen.'; $('#updGo').disabled = $('#updLater').disabled = false; }
  finally { off(); }
}

/* ---------- Selbsttest (Start mit --selftest datei.pdf) ---------- */
async function selftest() {
  const r = { ok: false };
  try {
    if (!doc.id) throw new Error('kein Dokument geladen');
    // Textebene zum Markieren
    await loadText(0); drawText(0); r.textSpans = document.querySelectorAll('.pg[data-i="0"] .tl span').length;
    const c = document.createElement('canvas'); c.width = 320; c.height = 110; const x = c.getContext('2d');
    x.fillStyle = '#fff'; x.fillRect(0, 0, 320, 110); x.strokeStyle = '#1f3a93'; x.lineWidth = 7; x.lineCap = 'round';
    x.beginPath(); x.moveTo(14, 80); x.bezierCurveTo(70, -10, 130, 140, 190, 40); x.bezierCurveTo(230, -5, 260, 100, 306, 50); x.stroke();
    const st = cleanImage(c, true);
    await inv('stamp_add', { name: 'Selbsttest Unterschrift', png: st.src }); await loadStamps();
    placeStamp(stamps.find(t => !t.special).id, 0, 380, 640);
    anns.push({ id: 'a' + nid++, type: 'text', page: 0, x: 60, y: 90, text: 'Selbsttest äöü ß € – Werkbank\nzweite Zeile', size: 14, color: '#c62828' });
    Object.keys(PENS).forEach((kind, n) => {
      const k = PENS[kind], pts = [];
      for (let i = 0; i <= 50; i++) { const t = i / 50; pts.push([80 + 260 * t, 300 + n * 40 + 10 * Math.sin(t * 9), .2 + .8 * Math.sin(t * Math.PI)]); }
      anns.push({ id: 'a' + nid++, type: 'ink', page: 0, kind, pts, color: k.color, w: k.w, sim: false, opacity: k.opacity, multiply: !!k.multiply });
    });
    placeStamp('__date', 0, 160, 700);
    Object.keys(SHAPES).forEach((kind, n) => anns.push({ id: 'a' + nid++, type: 'shape', page: 0, kind, x1: 380 + (n % 3) * 60, y1: 300 + Math.floor(n / 3) * 60, x2: 420 + (n % 3) * 60, y2: 340 + Math.floor(n / 3) * 60, color: '#c62828', w: 2 }));
    cur = 0; pageAdd();
    anns.push({ id: 'a' + nid++, type: 'text', page: 1, x: 60, y: 80, text: 'Eingefügte leere Seite', size: 18, color: '#00875a' });
    cur = 1; await importPdf(doc.path);
    anns.push({ id: 'a' + nid++, type: 'text', page: 2, x: 60, y: 120, text: 'Angehängt aus zweitem PDF', size: 18, color: '#1f3a93' });
    drawAnns(); setDirty(true);
    r.saved = await save(); r.ok = !!r.saved && doc.pages.length === 2 + doc.origCount; r.anns = anns.length; r.pages = doc.pages.length; r.dirtyAfter = dirty;
    // Reiter: zweites Dokument, hin und her wechseln, dann in ein eigenes Fenster verschieben
    const first = doc.id, path = doc.path; await newDoc(); const second = doc.id;
    activate(first); r.tabSwitch = doc.id === first && doc.pages.length === r.pages;
    await moveTab(second, false); r.tabsAfterMove = tabs.length;
    r.ok = r.ok && r.tabSwitch && tabs.length === 1 && doc.path === path && r.textSpans > 0;
  } catch (e) { r.error = String(e); }
  await inv('selftest_done', { result: r, path: doc.path || null });
}

/* ---------- Start ---------- */
(async () => {
  try { init = await inv('initial'); } catch (e) { toast(String(e), 8000); return; }
  if (init.error) { $('#banner').hidden = false; $('#banner').textContent = init.error; }
  const s = init.settings || {};
  if (s.pens && typeof s.pens === 'object') pen.set = s.pens;
  if (PENS[s.penKind]) pen.kind = s.penKind;
  if (s.textColor) txt.color = s.textColor; if (s.textSize) txt.size = s.textSize;
  penOnly = !!s.penOnly; document.body.classList.toggle('penonly', penOnly);
  pinned = !!s.sidePinned;
  if (s.shape && SHAPES[s.shape.kind]) Object.assign(shape, s.shape);
  if (s.dateStamp) Object.assign(dateSt, s.dateStamp);
  side(); status();
  // Stempel im Hintergrund laden – das PDF soll nicht darauf warten
  const stampsLoaded = loadStamps();
  drawRecent();
  $('#verLbl').textContent = init.version ? 'v' + init.version : '';
  setTimeout(() => checkUpdate(false), 1500);
  drawTabs();
  if (init.adopt) adoptTab(init.adopt);
  else if (init.file) await openPath(init.file);
  else if (init.blank) await newDoc();
  await stampsLoaded;
  if (init.selftest && !init.adopt) selftest();
})();
