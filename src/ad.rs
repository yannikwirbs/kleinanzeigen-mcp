//! The ad model used for publishing.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PriceType {
    /// Festpreis
    Fixed,
    /// VB – Verhandlungsbasis
    #[default]
    Negotiable,
    /// Zu verschenken
    GiveAway,
}

impl PriceType {
    /// Label of the option in the Kleinanzeigen form.
    pub fn label(self) -> &'static str {
        match self {
            PriceType::Fixed => "Festpreis",
            PriceType::Negotiable => "VB",
            PriceType::GiveAway => "Zu verschenken",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct AdDraft {
    /// Ad title (max. 65 characters on Kleinanzeigen).
    pub title: String,
    /// Ad description (max. 4000 characters).
    pub description: String,
    /// Price in whole euros. Required unless price_type is give_away.
    #[serde(default)]
    pub price: Option<u32>,
    /// fixed = Festpreis, negotiable = VB (default), give_away = Zu verschenken.
    #[serde(default)]
    pub price_type: PriceType,
    /// Category path, e.g. ["Haus & Garten", "Küche & Esszimmer"]. Matched against Kleinanzeigen's
    /// suggestions first, then picked in the category dialog. Leave empty to accept the first suggestion.
    #[serde(default)]
    pub category: Vec<String>,
    /// Condition: "Neu", "Sehr Gut", "Gut" or "In Ordnung" (or new / like_new / ok / alright).
    #[serde(default)]
    pub condition: Option<String>,
    /// Further category attributes by label or field id, e.g. {"Farbe": "Schwarz", "Größe": "42"}.
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    /// true = "Versand möglich", false = "Nur Abholung". Default: keep the form default.
    #[serde(default)]
    pub shipping: Option<bool>,
    /// Offer "Direkt kaufen" (only possible with shipping). Default: keep the form default.
    #[serde(default)]
    pub buy_now: Option<bool>,
    /// Absolute paths of up to 20 photos (jpg, png, gif, heic) on this computer.
    #[serde(default)]
    pub images: Vec<PathBuf>,
    /// Postcode of the item's location. Only needed if the account has no address or it should differ.
    #[serde(default)]
    pub zip_code: Option<String>,
    /// true for a "Gesuch" (wanted ad) instead of an offer.
    #[serde(default)]
    pub wanted: bool,
}

impl AdDraft {
    pub fn validate(&self) -> Result<(), String> {
        let mut errs = vec![];
        if self.title.trim().is_empty() {
            errs.push("Titel fehlt".to_string());
        }
        if self.title.chars().count() > 65 {
            errs.push(format!(
                "Titel ist {} Zeichen lang, erlaubt sind 65",
                self.title.chars().count()
            ));
        }
        if self.description.trim().is_empty() {
            errs.push("Beschreibung fehlt".to_string());
        }
        if self.description.chars().count() > 4000 {
            errs.push("Beschreibung ist länger als 4000 Zeichen".to_string());
        }
        if self.price.is_none() && self.price_type != PriceType::GiveAway {
            errs.push("Preis fehlt (oder price_type = give_away setzen)".to_string());
        }
        if let Some(z) = &self.zip_code
            && (z.len() != 5 || !z.chars().all(|c| c.is_ascii_digit()))
        {
            errs.push(format!("PLZ \"{z}\" ist keine fünfstellige Postleitzahl"));
        }
        if self.images.len() > 20 {
            errs.push("Maximal 20 Bilder".to_string());
        }
        for img in &self.images {
            if !img.is_file() {
                errs.push(format!("Bild nicht gefunden: {}", img.display()));
            }
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("; "))
        }
    }
}

/// Maps user input to the value used by the condition dialog.
pub fn condition_value(input: &str) -> Option<&'static str> {
    let s = input.trim().to_lowercase();
    match s.as_str() {
        "neu" | "new" => Some("new"),
        "sehr gut" | "sehr_gut" | "like_new" | "wie neu" | "neuwertig" => Some("like_new"),
        "gut" | "ok" | "good" => Some("ok"),
        "in ordnung" | "alright" | "akzeptabel" | "gebraucht" => Some("alright"),
        _ => None,
    }
}
