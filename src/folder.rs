//! Reads an ad from a folder: a text file with the ad fields plus the photos next to it.
//!
//! Expected text file (`Anzeige.txt`, German or English keys, case-insensitive):
//!
//! ```text
//! ÜBERSCHRIFT:
//! Peugeot Paris Pfeffermühle 14 cm
//!
//! BESCHREIBUNG:
//! Pfeffermühle von Peugeot …
//!
//! PREIS: 22 € VB   (Neupreis ca. 35–50 €)
//! KATEGORIE: Haus & Garten > Küche & Esszimmer
//! ZUSTAND: Gut
//! VERSAND: ja | DIREKT KAUFEN: ja
//! ```
//! Lines after the key block (e.g. `VERGLEICH: …`) are ignored.

use crate::ad::{AdDraft, PriceType};
use anyhow::{Context, Result, bail};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const TEXT_FILE_NAMES: &[&str] = &["Anzeige.txt", "anzeige.txt", "ad.txt", "Ad.txt"];
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "gif", "heic", "heif"];
pub const MAX_IMAGES: usize = 20;

static AMOUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d+(?:[.,]\d{1,2})?)\s*€").unwrap());

fn key_of(line: &str) -> Option<(String, String)> {
    let (k, v) = line.split_once(':')?;
    let key = k.trim().to_uppercase();
    let known = [
        "ÜBERSCHRIFT",
        "UEBERSCHRIFT",
        "TITEL",
        "TITLE",
        "BESCHREIBUNG",
        "BESCHREIBUNG (BIS DATEIENDE)",
        "DESCRIPTION",
        "PREIS",
        "PRICE",
        "KATEGORIE",
        "CATEGORY",
        "ZUSTAND",
        "CONDITION",
        "VERSAND",
        "SHIPPING",
        "DIREKT KAUFEN",
        "BUY NOW",
        "PLZ",
        "ZIP",
        "MERKMAL",
        "ATTRIBUTE",
        "VERGLEICH (NICHT IN DIE ANZEIGE)",
        "VERGLEICH",
        "NOTES",
    ];
    known
        .contains(&key.as_str())
        .then(|| (key, v.trim().to_string()))
}

fn yes(v: &str) -> bool {
    matches!(
        v.trim().to_lowercase().as_str(),
        "ja" | "yes" | "true" | "1" | "x"
    )
}

/// Splits "Haus & Garten > Küche & Esszimmer (oder Wohnzimmer)" into segments, ignoring remarks in brackets.
pub fn split_category(s: &str) -> Vec<String> {
    let cleaned = Regex::new(r"\([^)]*\)").unwrap().replace_all(s, "");
    cleaned
        .split(['>', '→'])
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

pub fn parse_price_line(v: &str) -> (Option<f64>, PriceType) {
    let main = v.split('(').next().unwrap_or(v);
    let lower = main.to_lowercase();
    let ptype = if lower.contains("verschenken") {
        PriceType::GiveAway
    } else if main.split_whitespace().any(|w| w == "VB") || lower.contains("verhandlungsbasis") {
        PriceType::Negotiable
    } else {
        PriceType::Fixed
    };
    let amount = AMOUNT
        .captures(main)
        .and_then(|c| c[1].replace(',', ".").parse().ok());
    (amount, ptype)
}

pub fn parse_ad_text(text: &str) -> Result<AdDraft> {
    let text = text
        .replace("\r\n", "\n")
        .trim_start_matches('\u{feff}')
        .to_string();
    let mut title = String::new();
    let mut description: Vec<String> = Vec::new();
    let mut ad = AdDraft::default();
    let mut section: Option<String> = None;
    let mut seen: Vec<String> = Vec::new();

    for line in text.lines() {
        // Everything after "BESCHREIBUNG (BIS DATEIENDE):" is description, whatever it looks like.
        if section.as_deref() == Some("desc_eof") {
            description.push(line.to_string());
            continue;
        }
        let parsed = key_of(line).filter(|(k, _)| {
            // Inside a description, "Zustand: gebraucht" is text if ZUSTAND was already given above.
            !(section.as_deref() == Some("desc") && seen.contains(k))
        });
        if let Some((key, value)) = parsed {
            seen.push(key.clone());
            section = None;
            match key.as_str() {
                "ÜBERSCHRIFT" | "UEBERSCHRIFT" | "TITEL" | "TITLE" => {
                    if value.is_empty() {
                        section = Some("title".into())
                    } else {
                        title = value
                    }
                }
                "BESCHREIBUNG (BIS DATEIENDE)" => {
                    section = Some("desc_eof".into());
                    if !value.is_empty() {
                        description.push(value)
                    }
                }
                "BESCHREIBUNG" | "DESCRIPTION" => {
                    if value.is_empty() {
                        section = Some("desc".into())
                    } else {
                        description.push(value)
                    }
                }
                "PREIS" | "PRICE" => {
                    let (amount, ptype) = parse_price_line(&value);
                    ad.price = amount.map(|a| a.round() as u32);
                    ad.price_type = ptype;
                }
                "KATEGORIE" | "CATEGORY" => ad.category = split_category(&value),
                "ZUSTAND" | "CONDITION" => ad.condition = Some(value),
                "VERSAND" | "SHIPPING" => {
                    // "VERSAND: ja | DIREKT KAUFEN: ja" on one line
                    let mut parts = value.split('|');
                    ad.shipping = Some(yes(parts.next().unwrap_or_default()));
                    for p in parts {
                        if let Some((k, v)) = key_of(p.trim())
                            && (k == "DIREKT KAUFEN" || k == "BUY NOW")
                        {
                            ad.buy_now = Some(yes(&v));
                        }
                    }
                }
                "DIREKT KAUFEN" | "BUY NOW" => ad.buy_now = Some(yes(&value)),
                "PLZ" | "ZIP" => ad.zip_code = Some(value).filter(|v| !v.is_empty()),
                // "MERKMAL: Art = Camping"
                "MERKMAL" | "ATTRIBUTE" => {
                    if let Some((k, v)) = value.split_once('=')
                        && !k.trim().is_empty()
                        && !v.trim().is_empty()
                    {
                        ad.attributes
                            .insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
                _ => section = Some("ignore".into()),
            }
            continue;
        }
        match section.as_deref() {
            Some("title") if title.is_empty() && !line.trim().is_empty() => {
                title = line.trim().to_string()
            }
            Some("desc") => description.push(line.to_string()),
            _ => {}
        }
    }
    ad.title = title;
    ad.description = description.join("\n").trim().to_string();
    if ad.title.is_empty() {
        bail!("Keine Überschrift gefunden (Zeile 'ÜBERSCHRIFT:' fehlt)");
    }
    if ad.description.is_empty() {
        bail!("Keine Beschreibung gefunden (Zeile 'BESCHREIBUNG:' fehlt)");
    }
    Ok(ad)
}

pub fn images_in(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut imgs: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("Ordner {} nicht lesbar", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| IMAGE_EXTS.contains(&e.to_lowercase().as_str()))
        })
        .collect();
    imgs.sort();
    imgs.truncate(MAX_IMAGES);
    Ok(imgs)
}

pub fn load_ad_folder(dir: &Path) -> Result<AdDraft> {
    let file = TEXT_FILE_NAMES
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
        .with_context(|| format!("Keine Anzeige.txt in {}", dir.display()))?;
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("{} nicht lesbar", file.display()))?;
    let mut ad = parse_ad_text(&text)?;
    ad.images = images_in(dir)?;
    Ok(ad)
}

/// Writes an Anzeige.txt that `parse_ad_text` reads back. The description comes last.
pub fn render_ad_text(ad: &AdDraft) -> String {
    let mut out = format!("ÜBERSCHRIFT: {}\n", ad.title);
    let price = match (ad.price_type, ad.price) {
        (PriceType::GiveAway, _) => "Zu verschenken".to_string(),
        (PriceType::Negotiable, Some(p)) => format!("{p} € VB"),
        (PriceType::Fixed, Some(p)) => format!("{p} €"),
        (_, None) => String::new(),
    };
    out += &format!("PREIS: {price}\n");
    if !ad.category.is_empty() {
        out += &format!("KATEGORIE: {}\n", ad.category.join(" > "));
    }
    if let Some(c) = &ad.condition {
        out += &format!("ZUSTAND: {c}\n");
    }
    for (k, v) in &ad.attributes {
        out += &format!("MERKMAL: {k} = {v}\n");
    }
    if let Some(s) = ad.shipping {
        out += &format!("VERSAND: {}\n", if s { "ja" } else { "nein" });
    }
    if let Some(b) = ad.buy_now {
        out += &format!("DIREKT KAUFEN: {}\n", if b { "ja" } else { "nein" });
    }
    out += &format!("\nBESCHREIBUNG (BIS DATEIENDE):\n{}\n", ad.description);
    out
}

/// One prepared ad folder in an overview.
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub struct FolderEntry {
    pub folder: String,
    pub title: Option<String>,
    pub price: Option<u32>,
    pub price_type: Option<PriceType>,
    pub category: Vec<String>,
    pub condition: Option<String>,
    pub photos: usize,
    /// Problems that would stop publishing (missing fields, too long, …).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problems: Option<String>,
    /// Filled in by the server when the account's ads were checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listed: Option<serde_json::Value>,
}

/// Reads every subfolder of `root` that contains an Anzeige.txt.
pub fn overview(root: &Path) -> Result<Vec<FolderEntry>> {
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .with_context(|| format!("{} nicht lesbar", root.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir() && TEXT_FILE_NAMES.iter().any(|n| p.join(n).is_file()))
        .collect();
    dirs.sort();
    Ok(dirs
        .iter()
        .map(|d| {
            let name = d.to_string_lossy().into_owned();
            match load_ad_folder(d) {
                Ok(ad) => FolderEntry {
                    folder: name,
                    problems: ad.validate().err(),
                    title: Some(ad.title),
                    price: ad.price,
                    price_type: Some(ad.price_type),
                    category: ad.category,
                    condition: ad.condition,
                    photos: ad.images.len(),
                    listed: None,
                },
                Err(e) => FolderEntry {
                    folder: name,
                    title: None,
                    price: None,
                    price_type: None,
                    category: vec![],
                    condition: None,
                    photos: 0,
                    problems: Some(format!("{e:#}")),
                    listed: None,
                },
            }
        })
        .collect())
}

/// Loose title comparison for matching folders to existing ads.
pub fn same_title(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "ÜBERSCHRIFT:\r\nPeugeot Paris Pfeffermühle Holz dunkel, 14 cm\r\n\r\nBESCHREIBUNG:\r\nPfeffermühle von Peugeot.\r\nStahlmahlwerk.\r\n\r\nPrivatverkauf, keine Garantie oder Rücknahme. Versand möglich.\r\n\r\nPREIS: 22 € VB   (Neupreis ca. 35–50 €)\r\nKATEGORIE: Haus & Garten > Küche & Esszimmer\r\nVERSAND: ja | DIREKT KAUFEN: ja\r\n\r\nVERGLEICH (nicht in die Anzeige): neu ca. 35–50 €\r\n";

    #[test]
    fn parses_sample() {
        let ad = parse_ad_text(SAMPLE).unwrap();
        assert_eq!(ad.title, "Peugeot Paris Pfeffermühle Holz dunkel, 14 cm");
        assert_eq!(
            ad.description,
            "Pfeffermühle von Peugeot.\nStahlmahlwerk.\n\nPrivatverkauf, keine Garantie oder Rücknahme. Versand möglich."
        );
        assert_eq!(ad.price, Some(22));
        assert_eq!(ad.price_type, PriceType::Negotiable);
        assert_eq!(ad.category, vec!["Haus & Garten", "Küche & Esszimmer"]);
        assert_eq!(ad.shipping, Some(true));
        assert_eq!(ad.buy_now, Some(true));
    }

    #[test]
    fn price_lines() {
        assert_eq!(
            parse_price_line("7 € pro Stück VB   (Neupreis ca. 8–18 € pro Stück)"),
            (Some(7.0), PriceType::Negotiable)
        );
        assert_eq!(
            parse_price_line("Zu verschenken"),
            (None, PriceType::GiveAway)
        );
        assert_eq!(parse_price_line("15 €"), (Some(15.0), PriceType::Fixed));
    }

    #[test]
    fn attributes_and_description_last() {
        let ad = parse_ad_text(
            "ÜBERSCHRIFT: Rucksack\nPREIS: 40 € VB\nKATEGORIE: Freizeit, Hobby & Nachbarschaft > Sport & Camping\n\
             MERKMAL: Art = Camping\nZUSTAND: Gut\nBESCHREIBUNG:\nZeile 1\nZeile 2\n",
        )
        .unwrap();
        assert_eq!(
            ad.attributes.get("Art").map(String::as_str),
            Some("Camping")
        );
        assert_eq!(ad.condition.as_deref(), Some("Gut"));
        assert_eq!(ad.description, "Zeile 1\nZeile 2");
    }

    #[test]
    fn render_roundtrip() {
        let mut ad = parse_ad_text(SAMPLE).unwrap();
        ad.condition = Some("Sehr Gut".into());
        ad.attributes.insert("Art".into(), "Mühlen".into());
        ad.description += "\nZustand: gebraucht\nPREIS: steht im Text";
        let back = parse_ad_text(&render_ad_text(&ad)).unwrap();
        assert_eq!(back.title, ad.title);
        assert_eq!(back.description, ad.description);
        assert_eq!(back.price, ad.price);
        assert_eq!(back.price_type, ad.price_type);
        assert_eq!(back.category, ad.category);
        assert_eq!(back.condition, ad.condition);
        assert_eq!(back.attributes, ad.attributes);
        assert_eq!(back.shipping, ad.shipping);
        assert_eq!(back.buy_now, ad.buy_now);
    }

    #[test]
    fn known_key_inside_description_is_text() {
        // Files written by v0.2.1: ZUSTAND above, a "Zustand:" line inside the description.
        let ad = parse_ad_text(
            "ÜBERSCHRIFT: Barhocker\nPREIS: 30 € VB\nZUSTAND: Gut\n\nBESCHREIBUNG:\nZwei Hocker.\n\nZustand: Gebraucht. Kleine Delle.\n\nNur Abholung.\n",
        )
        .unwrap();
        assert_eq!(ad.condition.as_deref(), Some("Gut"));
        assert_eq!(
            ad.description,
            "Zwei Hocker.\n\nZustand: Gebraucht. Kleine Delle.\n\nNur Abholung."
        );
    }

    #[test]
    fn title_match() {
        assert!(same_title(
            "Braun Wanduhr schwarz, Ø 20 cm",
            "braun wanduhr schwarz Ø 20cm"
        ));
        assert!(!same_title("Braun Wanduhr", "Braun Wecker"));
    }

    #[test]
    fn categories() {
        assert_eq!(
            split_category("Mode & Beauty > Herrenschuhe (oder Damenschuhe)"),
            vec!["Mode & Beauty", "Herrenschuhe"]
        );
        assert_eq!(
            split_category("Elektronik > Handy & Telefon > Zubehör"),
            vec!["Elektronik", "Handy & Telefon", "Zubehör"]
        );
    }
}
