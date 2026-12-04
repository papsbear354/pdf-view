// PDF Werkbank – Oberfläche. PDFium (Rust) zeichnet die Seiten und speichert; hier liegen die Werkzeuge.
import { getStroke } from './vendor/perfect-freehand.js';

const T = window.__TAURI__;
const inv = (cmd, args) => T.core.invoke(cmd, args);
const me = T.webviewWindow.getCurrentWebviewWindow();

const $ = s => document.querySelector(s);
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const DPR = () => Math.min(window.devicePixelRatio || 1, 2.5);
const COLORS = ['#111111', '#1f3a93', '#c62828', '#00875a'];
const HINTS = {
  select: 'Klicken wählt aus, Ziehen verschiebt, Entf löscht, Doppelklick bearbeitet Text',
  text: 'Auf die Seite klicken und lostippen',
  pen: 'Mit Stift, Maus oder Finger schreiben – die hintere Stifttaste radiert',
  erase: 'Über Stiftstriche fahren, um sie zu löschen',
  stamp: 'Stempel rechts wählen und auf die Seite tippen – oder direkt auf die Seite ziehen',
};

const doc = { id: 0, name: '', path: '', sizes: [], signed: false };
let anns = [], hist = [], tool = 'select', Z = 1, sel = null, editing = null, armed = null, dirty = false, nid = 1, cur = 0;
let init = {}, stamps = [];
const srcs = {};
const pen = { color: '#1f3a93', w: 1.4 }, txt = { size: 12, color: '#111111' };
let penOnly = false;

/* ---------- Hilfen ---------- */
const toast = (m, ms = 2800) => { const t = $('#toast'); t.textContent = m; t.classList.add('on'); clearTimeout(toast.t); toast.t = setTimeout(() => t.classList.remove('on'), ms); };
const find = id => anns.find(a => a.id === id);
function setDirty(v) { if (dirty === v) return; dirty = v; inv('set_dirty', { dirty: v }).catch(() => {}); status(); }
const snap = () => { hist.push(JSON.stringify(anns)); if (hist.length > 200) hist.shift(); setDirty(true); };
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
async function loadStamps() {
  try {
    const list = await inv('stamps_list');
    stamps = await Promise.all(list.map(async s => { const i = await loadImg(s.src); srcs[s.id] = s.src; return { ...s, w: i.width, h: i.height }; }));
  } catch (e) { stamps = []; toast(String(e)); }
  if (armed && !stamps.some(s => s.id === armed)) armed = null;
  drawCards();
}
function drawCards() {
  $('#cards').innerHTML = stamps.length
    ? stamps.map(s => `<div class="card" tabindex="0" role="button" data-s="${esc(s.id)}" aria-pressed="${armed === s.id}"><div class="pv"><img alt="" src="${s.src}"></div><span>${esc(s.name)}</span><button class="x" data-del="${esc(s.id)}" title="Aus dem Ordner entfernen (landet im Unterordner „Entfernt“)" aria-label="Entfernen">×</button></div>`).join('')
    : '<p class="none">Noch keine Stempel. Füge eine Unterschrift oder einen Stempel als Bild hinzu.</p>';
  $('#stampDir').textContent = 'Ordner: ' + (init.stamp_dir || '');
}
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
  armed = armed === d.id ? null : d.id; if (armed) setTool('stamp'); drawCards();
});
$('#cards').addEventListener('click', async e => {
  const del = e.target.closest('[data-del]'); if (!del) return;
  try { await inv('stamp_remove', { id: del.dataset.del }); toast('Stempel in den Unterordner „Entfernt“ verschoben'); } catch (err) { toast(String(err)); }
  loadStamps();
});
$('#cards').addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); const c = e.target.closest('.card'); if (c) { armed = armed === c.dataset.s ? null : c.dataset.s; if (armed) setTool('stamp'); drawCards(); } } });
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
  if (last) { armed = last; setTool('stamp'); drawCards(); }
};
$('#dirChoose').onclick = async () => { try { const d = await inv('stamp_dir_choose'); if (d) { init.stamp_dir = d; await loadStamps(); toast('Stempelordner geändert'); } } catch (e) { toast(String(e)); } };
$('#dirOpen').onclick = () => inv('stamp_dir_open').catch(e => toast(String(e)));

/* ---------- Dokument öffnen & Seiten zeigen ---------- */
async function openPath(path) {
  if (doc.id && dirty) { await inv('open_new_window', { path }); return; }
  try {
    const r = await inv('doc_open', { path });
    Object.assign(doc, { id: r.doc, name: r.name, path: r.path, sizes: r.pages, signed: r.signed });
    anns = []; hist = []; sel = null; editing = null; cur = 0; dirty = false;
    document.body.classList.remove('nodoc');
    $('#docName').textContent = r.name;
    const b = $('#banner');
    b.hidden = !r.signed;
    b.textContent = r.signed ? 'Dieses PDF ist digital signiert. Änderungen werden angehängt – der signierte Stand bleibt erhalten, Prüfprogramme zeigen aber „nach Signatur geändert“.' : '';
    build(); fit(); side(); status();
  } catch (e) { toast(String(e), 5000); }
}
async function openDialog() { try { const p = await inv('open_dialog'); if (p) openPath(p); } catch (e) { toast(String(e)); } }
$('#openBtn').onclick = openDialog; $('#emptyOpen').onclick = openDialog;

const io = new IntersectionObserver(es => es.forEach(e => {
  const el = e.target; el._vis = e.isIntersecting;
  if (e.isIntersecting) el.classList.contains('th') ? renderThumb(+el.dataset.i) : renderPage(+el.dataset.i);
}), { root: $('#view'), rootMargin: '900px 0px' });
const ioT = new IntersectionObserver(es => es.forEach(e => { if (e.isIntersecting) renderThumb(+e.target.dataset.i); }), { root: $('#thumbs'), rootMargin: '400px 0px' });

function build() {
  io.disconnect(); ioT.disconnect();
  $('#pages').innerHTML = doc.sizes.map((s, i) => `<div class="pg" data-i="${i}"><img alt=""><div class="ov"></div></div>`).join('');
  $('#thumbs').innerHTML = doc.sizes.map((s, i) => `<button class="th" data-i="${i}"><img alt="" style="aspect-ratio:${s.w}/${s.h}">${i + 1}</button>`).join('');
  document.querySelectorAll('.pg').forEach(p => io.observe(p));
  document.querySelectorAll('.th').forEach(t => ioT.observe(t));
}
async function renderPage(i) {
  const pg = document.querySelector(`.pg[data-i="${i}"]`); if (!pg) return;
  const w = Math.round(doc.sizes[i].w * Z * DPR());
  if (pg.dataset.rw == w) return;
  pg.dataset.rw = w; const id = doc.id;
  try {
    const buf = await inv('render', { doc: id, page: i, width: w });
    if (id !== doc.id || pg.dataset.rw != w) return;
    const img = pg.querySelector('img'), old = img.src;
    img.src = URL.createObjectURL(new Blob([buf], { type: 'image/jpeg' }));
    if (old.startsWith('blob:')) URL.revokeObjectURL(old);
  } catch (e) { pg.dataset.rw = ''; console.error(e); }
}
async function renderThumb(i) {
  const t = document.querySelector(`.th[data-i="${i}"]`); if (!t || t.dataset.done) return;
  t.dataset.done = 1;
  try { const buf = await inv('render', { doc: doc.id, page: i, width: Math.round(96 * DPR()) }); t.querySelector('img').src = URL.createObjectURL(new Blob([buf], { type: 'image/jpeg' })); }
  catch { t.dataset.done = ''; }
}
function layout() {
  document.querySelectorAll('.pg').forEach(p => { const s = doc.sizes[p.dataset.i]; p.style.width = s.w * Z + 'px'; p.style.height = s.h * Z + 'px'; });
  $('#zoomLbl').textContent = Math.round(Z * 100) + ' %'; drawAnns();
}
let rT; const rerender = () => { clearTimeout(rT); rT = setTimeout(() => document.querySelectorAll('.pg').forEach(p => { if (p._vis) renderPage(+p.dataset.i); }), 140); };
function setZoom(z, keep) {
  if (!doc.id) return;
  const v = $('#view'), oldZ = Z, ax = keep ? keep.x : v.clientWidth / 2, ay = keep ? keep.y : v.clientHeight / 2;
  const fx = (v.scrollLeft + ax) / oldZ, fy = (v.scrollTop + ay) / oldZ;
  Z = Math.max(.25, Math.min(5, z)); layout();
  v.scrollLeft = fx * Z - ax; v.scrollTop = fy * Z - ay;
  rerender(); status();
}
const fit = () => { if (!doc.sizes.length) return; const w = $('#view').clientWidth - (innerWidth < 720 ? 32 : 48); setZoom(Math.min(1.6, w / Math.max(...doc.sizes.map(s => s.w)))); };
$('#zoomIn').onclick = () => setZoom(Z * 1.2); $('#zoomOut').onclick = () => setZoom(Z / 1.2); $('#zoomFit').onclick = fit;
$('#view').addEventListener('wheel', e => { if (!e.ctrlKey) return; e.preventDefault(); const r = $('#view').getBoundingClientRect(); setZoom(Z * Math.exp(-e.deltaY / 300), { x: e.clientX - r.left, y: e.clientY - r.top }); }, { passive: false });
$('#thumbs').addEventListener('click', e => { const b = e.target.closest('.th'); if (b) document.querySelector(`.pg[data-i="${b.dataset.i}"]`).scrollIntoView({ behavior: 'smooth', block: 'start' }); });
$('#view').addEventListener('scroll', () => { const v = $('#view'), mid = v.scrollTop + v.clientHeight / 3; let c = 0; document.querySelectorAll('.pg').forEach(p => { if (p.offsetTop <= mid) c = +p.dataset.i; }); if (c !== cur) { cur = c; status(); document.querySelector(`.th[data-i="${c}"]`)?.scrollIntoView({ block: 'nearest' }); } });

/* ---------- Anmerkungen ---------- */
const outline = a => getStroke(a.pts, { size: a.w * 2.4, thinning: a.sim ? 0.45 : 0.65, smoothing: 0.6, streamline: 0.4, simulatePressure: a.sim, last: true });
function polyD(o) {
  if (o.length < 3) return '';
  const m = (a, b) => [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2], f = n => n.toFixed(2);
  const s = m(o[0], o[1]); let d = `M${f(s[0])} ${f(s[1])}`;
  for (let i = 1; i <= o.length; i++) { const a = o[i % o.length], c = m(a, o[(i + 1) % o.length]); d += `Q${f(a[0])} ${f(a[1])} ${f(c[0])} ${f(c[1])}`; }
  return d + 'Z';
}
function mk(a) {
  const s = doc.sizes[a.page];
  if (a.type === 'ink') {
    const g = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    g.setAttribute('class', 'ink an' + (sel === a.id ? ' sel' : '')); g.setAttribute('viewBox', `0 0 ${s.w} ${s.h}`); g.dataset.id = a.id;
    const p = document.createElementNS('http://www.w3.org/2000/svg', 'path'); p.setAttribute('d', polyD(outline(a))); p.setAttribute('fill', a.color); g.append(p);
    return g;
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
    ov.replaceChildren(...anns.filter(a => a.page === i).map(mk));
  });
}
function startEdit(id) {
  editing = id; sel = id; drawAnns(); const el = document.querySelector(`.txt[data-id="${id}"]`); if (!el) return;
  try { el.contentEditable = 'plaintext-only'; } catch { el.contentEditable = 'true'; }
  if (el.contentEditable !== 'plaintext-only') el.contentEditable = 'true';
  el.focus(); const r = document.createRange(); r.selectNodeContents(el); r.collapse(false); const s = getSelection(); s.removeAllRanges(); s.addRange(r);
  el.oninput = () => { const a = find(id); if (a) { a.text = el.innerText.replace(/\n$/, ''); setDirty(true); } };
  el.onkeydown = e => { if (e.key === 'Escape') el.blur(); };
  el.onblur = () => { const a = find(id); editing = null; if (a && !a.text.trim()) { anns = anns.filter(x => x !== a); sel = null; } drawAnns(); side(); status(); };
  side();
}

/* ---------- Werkzeuge & Zeiger ---------- */
function setTool(t) {
  tool = t; document.body.classList.remove('t-select', 't-text', 't-pen', 't-erase', 't-stamp'); document.body.classList.add('t-' + t);
  document.querySelectorAll('#tools .tb').forEach(b => b.setAttribute('aria-pressed', b.dataset.t === t));
  if (t !== 'select' && t !== 'text') { sel = null; drawAnns(); }
  side(); status();
}
$('#tools').addEventListener('click', e => { const b = e.target.closest('[data-t]'); if (b) setTool(b.dataset.t); });
const ptOf = (e, pg) => { const r = pg.getBoundingClientRect(); return { x: (e.clientX - r.left) / Z, y: (e.clientY - r.top) / Z }; };
function placeStamp(sid, page, x, y) {
  const s = stamps.find(t => t.id === sid); if (!s || !doc.id) return;
  const w = s.w >= s.h * 1.8 ? 150 : 90, h = w * s.h / s.w; snap();
  const a = { id: 'a' + nid++, type: 'img', page, sid, x: x - w / 2, y: y - h / 2, w, h };
  anns.push(a); sel = a.id; setTool('select'); drawAnns(); status();
}
function eraseAt(i, p) {
  const r = 5 / Z; let hit = false;
  anns = anns.filter(a => {
    if (a.type !== 'ink' || a.page !== i) return true;
    const near = a.pts.some(q => Math.hypot(q[0] - p.x, q[1] - p.y) < r + a.w * 1.4);
    if (near) hit = true; return !near;
  });
  if (hit) { setDirty(true); drawAnns(i); status(); }
}
let drag = null;
$('#view').addEventListener('pointerdown', e => {
  const pg = e.target.closest('.pg'); if (!pg || !doc.id) return;
  const i = +pg.dataset.i, p = ptOf(e, pg), el = e.target.closest('[data-id]'), a = el && find(el.dataset.id);
  if (editing && a && a.id === editing) return;
  const penEraser = e.pointerType === 'pen' && (e.buttons & 32);
  if (tool === 'erase' || penEraser) { e.preventDefault(); hist.push(JSON.stringify(anns)); drag = { mode: 'erase', pg, i }; pg.setPointerCapture(e.pointerId); eraseAt(i, p); return; }
  if (tool === 'pen') {
    if (penOnly && e.pointerType !== 'pen') return;
    e.preventDefault(); snap();
    const sim = e.pointerType !== 'pen';
    const n = { id: 'a' + nid++, type: 'ink', page: i, pts: [[p.x, p.y, sim ? .5 : e.pressure || .5]], color: pen.color, w: pen.w, sim };
    anns.push(n); drag = { mode: 'ink', a: n, pg }; pg.setPointerCapture(e.pointerId); drawAnns(i); return;
  }
  if (tool === 'text') {
    e.preventDefault(); if (a && a.type === 'text') { startEdit(a.id); return; }
    snap(); const n = { id: 'a' + nid++, type: 'text', page: i, x: p.x, y: p.y - txt.size * .6, text: '', size: txt.size, color: txt.color };
    anns.push(n); setTimeout(() => startEdit(n.id)); return;
  }
  if (tool === 'stamp') { if (armed) placeStamp(armed, i, p.x, p.y); else toast('Erst rechts einen Stempel auswählen'); return; }
  if (!a) { sel = null; drawAnns(); side(); return; }
  e.preventDefault();
  if (sel === a.id && a.type === 'text' && !e.target.classList.contains('h') && e.detail > 1) { startEdit(a.id); return; }
  sel = a.id; drawAnns(i); side();
  drag = { mode: e.target.classList.contains('h') ? 'size' : 'move', a, pg, x0: e.clientX, y0: e.clientY, o: JSON.parse(JSON.stringify(a)), moved: false };
  pg.setPointerCapture(e.pointerId);
});
$('#view').addEventListener('pointermove', e => {
  if (!drag) return; const { a, pg } = drag;
  if (drag.mode === 'erase') { eraseAt(drag.i, ptOf(e, pg)); return; }
  if (drag.mode === 'ink') {
    const evs = e.getCoalescedEvents ? e.getCoalescedEvents() : [e];
    for (const ev of evs.length ? evs : [e]) { const p = ptOf(ev, pg), l = a.pts[a.pts.length - 1]; if (Math.hypot(p.x - l[0], p.y - l[1]) > .4 / Z) a.pts.push([p.x, p.y, a.sim ? .5 : ev.pressure || .5]); }
    drawAnns(a.page); return;
  }
  const dx = (e.clientX - drag.x0) / Z, dy = (e.clientY - drag.y0) / Z;
  if (!drag.moved) { if (Math.hypot(dx, dy) * Z < 3) return; drag.moved = true; hist.push(JSON.stringify(anns.map(x => x.id === a.id ? drag.o : x))); setDirty(true); }
  if (drag.mode === 'size') { a.w = Math.max(12, drag.o.w + dx); a.h = a.w * drag.o.h / drag.o.w; }
  else if (a.type === 'ink') a.pts = drag.o.pts.map(([x, y, q]) => [x + dx, y + dy, q]);
  else { a.x = drag.o.x + dx; a.y = drag.o.y + dy; }
  drawAnns(a.page);
});
const endDrag = () => { if (drag) { if (drag.mode === 'erase' && hist.length && hist[hist.length - 1] === JSON.stringify(anns)) hist.pop(); drag = null; side(); status(); } };
$('#view').addEventListener('pointerup', endDrag); $('#view').addEventListener('pointercancel', endDrag);
$('#view').addEventListener('dblclick', e => { const el = e.target.closest('.txt'); if (el && tool === 'select') startEdit(el.dataset.id); });
function del() { if (!sel) return; snap(); anns = anns.filter(a => a.id !== sel); sel = null; drawAnns(); side(); status(); }
function undo() { if (!hist.length) { toast('Nichts zum Rückgängigmachen'); return; } anns = JSON.parse(hist.pop()); sel = null; editing = null; drawAnns(); side(); status(); }
$('#undoBtn').onclick = undo;

/* ---------- Seitenleiste & Status ---------- */
function side() {
  const a = sel && find(sel), P = $('#props'); let h = '';
  const sw = (cur, attr) => COLORS.map(c => `<button class="sw" style="background:${c}" data-${attr}="${c}" aria-pressed="${cur === c}" aria-label="Farbe ${c}"></button>`).join('');
  if (tool === 'pen' || (a && a.type === 'ink')) {
    const o = a && a.type === 'ink' ? a : pen;
    h = `<h2>Stift</h2><div class="row">${sw(o.color, 'pc')}</div><div class="row"><label>Stärke <input type="range" id="penW" min="0.4" max="5" step="0.1" value="${o.w}"></label></div>`
      + (a ? `<div class="row"><button class="btn" id="delBtn">Löschen</button></div>` : `<div class="row"><label><input type="checkbox" id="penOnly" ${penOnly ? 'checked' : ''}> Nur der Stift schreibt (Finger scrollt)</label></div><p class="note">Druckstufen von Grafiktablett und Surface-Stift werden übernommen.</p>`);
  } else if (tool === 'text' || (a && a.type === 'text')) {
    const o = a && a.type === 'text' ? a : txt;
    h = `<h2>Text</h2><div class="row"><label>Größe <input type="number" id="txS" min="6" max="96" value="${o.size}"> pt</label></div><div class="row">${sw(o.color, 'tc')}</div>`
      + (a ? `<div class="row"><button class="btn" id="delBtn">Löschen</button></div>` : `<p class="note">Klick auf die Seite legt ein Textfeld an. Mehrzeilig mit Enter.</p>`);
  } else if (a && a.type === 'img') {
    h = `<h2>Stempel</h2><p class="muted">${Math.round(a.w)} × ${Math.round(a.h)} pt auf Seite ${a.page + 1}. Ecke unten rechts zieht die Größe.</p><div class="row"><button class="btn" id="allBtn">Auf alle Seiten setzen</button><button class="btn" id="delBtn">Löschen</button></div>`;
  } else h = `<h2>Auswahl</h2><p class="muted">Nichts ausgewählt. Tasten: V Auswählen, T Text, P Stift, E Radierer, S Stempel.</p>`;
  P.innerHTML = h;
  P.querySelectorAll('[data-pc]').forEach(b => b.onclick = () => { if (a && a.type === 'ink') { snap(); a.color = b.dataset.pc; drawAnns(); } else { pen.color = b.dataset.pc; settings({ penColor: pen.color }); } side(); });
  P.querySelectorAll('[data-tc]').forEach(b => b.onclick = () => { if (a && a.type === 'text') { snap(); a.color = b.dataset.tc; drawAnns(); } else { txt.color = b.dataset.tc; settings({ textColor: txt.color }); } side(); });
  const pw = $('#penW'); if (pw) { pw.oninput = () => { const v = +pw.value; if (a && a.type === 'ink') { a.w = v; setDirty(true); drawAnns(); } else pen.w = v; }; pw.onchange = () => { if (!a) settings({ penWidth: pen.w }); }; }
  const po = $('#penOnly'); if (po) po.onchange = () => { penOnly = po.checked; document.body.classList.toggle('penonly', penOnly); settings({ penOnly }); };
  const ts = $('#txS'); if (ts) ts.onchange = () => { const v = Math.max(6, Math.min(96, +ts.value || 12)); if (a && a.type === 'text') { snap(); a.size = v; drawAnns(); } else { txt.size = v; settings({ textSize: v }); } };
  const db = $('#delBtn'); if (db) db.onclick = del;
  const ab = $('#allBtn'); if (ab) ab.onclick = () => { snap(); let n = 0; doc.sizes.forEach((s, i) => { if (i !== a.page && !anns.some(x => x.page === i && x.sid === a.sid)) { anns.push({ ...a, id: 'a' + nid++, page: i }); n++; } }); drawAnns(); status(); toast(`${n} weitere Seite${n === 1 ? '' : 'n'} gestempelt`); };
  $('#saveNote').textContent = doc.id ? `„Speichern“ schreibt direkt in „${doc.name}“. Bei DocuWare „Bearbeiten“: speichern und das Fenster schließen – DocuWare lädt die Datei wieder hoch.` : 'Noch kein Dokument geöffnet.';
}
function status() {
  $('#stPage').innerHTML = doc.id ? `Seite <b>${cur + 1}</b> von ${doc.sizes.length}` : '';
  $('#stCount').textContent = doc.id ? `${anns.length} Element${anns.length === 1 ? '' : 'e'}` : '';
  $('#stDirty').innerHTML = doc.id ? (dirty ? '<b>Ungespeicherte Änderungen</b>' : 'Gespeichert') : '';
  $('#stHint').textContent = doc.id ? HINTS[tool] : '';
  document.querySelectorAll('.th').forEach(t => t.classList.toggle('on', +t.dataset.i === cur));
}
$('#drawerBtn').onclick = () => $('#side').classList.toggle('open');

/* ---------- Speichern & Schließen ---------- */
function wire(a) {
  if (a.type === 'text') return { type: 'text', page: a.page, x: a.x, y: a.y, size: a.size, color: a.color, text: a.text };
  if (a.type === 'img') return { type: 'img', page: a.page, x: a.x, y: a.y, w: a.w, h: a.h, png: srcs[a.sid] || '' };
  return { type: 'ink', page: a.page, color: a.color, outline: outline(a).map(([x, y]) => [x, y]) };
}
let saving = false;
async function save(asNew) {
  if (!doc.id || saving) return false;
  if (editing) document.activeElement?.blur();
  saving = true; $('#saveBtn').disabled = true;
  try {
    const r = await inv('doc_save', { anns: anns.filter(a => a.type !== 'text' || a.text.trim()).map(wire), saveAs: !!asNew });
    if (!r) return false;
    doc.name = r.name; doc.path = r.path; $('#docName').textContent = r.name;
    setDirty(false); side();
    toast(r.incremental ? `Gespeichert in „${r.name}“ (Original bleibt erhalten, Änderungen angehängt)` : `Gespeichert in „${r.name}“`);
    return true;
  } catch (e) { toast('Speichern fehlgeschlagen: ' + e, 6000); return false; }
  finally { saving = false; $('#saveBtn').disabled = false; }
}
async function saveClose() { if (!dirty || await save()) inv('close_now'); }
$('#saveBtn').onclick = () => save(); $('#saveCloseBtn').onclick = saveClose;
const dlg = $('#closeDlg');
me.listen('close-requested', () => { $('#cdText').textContent = `„${doc.name}“ wurde bearbeitet.`; dlg.hidden = false; $('#cdSave').focus(); });
$('#cdCancel').onclick = () => { dlg.hidden = true; };
$('#cdDiscard').onclick = () => { dlg.hidden = true; inv('close_now'); };
$('#cdSave').onclick = async () => { dlg.hidden = true; await saveClose(); };
me.listen('load', e => openPath(e.payload));
me.onDragDropEvent(e => { if (e.payload.type === 'drop') { const p = e.payload.paths.find(x => /\.pdf$/i.test(x)); if (p) openPath(p); } });

addEventListener('keydown', e => {
  const mod = e.ctrlKey || e.metaKey, k = e.key.toLowerCase();
  if (!dlg.hidden) { if (e.key === 'Escape') dlg.hidden = true; return; }
  if (mod && k === 's') { e.preventDefault(); save(e.shiftKey); return; }
  if (mod && k === 'o') { e.preventDefault(); openDialog(); return; }
  if (mod && e.key === 'Enter') { e.preventDefault(); saveClose(); return; }
  if (mod && k === 'w' && init.platform !== 'macos') { e.preventDefault(); me.close(); return; }
  if (mod && (k === '+' || k === '=')) { e.preventDefault(); setZoom(Z * 1.2); return; }
  if (mod && k === '-') { e.preventDefault(); setZoom(Z / 1.2); return; }
  if (mod && k === '0') { e.preventDefault(); fit(); return; }
  if (document.activeElement?.isContentEditable || /INPUT|TEXTAREA/.test(document.activeElement?.tagName)) return;
  if (mod && k === 'z') { e.preventDefault(); undo(); return; }
  if (e.key === 'Delete' || e.key === 'Backspace') { e.preventDefault(); del(); return; }
  if (e.key === 'Escape') { sel = null; armed = null; drawAnns(); drawCards(); side(); return; }
  if (mod || !doc.id) return;
  const m = { v: 'select', t: 'text', p: 'pen', e: 'erase', s: 'stamp' }[k]; if (m) setTool(m);
});
let rz; addEventListener('resize', () => { clearTimeout(rz); rz = setTimeout(() => { if (innerWidth < 720) fit(); }, 200); });

/* ---------- Selbsttest (Start mit --selftest datei.pdf) ---------- */
async function selftest() {
  const r = { ok: false };
  try {
    if (!doc.id) throw new Error('kein Dokument geladen');
    const c = document.createElement('canvas'); c.width = 320; c.height = 110; const x = c.getContext('2d');
    x.fillStyle = '#fff'; x.fillRect(0, 0, 320, 110); x.strokeStyle = '#1f3a93'; x.lineWidth = 7; x.lineCap = 'round';
    x.beginPath(); x.moveTo(14, 80); x.bezierCurveTo(70, -10, 130, 140, 190, 40); x.bezierCurveTo(230, -5, 260, 100, 306, 50); x.stroke();
    const st = cleanImage(c, true);
    await inv('stamp_add', { name: 'Selbsttest Unterschrift', png: st.src }); await loadStamps();
    placeStamp(stamps[0].id, 0, 380, 640);
    anns.push({ id: 'a' + nid++, type: 'text', page: 0, x: 60, y: 90, text: 'Selbsttest äöü ß € – Werkbank\nzweite Zeile', size: 14, color: '#c62828' });
    const pts = []; for (let i = 0; i <= 60; i++) { const t = i / 60; pts.push([90 + 220 * t, 420 + 30 * Math.sin(t * 9), .2 + .8 * Math.sin(t * Math.PI)]); }
    anns.push({ id: 'a' + nid++, type: 'ink', page: 0, pts, color: '#c62828', w: 1.6, sim: false });
    drawAnns(); setDirty(true);
    r.saved = await save(); r.ok = !!r.saved; r.anns = anns.length; r.dirtyAfter = dirty;
  } catch (e) { r.error = String(e); }
  await inv('selftest_done', { result: r, path: doc.path || null });
}

/* ---------- Start ---------- */
(async () => {
  try { init = await inv('initial'); } catch (e) { toast(String(e), 8000); return; }
  if (init.error) { $('#banner').hidden = false; $('#banner').textContent = init.error; }
  const s = init.settings || {};
  if (s.penColor) pen.color = s.penColor; if (s.penWidth) pen.w = s.penWidth;
  if (s.textColor) txt.color = s.textColor; if (s.textSize) txt.size = s.textSize;
  penOnly = !!s.penOnly; document.body.classList.toggle('penonly', penOnly);
  side(); status();
  await loadStamps();
  if (init.file) await openPath(init.file);
  if (init.selftest) selftest();
})();
