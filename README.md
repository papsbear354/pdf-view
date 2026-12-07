# PDF Werkbank

Ein schlanker PDF-Editor für Windows und Mac: PDFs ansehen, **unterschreiben, stempeln, beschriften und mit dem Stift darauf schreiben** – und direkt in dieselbe Datei speichern. Damit funktioniert auch **DocuWare „Bearbeiten“**: DocuWare legt die Datei in einen Temp-Ordner, öffnet sie mit dem Standard-PDF-Programm und lädt sie nach dem Speichern wieder hoch.

## Was sie kann

- **Mehrere PDFs in Reitern.** Einen Reiter aus dem Fenster ziehen (oder nach unten auf die Seite) – er bekommt ein eigenes Fenster, beide stehen nebeneinander zum Vergleichen. Auf ein anderes Werkbank-Fenster gezogen, wandert er dorthin. Unterschriften, Notizen und Rückgängig gehen mit.
- **Stempel & Unterschriften** aus einem Ordner (PNG, JPG, BMP – weißer Hintergrund wird auf Wunsch entfernt, abgelegt wird immer PNG mit Transparenz). Der Ordner kann auf einem Netzlaufwerk liegen, dann haben alle dieselben Stempel.
- Auf die Seite tippen oder hineinziehen, verschieben, skalieren, „Auf alle Seiten setzen“.
- **Text** frei auf die Seite setzen, mehrzeilig, Größe und Farbe.
- **Fünf Stiftarten:** Kuli, Füller, Bleistift, Filzstift und Textmarker (durchscheinend, Schrift bleibt lesbar). Farbe und Stärke merkt sich jede Stiftart.
- **Stift** mit Druckstufen (Surface-Stift, Wacom, Windows Ink), Radierer – auch die Radierer-Taste am Stift. Option „Nur der Stift schreibt“, damit der Handballen nicht malt.
- **Speichern in dieselbe Datei**, ohne Umbenennen oder Ersetzen. Wenn möglich **inkrementell**: Das Original bleibt Byte für Byte erhalten, die Änderungen werden angehängt. Digital signierte PDFs bleiben dadurch für den signierten Stand gültig.
- **Datei-Menü:** Neu (leeres A4-PDF), Öffnen, zuletzt geöffnete Dateien, Speichern, Speichern unter, Speichern & schließen, Drucken.
- **PDFs zusammenfügen:** „PDF einfügen“ holt alle Seiten eines anderen PDFs hinter die aktuelle Seite.
- **Formulare ausfüllen:** Textfelder, Ankreuzfelder, Optionsfelder und Auswahllisten direkt im PDF. Die Werte werden als echte Formularwerte gespeichert.
- **Formen:** Pfeil, Linie, Rahmen, Kreis, Haken und Kreuz.
- **Datumsstempel:** immer mit dem heutigen Datum, Überschrift (z. B. „GEPRÜFT“), optional Name, Farbe wählbar.
- **Passwortgeschützte PDFs** lassen sich öffnen; der Schutz bleibt beim Speichern erhalten.
- **Seiten-Menü:** leere Seite einfügen, Seite drehen, Seite löschen.
- Die **Seitenleiste** blendet sich nur ein, wenn sie gebraucht wird (Stift, Text, Stempel oder etwas ausgewählt) – mit dem Knopf oben rechts lässt sie sich dauerhaft anheften.
- Rückgängig, Zoom (auch Strg + Mausrad / Trackpad), Seitenvorschau, gedrehte Seiten.

## Installieren

Fertige Installer gibt es unter **Releases** bzw. als Artefakte der GitHub-Actions-Läufe.

- **Windows:** `PDF-Werkbank_x.y.z_Windows-Setup.exe` ausführen. Die App ist (noch) nicht signiert – SmartScreen fragt beim ersten Mal: „Weitere Informationen“ → „Trotzdem ausführen“.
- **Mac:** Die passende `.dmg` öffnen (Apple-Chip M1/M2/M3/M4 oder Intel), App in „Programme“ ziehen. Die Mac-App ist von Apple notarisiert.

### Als Standard-PDF-Programm festlegen (für DocuWare)

- **Windows 10/11:** Rechtsklick auf irgendeine PDF → „Öffnen mit“ → „Andere App auswählen“ → *PDF Werkbank* → „Immer“. Oder Einstellungen → Apps → Standard-Apps → `.pdf`.
- **Mac:** Rechtsklick auf eine PDF → „Informationen“ → „Öffnen mit: PDF Werkbank“ → „Alle ändern…“.

### Ablauf mit DocuWare

1. In DocuWare auf **Bearbeiten** klicken – das PDF öffnet sich in der Werkbank.
2. Unterschreiben, stempeln, schreiben.
3. **Speichern & schließen** (Strg+Enter). DocuWare übernimmt die geänderte Datei. (Sind mehrere Reiter offen, schließt das nur den Reiter – beim letzten Reiter das Fenster.)

### Updates

Die App sucht bei jedem Start nach einer neuen Version und zeigt oben einen Hinweis mit „Jetzt aktualisieren“. Von Hand: **Datei → Nach Updates suchen**. Updates sind signiert; die App installiert nur, was mit dem Projektschlüssel unterschrieben ist.

## Tastenkürzel

| Taste | Funktion |
|---|---|
| V / T / P / F / E / S | Auswählen / Text / Stift / Formen / Radierer / Stempel |
| 1–6 (Formen aktiv) | Pfeil / Linie / Rahmen / Kreis / Haken / Kreuz |
| 1–5 (Stift aktiv) | Kuli / Füller / Bleistift / Filzstift / Textmarker |
| R / Umschalt+R | Aktuelle Seite rechts / links drehen |
| Strg+N | Neues leeres PDF |
| Strg+O | Öffnen |
| Strg+P | Drucken |
| Strg+S | Speichern (in dieselbe Datei) |
| Strg+Umschalt+S | Speichern unter … |
| Strg+Enter | Speichern & schließen |
| Strg+W | Reiter schließen |
| Strg+Tab / Strg+Umschalt+Tab | Nächster / vorheriger Reiter |
| Strg+Z | Rückgängig |
| Entf | Auswahl löschen |
| Strg + / − / 0 | Zoom / Seitenbreite |

(Auf dem Mac jeweils ⌘ statt Strg.)

## Aufbau

- **Tauri 2** (Rust) als App-Hülle – kleine Installer, schneller Start.
- **PDFium** (die PDF-Engine aus Chrome) zeichnet und speichert, angebunden über [`pdfium-render`](https://crates.io/crates/pdfium-render). Alles PDF-Spezifische steckt in [`src-tauri/src/pdf.rs`](src-tauri/src/pdf.rs).
- Oberfläche in schlichtem HTML/CSS/JS ohne Build-Schritt: [`ui/`](ui/). Stiftstriche werden mit [`perfect-freehand`](https://github.com/steveruizok/perfect-freehand) zu Umrissen geglättet und als gefüllte Pfade ins PDF geschrieben.

## Entwickeln

Voraussetzungen: [Rust](https://rustup.rs), Node.js 20+, unter Windows die „Desktop development with C++“-Build-Tools.

```bash
npm install
npm run pdfium        # passende PDFium-Bibliothek nach src-tauri/pdfium laden
npm run dev           # App starten
npm test              # PDF-Kern testen (legt Vorschaubilder im Temp-Ordner ab)
npm run build         # Installer für das aktuelle System bauen
```

Oberfläche ohne Rust ausprobieren: `python3 -m http.server` im Projektordner, dann `http://localhost:8000/dev/mock.html` öffnen.

Ende-zu-Ende-Selbsttest der fertigen App (öffnet, unterschreibt, speichert, prüft nach):

```bash
src-tauri/target/release/pdf-werkbank --selftest pfad/zu/test.pdf
```

### Neue Version veröffentlichen

1. Version in `package.json`, `src-tauri/Cargo.toml` und `src-tauri/tauri.conf.json` erhöhen.
2. Committen, Tag setzen und pushen: `git tag v0.4.1 && git push origin main v0.4.1`.
3. GitHub Actions baut alles, signiert und notarisiert die Mac-App, lädt Installer, Update-Dateien und `latest.json` hoch und **veröffentlicht das Release automatisch** – sobald alle Builds grün sind. Ab dann bieten die installierten Apps beim nächsten Start das Update an.

Einmalig nötig: Das Repository-Secret `TAURI_SIGNING_PRIVATE_KEY` (Settings → Secrets and variables → Actions) mit dem privaten Update-Schlüssel. Der Schlüssel gehört **nicht** ins Repository; ohne ihn lassen sich keine Updates mehr ausliefern, also sicher aufbewahren.

Mac-Signatur (optional, sonst warnt macOS beim ersten Öffnen): Secrets `APPLE_CERTIFICATE` (Developer-ID-Application-Zertifikat als .p12, base64), `APPLE_CERTIFICATE_PASSWORD`, sowie für die Notarisierung `APPLE_ID`, `APPLE_PASSWORD` (app-spezifisches Passwort) und `APPLE_TEAM_ID`.

## Bekannte Grenzen

- Text wird in Helvetica gesetzt (westeuropäische Zeichen inkl. Umlaute und €).
- Seiten lassen sich noch nicht umsortieren (nur einfügen, drehen, löschen).
- Formularfelder in eingefügten PDFs werden nicht übernommen.
- Eingefügte Elemente werden fest ins PDF geschrieben; nach erneutem Öffnen sind sie Teil der Seite.

## Lizenzen

PDFium: BSD-3-Clause / Apache-2.0 (wird als `PDFIUM-LICENSE.txt` mitgeliefert). pdfium-render: MIT/Apache-2.0. perfect-freehand: MIT. Tauri: MIT/Apache-2.0.
