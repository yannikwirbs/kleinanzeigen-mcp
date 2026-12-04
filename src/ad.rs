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
    /// true: if Kleinanzeigen's price comparison rates the price below the typical range,
    /// raise it to the lower end of that range. Prices are never lowered.
    #[serde(default)]
    pub raise_low_price: bool,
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

/// Kleinanzeigen's rating of a price, same wording as the price comparison in the ad form.
pub fn price_label(
    price: u32,
    recommended: u32,
    typical: (u32, u32),
    range: Option<(u32, u32)>,
) -> &'static str {
    if price == recommended {
        return "Empfohlener Preis";
    }
    if let Some((lo, hi)) = range {
        if price < lo {
            return "sehr niedriger Preis";
        }
        if price > hi {
            return "sehr hoher Preis";
        }
    }
    if price < typical.0 {
        "niedriger Preis"
    } else if price > typical.1 {
        "hoher Preis"
    } else {
        "typischer Preis"
    }
}

#[cfg(test)]
mod label_tests {
    use super::price_label;

    #[test]
    fn labels_follow_the_form() {
        let t = (5, 16);
        let r = Some((3, 27));
        assert_eq!(price_label(10, 10, t, r), "Empfohlener Preis");
        assert_eq!(price_label(2, 10, t, r), "sehr niedriger Preis");
        assert_eq!(price_label(3, 10, t, r), "niedriger Preis");
        assert_eq!(price_label(5, 10, t, r), "typischer Preis");
        assert_eq!(price_label(20, 10, t, r), "hoher Preis");
        assert_eq!(price_label(30, 10, t, r), "sehr hoher Preis");
    }
}
