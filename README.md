# kleinanzeigen-mcp

Ein [MCP](https://modelcontextprotocol.io)-Server für **Kleinanzeigen.de**, geschrieben in Rust.
Damit kann ein KI-Assistent (Claude Desktop, Claude Code, Cursor, …) für dich auf Kleinanzeigen suchen,
Preise vergleichen und deine eigenen Anzeigen verwalten – inklusive Einstellen direkt aus einem Ordner mit
Fotos und Anzeigentext.

> **Inoffiziell.** Kleinanzeigen hat keine öffentliche API, dieser Server bedient die normale Website.
> Die Nutzungsbedingungen von Kleinanzeigen untersagen automatisierte Zugriffe; im schlimmsten Fall kann das
> Konto gesperrt werden. Nutzung auf eigenes Risiko – zum Ausprobieren am besten mit einem Testkonto.

## Funktionen

| Tool | Login nötig | Was es tut |
|---|---|---|
| `search_ads` | nein | Suche mit Ort/Umkreis, Kategorie, Preisspanne, Sortierung, Seiten |
| `get_ad` | nein | Details einer Anzeige: Beschreibung, Preis, Versand, Merkmale, Verkäufer |
| `price_check` | nein | Marktpreis schätzen: Min / Quartile / Median / Max der Angebotspreise + günstigste Treffer |
| `read_ad_folder` | nein | Zeigt, was aus einem Anzeigen-Ordner eingestellt würde |
| `login` | – | Öffnet ein Browser-Fenster (Chrome/Edge/Brave), du meldest dich dort selbst an |
| `account_status` | – | Prüft, ob die Sitzung angemeldet ist |
| `list_my_ads` | ja | Eigene Anzeigen mit Preis, Status, Aufrufen, Merkern, Nachrichten |
| `publish_ad` | ja | Neue Anzeige einstellen (Titel, Fotos, Kategorie, Merkmale, Zustand, Versand, Preis, „Direkt kaufen“) |
| `publish_ad_from_folder` | ja | Dasselbe aus einem Ordner mit `Anzeige.txt` + Fotos |
| `overview_folders` | (ja) | Alle vorbereiteten Ordner auf einen Blick, inkl. „schon online?“ |
| `submit_open_form` | ja | Formular so abschicken, wie es gerade im Fenster steht (z. B. nach Handänderung) |
| `update_ad` | ja | Eigene Anzeige bearbeiten: Titel, Beschreibung, Preis, Preistyp, Merkmale, Zustand, Fotos ersetzen |
| `update_ad_price` | ja | Nur Preis / Preistyp (Festpreis, VB, Zu verschenken) ändern |
| `set_ad_state` | ja | Reserviert markieren, wieder aktivieren oder Laufzeit verlängern |
| `reduce_stale_prices` | ja | Unverkaufte Anzeigen nach X Tagen um Y % senken (nie unter Mindestpreis) |
| `export_ad` | ja | Eigene Anzeige als Ordner sichern (`Anzeige.txt` + Fotos in voller Größe), z. B. zum Neu-Einstellen |
| `delete_ad` | ja | Eigene Anzeige löschen, z. B. wenn verkauft (nur mit `confirm: true`) |
| `list_conversations` | ja | Nachrichten-Übersicht inkl. ungelesen und möglichen „Direkt kaufen“-Verkäufen |
| `get_conversation` | ja | Alle Nachrichten einer Unterhaltung + Zahlungsstatus |
| `send_message` | ja | Antwort senden (nur mit `confirm: true`, nachdem du den Text freigegeben hast) |
| `close_browser` | – | Browser-Fenster schließen (Login bleibt gespeichert) |

**Sicherheitsnetz:** `publish_ad*`, `update_ad` und `reduce_stale_prices` arbeiten standardmäßig mit `dry_run: true` – das Formular wird im
Browser-Fenster ausgefüllt, aber **nicht** abgeschickt, damit du es prüfen kannst. Kostenpflichtige Extras
(Highlight, Top-Anzeige, …) werden immer abgewählt. Löschen braucht eine ausdrückliche Bestätigung.

**Preisvergleich:** Beim Einstellen fragt der MCP den Preisvergleich von Kleinanzeigen ab und meldet ihn
unter `price_check` (empfohlener Preis, typische Spanne, Einstufung wie „niedriger Preis“). Mit
`raise_low_price: true` wird ein Preis unterhalb der typischen Spanne auf deren Untergrenze angehoben –
gesenkt wird nie.

## Installation

### Fertiges Programm

Unter [Releases](../../releases) gibt es fertige Dateien für Windows, macOS und Linux. Herunterladen,
entpacken, Pfad merken.

### Selbst bauen

```bash
cargo install --git https://github.com/yannikwirbs/kleinanzeigen-mcp
```

Voraussetzungen: aktuelles stabiles Rust. Für die Konto-Funktionen wird ein Chromium-Browser gebraucht:
Google Chrome, **Microsoft Edge** (ist auf jedem Windows dabei), Brave oder Chromium. Er wird automatisch gefunden,
sonst den Pfad in `KLEINANZEIGEN_CHROME` setzen.

## Einbinden

### Claude Desktop

`claude_desktop_config.json` (Einstellungen → Entwickler → Konfiguration bearbeiten):

```json
{
  "mcpServers": {
    "kleinanzeigen": {
      "command": "C:\\Tools\\kleinanzeigen-mcp.exe"
    }
  }
}
```

### Claude Code

```bash
claude mcp add kleinanzeigen -- /pfad/zu/kleinanzeigen-mcp
```

### Andere Clients

Jeder MCP-Client mit stdio-Transport: Befehl `kleinanzeigen-mcp`, keine Argumente.

## Erste Schritte

1. „Melde dich bei Kleinanzeigen an“ → das Tool `login` öffnet ein eigenes Browser-Fenster mit der
   Login-Seite. Du meldest dich dort **selbst** an (der Server sieht dein Passwort nie) und sagst Bescheid;
   `account_status` bestätigt den Login. Die Sitzung liegt in einem separaten Browser-Profil und wird beim
   nächsten Mal wiederverwendet. Der erste Start kann etwas dauern, weil das Profil angelegt wird.
2. „Was kostet ein gebrauchter Manfrotto Compact Light gerade?“ → `price_check`
3. „Stell die Anzeige aus `D:\Verkaufen\13 MAC Santoku` ein“ → `publish_ad_from_folder` füllt das Formular,
   du schaust drüber, dann mit `dry_run: false` abschicken.
4. „Setz bei allen Anzeigen, die älter als eine Woche sind, den Preis um 10 % runter“ → `list_my_ads` +
   `update_ad_price`.

## Anzeigen-Ordner

Ein Ordner pro Artikel: die Fotos (jpg, png, gif, heic – max. 20, alphabetisch sortiert) und eine
`Anzeige.txt`:

```text
ÜBERSCHRIFT:
Peugeot Paris Pfeffermühle Holz dunkel, 14 cm

BESCHREIBUNG:
Pfeffermühle von Peugeot (Modell Paris), dunkles Holz, Höhe ca. 14 cm. Stahlmahlwerk.

Privatverkauf, keine Garantie oder Rücknahme. Versand möglich.

PREIS: 22 € VB
KATEGORIE: Haus & Garten > Küche & Esszimmer
ZUSTAND: Gut
VERSAND: ja | DIREKT KAUFEN: ja
PLZ: 01309
```

- `PREIS`: Betrag in Euro; `VB` → Verhandlungsbasis, `Zu verschenken` → kostenlos, sonst Festpreis.
  Text in Klammern dahinter wird ignoriert.
- `KATEGORIE`: Pfad mit `>`. Zuerst wird unter den Kategorie-Vorschlägen von Kleinanzeigen gesucht, sonst im
  Kategorie-Dialog. Ist eine Ebene nicht eindeutig, wird „Weitere …“ gewählt oder eine Liste der möglichen
  Werte zurückgegeben.
- `ZUSTAND`: `Neu`, `Sehr Gut`, `Gut`, `In Ordnung` (optional).
- `PLZ`: optional – nur nötig, wenn im Konto keine Adresse hinterlegt ist oder der Artikel woanders steht.
- `BESCHREIBUNG (BIS DATEIENDE):` statt `BESCHREIBUNG:` – alles danach gehört zur Beschreibung, auch Zeilen
  wie „Zustand: gebraucht“. So schreibt `export_ad` seine Dateien.
- `MERKMAL`: optional, beliebig oft, z. B. `MERKMAL: Art = Camping & Outdoor` für Pflichtfelder der Kategorie.
- Weitere Zeilen (z. B. eigene Notizen) werden ignoriert. Englische Schlüssel (`TITLE`, `DESCRIPTION`,
  `PRICE`, …) gehen auch.

Kategoriespezifische Pflichtfelder (z. B. Größe bei Kleidung) gibt man über `attributes` mit, z. B.
`{"Größe": "M"}`. Fehlt eines, sagt das Tool welches und welche Werte möglich sind.

## Konfiguration

| Variable | Bedeutung |
|---|---|
| `KLEINANZEIGEN_CHROME` | Pfad zu chrome / msedge / brave / chromium, falls nicht automatisch gefunden |
| `KLEINANZEIGEN_PROFILE_DIR` | Ordner für das Browser-Profil mit der Login-Sitzung (Standard: lokaler App-Daten-Ordner `kleinanzeigen-mcp/chrome-profile`) |
| `KLEINANZEIGEN_HEADLESS=1` | Browser ohne Fenster starten (nur sinnvoll, wenn der Login schon besteht) |
| `RUST_LOG=debug` | Ausführlichere Logs (stderr) |

## Wie es funktioniert

- **Öffentliche Daten** (Suche, Anzeigen, Orte) werden per HTTP geladen und aus dem HTML gelesen. Blockt
  Kleinanzeigen einfache Anfragen, lädt der Server die Seite stattdessen über den Browser.
- **Konto-Funktionen** steuern einen eigenen Chromium-Browser über das DevTools-Protokoll
  ([chromiumoxide](https://github.com/mattsse/chromiumoxide)). Der Server tippt in dieselben Formularfelder,
  die du auch benutzt, und ruft für „Meine Anzeigen“ und Löschen dieselben Endpunkte auf wie die Website.
  Captchas oder Zusatzschritte erledigst du im Fenster selbst; der Server wartet bis zu drei Minuten.
  Jede Aktion hat ein Zeitlimit, damit nichts endlos hängt.
- MCP über stdio mit dem offiziellen Rust-SDK [`rmcp`](https://github.com/modelcontextprotocol/rust-sdk).

Kleinanzeigen ändert seine Seiten regelmäßig. Wenn etwas nicht mehr klappt: Issue aufmachen, am besten mit
der Ausgabe des Tools.

## Entwicklung

```bash
cargo test      # Parser-Tests mit HTML-Beispielen aus tests/fixtures
cargo clippy
RUST_LOG=debug cargo run
```

Die Formular-Helfer liegen in `src/js/form.js` und werden zur Laufzeit in die Seite geladen.

## Danke

Das Projekt [kleinanzeigen-bot](https://github.com/Second-Hand-Friends/kleinanzeigen-bot) war beim
Verständnis der Abläufe auf Kleinanzeigen eine große Hilfe. Code wurde nicht übernommen.

## Lizenz

[MIT](LICENSE)
