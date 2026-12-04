// Baut latest.json für den Tauri-Updater aus den updater-*.json-Teilen der Build-Jobs.
// Aufruf in CI: node scripts/latest-json.mjs <ordner>  (GITHUB_REPOSITORY und GITHUB_REF_NAME kommen von Actions)
import fs from 'node:fs';
import path from 'node:path';

const dir = process.argv[2] || 'art';
const repo = process.env.GITHUB_REPOSITORY, tag = process.env.GITHUB_REF_NAME;
if (!repo || !tag) throw new Error('GITHUB_REPOSITORY und GITHUB_REF_NAME fehlen');
const parts = fs.readdirSync(dir).filter(f => /^updater-.*\.json$/.test(f)).map(f => JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8')));
if (parts.length < 3) throw new Error(`Nur ${parts.length} von 3 Update-Dateien gefunden – fehlt das Secret TAURI_SIGNING_PRIVATE_KEY?`);
const platforms = {};
for (const p of parts) platforms[p.platform] = { signature: p.signature, url: `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(p.file)}` };
process.stdout.write(JSON.stringify({
  version: tag.replace(/^v/, ''),
  notes: `PDF Werkbank ${tag.replace(/^v/, '')} – Details auf https://github.com/${repo}/releases/tag/${tag}`,
  pub_date: new Date().toISOString(),
  platforms,
}, null, 2) + '\n');
