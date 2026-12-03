//! Parsing of a single ad page (`/s-anzeige/...`).

use crate::price::{Price, parse_price};
use crate::search::BASE_URL;
use schemars::JsonSchema;
use scraper::{ElementRef, Html, Selector};
use serde::Serialize;

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Listing {
    pub id: Option<String>,
    pub url: String,
    pub title: String,
    pub price: Option<Price>,
    /// e.g. "+ Versand ab 2,99 €" – absent for pickup-only ads.
    pub shipping: Option<String>,
    pub location: Option<String>,
    pub date: Option<String>,
    pub views: Option<u64>,
    /// Category specific details such as "Art" or "Zustand".
    pub details: Vec<Detail>,
    pub description: String,
    pub images: Vec<String>,
    pub seller: Option<Seller>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Detail {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Seller {
    pub name: String,
    pub user_id: Option<String>,
    pub profile_url: Option<String>,
    /// e.g. "Privater Nutzer" / "Gewerblicher Nutzer"
    pub kind: Option<String>,
    pub active_since: Option<String>,
    pub ads_online: Option<String>,
    pub badges: Vec<String>,
}

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("valid selector")
}

fn text_of(el: &ElementRef) -> String {
    el.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn first_text(doc: &Html, s: &str) -> Option<String> {
    doc.select(&sel(s))
        .next()
        .map(|e| text_of(&e))
        .filter(|t| !t.is_empty())
}

/// Text with `<br>` and paragraph breaks preserved.
fn multiline_text(el: &ElementRef) -> String {
    let html = el
        .inner_html()
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n");
    let frag = Html::parse_fragment(&html);
    let raw: String = frag.root_element().text().collect();
    raw.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Accepts a numeric ad id or a full / relative ad URL and returns an absolute URL.
pub fn listing_url(id_or_url: &str) -> String {
    let s = id_or_url.trim();
    if s.chars().all(|c| c.is_ascii_digit()) {
        // Kleinanzeigen redirects /s-anzeige/<id> to the canonical URL.
        format!("{BASE_URL}/s-anzeige/{s}")
    } else if s.starts_with("http") {
        s.to_string()
    } else {
        format!("{BASE_URL}/{}", s.trim_start_matches('/'))
    }
}

pub fn parse_listing(html: &str, url: &str) -> Listing {
    let doc = Html::parse_document(html);
    let title = first_text(&doc, "#viewad-title").unwrap_or_default();
    let price = first_text(&doc, "#viewad-price").map(|t| parse_price(&t));
    let shipping = first_text(&doc, "#viewad-price + span").filter(|t| t.contains("Versand"));
    let location = first_text(&doc, "#viewad-locality");
    let date = first_text(
        &doc,
        r#"#viewad-main-info svg[data-title="calendarOutline"] + span"#,
    );
    let views = first_text(&doc, "#viewad-cntr-num").and_then(|t| t.replace('.', "").parse().ok());
    let id = doc
        .select(&sel("#viewad-ad-id-box span"))
        .map(|s| text_of(&s))
        .find(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()));

    let details = doc
        .select(&sel("#viewad-details li"))
        .filter_map(|li| {
            let spans: Vec<String> = li
                .select(&sel("span"))
                .map(|s| text_of(&s))
                .filter(|t| !t.is_empty())
                .collect();
            match spans.as_slice() {
                [label, value, ..] => Some(Detail {
                    label: label.clone(),
                    value: value.clone(),
                }),
                [only] => Some(Detail {
                    label: only.clone(),
                    value: String::new(),
                }),
                _ => None,
            }
        })
        .collect();

    let description = doc
        .select(&sel("#viewad-description-text"))
        .next()
        .map(|d| multiline_text(&d))
        .unwrap_or_default();

    let mut images: Vec<String> = doc
        .select(&sel(
            "#viewad-image, #vip-gallery-carrousel img, [data-imgsrc]",
        ))
        .filter_map(|i| {
            i.value()
                .attr("data-imgsrc")
                .or(i.value().attr("src"))
                .map(str::to_string)
        })
        .filter(|s| s.contains("img.kleinanzeigen.de"))
        .collect();
    images.dedup();

    let seller = doc.select(&sel("#viewad-contact")).next().and_then(|box_| {
        let link = box_
            .select(&sel(r#"a[href*="bestandsliste"]"#))
            .find(|a| !text_of(a).is_empty() && text_of(a).chars().count() > 1)
            .or_else(|| box_.select(&sel(r#"a[href*="bestandsliste"]"#)).next())?;
        let href = link.value().attr("href").unwrap_or_default();
        let user_id = href
            .split("userId=")
            .nth(1)
            .map(|s| s.split('&').next().unwrap_or(s).to_string());
        let spans: Vec<String> = box_.select(&sel("span")).map(|s| text_of(&s)).collect();
        Some(Seller {
            name: text_of(&link),
            user_id,
            profile_url: Some(format!("{BASE_URL}{href}")),
            kind: spans
                .iter()
                .find(|t| t.ends_with("Nutzer") || t.contains("Anbieter"))
                .cloned(),
            active_since: spans
                .iter()
                .find(|t| t.starts_with("Aktiv seit"))
                .map(|t| t.trim_start_matches("Aktiv seit").trim().to_string()),
            ads_online: first_text(&doc, "#poster-other-ads-link"),
            badges: box_
                .select(&sel("span.truncate"))
                .map(|s| text_of(&s))
                .filter(|t| !t.is_empty())
                .collect(),
        })
    });

    Listing {
        id,
        url: url.split('?').next().unwrap_or(url).to_string(),
        title,
        price,
        shipping,
        location,
        date,
        views,
        details,
        description,
        images,
        seller,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/listing.html");

    #[test]
    fn parses_fixture() {
        let l = parse_listing(
            FIXTURE,
            "https://www.kleinanzeigen.de/s-anzeige/x/3589341275-86-9224?cid=1",
        );
        assert_eq!(l.id.as_deref(), Some("3589341275"));
        assert_eq!(
            l.url,
            "https://www.kleinanzeigen.de/s-anzeige/x/3589341275-86-9224"
        );
        assert_eq!(l.title, "Edelstahl Pfeffermühle mit Peugeot Mahlwerk");
        assert_eq!(l.price.as_ref().unwrap().amount, Some(15.0));
        assert_eq!(l.shipping.as_deref(), Some("+ Versand ab 2,99 €"));
        assert_eq!(
            l.location.as_deref(),
            Some("88212 Baden-Württemberg - Ravensburg")
        );
        assert_eq!(l.date.as_deref(), Some("03.12.2026"));
        assert_eq!(l.views, Some(12));
        assert_eq!(l.details.len(), 2);
        assert_eq!(l.details[0].label, "Art");
        assert_eq!(l.details[0].value, "Weiteres Küche & Esszimmer");
        assert!(l.description.starts_with(
            "Ich biete eine hochwertige Pfeffermühle aus Edelstahl an.\n\n- Material"
        ));
        assert_eq!(l.images.len(), 1);
        let s = l.seller.unwrap();
        assert_eq!(s.name, "Schmitt");
        assert_eq!(s.user_id.as_deref(), Some("67373605"));
        assert_eq!(s.kind.as_deref(), Some("Privater Nutzer"));
        assert_eq!(s.active_since.as_deref(), Some("22.09.2019"));
        assert_eq!(s.ads_online.as_deref(), Some("33 Anzeigen online"));
        assert_eq!(s.badges, vec!["TOP Zufriedenheit"]);
    }

    #[test]
    fn urls() {
        assert_eq!(
            listing_url("3589341275"),
            "https://www.kleinanzeigen.de/s-anzeige/3589341275"
        );
        assert_eq!(
            listing_url("/s-anzeige/a/1-2-3"),
            "https://www.kleinanzeigen.de/s-anzeige/a/1-2-3"
        );
    }
}
