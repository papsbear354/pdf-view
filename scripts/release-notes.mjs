// Text für die Release-Seite: welche Datei ist für wen?
// Aufruf in CI: node scripts/release-notes.mjs  (GITHUB_REF_NAME kommt von Actions)
const tag = process.env.GITHUB_REF_NAME || 'v0.0.0', v = tag.replace(/^v/, '');
process.stdout.write(`## Download

| System | Datei |
|---|---|
| **Windows** 10/11 | \`PDF-Werkbank_${v}_Windows-Setup.exe\` |
| **Mac mit Apple-Chip** (M1, M2, M3, M4 …) | \`PDF-Werkbank_${v}_Mac-Apple-Silicon.dmg\` |
| **Mac mit Intel-Prozessor** (ältere Macs) | \`PDF-Werkbank_${v}_Mac-Intel.dmg\` |

Welcher Mac? Apfel-Menü → **Über diesen Mac** → steht dort „Chip Apple M…“, dann Apple-Chip; steht dort „Prozessor Intel“, dann Intel.

**Bereits installiert?** Dann musst du nichts herunterladen – PDF Werkbank meldet sich beim nächsten Start selbst mit „Jetzt aktualisieren“.

<sub>Die Dateien \`*_Update-*.app.tar.gz\` und \`latest.json\` sind für die automatische Aktualisierung und werden nicht von Hand gebraucht.</sub>
`);
