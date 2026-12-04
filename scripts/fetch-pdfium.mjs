// Lädt die passende PDFium-Bibliothek (bblanchon/pdfium-binaries) nach src-tauri/pdfium.
// Aufruf: node scripts/fetch-pdfium.mjs [mac-arm64|mac-x64|win-x64|linux-x64]
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync, copyFileSync, rmSync, existsSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';

const VERSION = 'chromium/8193'; // passt zu pdfium-render 0.9 (pdfium_latest)
const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const auto = { darwin: { arm64: 'mac-arm64', x64: 'mac-x64' }, win32: { x64: 'win-x64' }, linux: { x64: 'linux-x64' } };
const plat = process.argv[2] || auto[process.platform]?.[process.arch];
if (!plat) { console.error('Plattform unbekannt – bitte angeben, z. B. win-x64'); process.exit(1); }

const url = `https://github.com/bblanchon/pdfium-binaries/releases/download/${encodeURIComponent(VERSION)}/pdfium-${plat}.tgz`;
const work = join(tmpdir(), `pdfium-${plat}-${Date.now()}`);
mkdirSync(work, { recursive: true });
console.log('Lade', url);
const res = await fetch(url);
if (!res.ok) { console.error('Download fehlgeschlagen:', res.status); process.exit(1); }
writeFileSync(join(work, 'p.tgz'), Buffer.from(await res.arrayBuffer()));
execFileSync('tar', ['-xzf', 'p.tgz'], { cwd: work });

const lib = plat.startsWith('win') ? join('bin', 'pdfium.dll') : plat.startsWith('mac') ? join('lib', 'libpdfium.dylib') : join('lib', 'libpdfium.so');
const out = join(root, 'src-tauri', 'pdfium');
mkdirSync(out, { recursive: true });
for (const f of ['pdfium.dll', 'libpdfium.dylib', 'libpdfium.so']) if (existsSync(join(out, f))) rmSync(join(out, f));
copyFileSync(join(work, lib), join(out, lib.split(/[\\/]/).pop()));
copyFileSync(join(work, 'LICENSE'), join(out, 'PDFIUM-LICENSE.txt'));
rmSync(work, { recursive: true, force: true });
console.log('PDFium bereit in', out);
