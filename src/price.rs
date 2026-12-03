//! Parsing of Kleinanzeigen price strings such as "15 € VB", "1.250 €" or "Zu verschenken".

use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Price {
    /// Amount in euros, if the ad states one.
    pub amount: Option<f64>,
    /// "VB" (Verhandlungsbasis) – price is negotiable.
    pub negotiable: bool,
    /// "Zu verschenken" – free.
    pub give_away: bool,
    /// The text as shown on the site.
    pub raw: String,
}

static AMOUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d{1,3}(?:\.\d{3})+|\d+)(?:,(\d{1,2}))?\s*€").unwrap());

/// Returns true if a text looks like a price label on Kleinanzeigen.
pub fn looks_like_price(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > 40 {
        return false;
    }
    AMOUNT.is_match(t) || t == "VB" || t.to_lowercase().contains("verschenken")
}

pub fn parse_price(text: &str) -> Price {
    let raw = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = raw.to_lowercase();
    let amount = AMOUNT.captures(&raw).map(|c| {
        let euros: f64 = c[1].replace('.', "").parse().unwrap_or(0.0);
        let cents: f64 = c
            .get(2)
            .map(|m| {
                let s = m.as_str();
                let v: f64 = s.parse().unwrap_or(0.0);
                if s.len() == 1 { v / 10.0 } else { v / 100.0 }
            })
            .unwrap_or(0.0);
        euros + cents
    });
    Price {
        amount,
        negotiable: raw.split_whitespace().any(|w| w == "VB"),
        give_away: lower.contains("verschenken"),
        raw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_formats() {
        let p = parse_price("15 €");
        assert_eq!(p.amount, Some(15.0));
        assert!(!p.negotiable);

        let p = parse_price("35 € VB");
        assert_eq!(p.amount, Some(35.0));
        assert!(p.negotiable);

        let p = parse_price("1.250 €");
        assert_eq!(p.amount, Some(1250.0));

        let p = parse_price("12,50 €");
        assert_eq!(p.amount, Some(12.5));

        let p = parse_price("VB");
        assert_eq!(p.amount, None);
        assert!(p.negotiable);

        let p = parse_price("Zu verschenken");
        assert!(p.give_away);
        assert_eq!(p.amount, None);
    }

    #[test]
    fn detects_price_labels() {
        assert!(looks_like_price("15 € VB"));
        assert!(looks_like_price("Zu verschenken"));
        assert!(!looks_like_price(
            "Ich verkaufe eine Mühle für 15 € weil ich umziehe und keinen Platz mehr habe"
        ));
        assert!(!looks_like_price("Versand möglich"));
    }
}
