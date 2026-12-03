//! Search URL building, result page parsing and price statistics.

use crate::price::{Price, looks_like_price, parse_price};
use regex::Regex;
use schemars::JsonSchema;
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub const BASE_URL: &str = "https://www.kleinanzeigen.de";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// Kleinanzeigen's default order (newest first).
    #[default]
    Newest,
    /// Cheapest first.
    PriceAsc,
}

/// Everything needed to build a search URL. `location_id` must already be resolved.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    pub query: String,
    pub category_id: Option<u32>,
    pub location_id: Option<u64>,
    pub radius_km: Option<u32>,
    pub min_price: Option<u32>,
    pub max_price: Option<u32>,
    pub sort: Sort,
    pub page: u32,
}

/// Turns a free text query into the path segment Kleinanzeigen uses ("Pfeffermühle Peugeot" -> "pfeffermuehle-peugeot").
pub fn slugify(query: &str) -> String {
    let mut out = String::new();
    for ch in query.to_lowercase().chars() {
        match ch {
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'ß' => out.push_str("ss"),
            c if c.is_ascii_alphanumeric() => out.push(c),
            _ => {
                if !out.ends_with('-') && !out.is_empty() {
                    out.push('-')
                }
            }
        }
    }
    out.trim_end_matches('-').to_string()
}

pub fn build_search_url(q: &SearchQuery) -> String {
    let mut prefixes: Vec<String> = Vec::new();
    if q.sort == Sort::PriceAsc {
        prefixes.push("sortierung:preis".into());
    }
    if q.min_price.is_some() || q.max_price.is_some() {
        prefixes.push(format!(
            "preis:{}:{}",
            q.min_price.map(|v| v.to_string()).unwrap_or_default(),
            q.max_price.map(|v| v.to_string()).unwrap_or_default()
        ));
    }
    if q.page > 1 {
        prefixes.push(format!("seite:{}", q.page));
    }
    let mut suffix = String::from("k0");
    if let Some(c) = q.category_id {
        suffix.push_str(&format!("c{c}"));
    }
    if let Some(l) = q.location_id {
        suffix.push_str(&format!("l{l}"));
        if let Some(r) = q.radius_km {
            suffix.push_str(&format!("r{r}"));
        }
    }
    let slug = slugify(&q.query);
    let mut path = String::from("/s-");
    if !prefixes.is_empty() {
        path.push_str(&prefixes.join("/"));
        path.push('/');
    }
    path.push_str(&slug);
    path.push('/');
    path.push_str(&suffix);
    format!("{BASE_URL}{path}")
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SearchResultItem {
    pub id: String,
    pub title: String,
    pub url: String,
    pub price: Option<Price>,
    pub location: Option<String>,
    pub distance: Option<String>,
    pub date: Option<String>,
    pub description_snippet: Option<String>,
    pub image: Option<String>,
    /// Badges such as "Versand möglich", "Direkt kaufen", "Nur Abholung".
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SearchPage {
    pub url: String,
    pub total_results: Option<u64>,
    pub items: Vec<SearchResultItem>,
}

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("valid selector")
}

static TOTAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"von\s+([\d.]+)").unwrap());
static DISTANCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\(\s*\d+\s*km\s*\)$").unwrap());

fn text_of(el: &ElementRef) -> String {
    el.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute(href: &str) -> String {
    let href = href.split('?').next().unwrap_or(href);
    if href.starts_with("http") {
        href.to_string()
    } else {
        format!("{BASE_URL}{href}")
    }
}

pub fn parse_search_page(html: &str, url: &str) -> SearchPage {
    let doc = Html::parse_document(html);
    let total_results = doc
        .select(&sel("h1"))
        .next()
        .map(|h| text_of(&h))
        .and_then(|t| TOTAL.captures(&t).map(|c| c[1].replace('.', "")))
        .and_then(|n| n.parse().ok());

    let article_sel = sel("article[data-adid]");
    let title_sel = sel("h3 a");
    let h3_sel = sel("h3");
    let desc_sel = sel("h3 + p");
    let p_sel = sel("p");
    let loc_sel = sel(r#"svg[data-title="locationOutline"] ~ span"#);
    let date_sel = sel(r#"svg[data-title="calendarOutline"] + span"#);
    let img_sel = sel("img");
    let tag_sel = sel("span[data-dhl-promotion]");
    let ld_sel = sel(r#"script[type="application/ld+json"]"#);

    let mut items = Vec::new();
    for art in doc.select(&article_sel) {
        let id = art
            .value()
            .attr("data-adid")
            .unwrap_or_default()
            .to_string();
        let href = art
            .value()
            .attr("data-href")
            .map(str::to_string)
            .or_else(|| {
                art.select(&title_sel)
                    .next()
                    .and_then(|a| a.value().attr("href").map(str::to_string))
            })
            .unwrap_or_default();
        let ld: Option<serde_json::Value> = art
            .select(&ld_sel)
            .next()
            .and_then(|s| serde_json::from_str(&s.text().collect::<String>()).ok());
        let title = art
            .select(&title_sel)
            .next()
            .map(|a| text_of(&a))
            .filter(|t| !t.is_empty())
            .or_else(|| {
                ld.as_ref()
                    .and_then(|v| v["title"].as_str().map(str::to_string))
            })
            .unwrap_or_default();

        let h3_ids: Vec<_> = art.select(&h3_sel).map(|h| h.id()).collect();
        // The snippet paragraph directly follows the title and may itself mention a price.
        let desc_ids: Vec<_> = art.select(&desc_sel).map(|p| p.id()).collect();
        let price = art
            .select(&p_sel)
            .filter(|p| !desc_ids.contains(&p.id()))
            .filter(|p| !p.ancestors().any(|a| h3_ids.contains(&a.id())))
            .map(|p| text_of(&p))
            .find(|t| looks_like_price(t))
            .map(|t| parse_price(&t));

        let mut location = None;
        let mut distance = None;
        for span in art.select(&loc_sel) {
            let t = text_of(&span);
            if DISTANCE.is_match(&t) {
                distance = Some(t.trim_matches(|c| c == '(' || c == ')').trim().to_string());
            } else if location.is_none() && !t.is_empty() {
                location = Some(t);
            }
        }
        let date = art.select(&date_sel).next().map(|s| text_of(&s));
        let description_snippet = art
            .select(&desc_sel)
            .next()
            .map(|p| text_of(&p))
            .filter(|t| !t.is_empty());
        let image = art
            .select(&img_sel)
            .next()
            .and_then(|i| i.value().attr("src").map(str::to_string))
            .or_else(|| {
                ld.as_ref()
                    .and_then(|v| v["contentUrl"].as_str().map(str::to_string))
            });
        let mut tags: Vec<String> = art
            .select(&tag_sel)
            .map(|s| text_of(&s))
            .filter(|t| !t.is_empty())
            .collect();
        tags.dedup();

        if id.is_empty() {
            continue;
        }
        items.push(SearchResultItem {
            id,
            title,
            url: absolute(&href),
            price,
            location,
            distance,
            date,
            description_snippet,
            image,
            tags,
        });
    }
    SearchPage {
        url: url.to_string(),
        total_results,
        items,
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PriceStats {
    /// Listings looked at.
    pub listings_analyzed: usize,
    /// Listings with a usable euro amount (give-aways and "VB" without amount excluded).
    pub priced_listings: usize,
    pub negotiable_share_percent: Option<f64>,
    pub min: Option<f64>,
    pub p25: Option<f64>,
    pub median: Option<f64>,
    pub p75: Option<f64>,
    pub max: Option<f64>,
    pub mean: Option<f64>,
}

fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = p * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    let v = sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64);
    Some((v * 100.0).round() / 100.0)
}

/// Kleinanzeigen fills short result pages with listings from outside the search area (other
/// cities, other categories). Those come after the real hits, so cut the page at the total.
/// Returns how many items were removed.
pub fn drop_results_outside_search(page: &mut SearchPage, page_number: u32) -> usize {
    let Some(total) = page.total_results else {
        return 0;
    };
    let offset = (page_number.saturating_sub(1) as u64) * 25;
    let keep = total.saturating_sub(offset) as usize;
    let removed = page.items.len().saturating_sub(keep);
    page.items.truncate(keep);
    removed
}

pub fn price_stats(items: &[SearchResultItem]) -> PriceStats {
    let mut amounts: Vec<f64> = items
        .iter()
        .filter_map(|i| i.price.as_ref())
        .filter(|p| !p.give_away)
        .filter_map(|p| p.amount)
        .filter(|a| *a > 0.0)
        .collect();
    amounts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let with_price: Vec<_> = items.iter().filter_map(|i| i.price.as_ref()).collect();
    let negotiable = with_price.iter().filter(|p| p.negotiable).count();
    let mean = if amounts.is_empty() {
        None
    } else {
        Some(((amounts.iter().sum::<f64>() / amounts.len() as f64) * 100.0).round() / 100.0)
    };
    PriceStats {
        listings_analyzed: items.len(),
        priced_listings: amounts.len(),
        negotiable_share_percent: if with_price.is_empty() {
            None
        } else {
            Some(((negotiable as f64 / with_price.len() as f64) * 1000.0).round() / 10.0)
        },
        min: amounts.first().copied(),
        p25: percentile(&amounts, 0.25),
        median: percentile(&amounts, 0.5),
        p75: percentile(&amounts, 0.75),
        max: amounts.last().copied(),
        mean,
    }
}

/// Parses the response of `/s-ort-empfehlungen.json?query=...` into (id, name) pairs, skipping "Deutschland".
pub fn parse_location_suggestions(json: &str) -> Vec<(u64, String)> {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(json) else {
        return vec![];
    };
    map.into_iter()
        .filter_map(|(k, v)| {
            let id: u64 = k.trim_start_matches('_').parse().ok()?;
            (id != 0).then(|| (id, v.as_str().unwrap_or_default().to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/search.html");

    #[test]
    fn slugs() {
        assert_eq!(slugify("Pfeffermühle Peugeot"), "pfeffermuehle-peugeot");
        assert_eq!(slugify("  Le Creuset, Tasse!! "), "le-creuset-tasse");
        assert_eq!(slugify("Größe 42"), "groesse-42");
    }

    #[test]
    fn urls() {
        let mut q = SearchQuery {
            query: "pfeffermühle".into(),
            page: 1,
            ..Default::default()
        };
        assert_eq!(
            build_search_url(&q),
            "https://www.kleinanzeigen.de/s-pfeffermuehle/k0"
        );
        q.category_id = Some(80);
        q.location_id = Some(3820);
        q.radius_km = Some(20);
        q.min_price = Some(10);
        q.max_price = Some(50);
        q.sort = Sort::PriceAsc;
        q.page = 2;
        assert_eq!(
            build_search_url(&q),
            "https://www.kleinanzeigen.de/s-sortierung:preis/preis:10:50/seite:2/pfeffermuehle/k0c80l3820r20"
        );
        let q = SearchQuery {
            query: "x".into(),
            max_price: Some(20),
            page: 1,
            ..Default::default()
        };
        assert_eq!(
            build_search_url(&q),
            "https://www.kleinanzeigen.de/s-preis::20/x/k0"
        );
    }

    #[test]
    fn parses_fixture() {
        let page = parse_search_page(FIXTURE, "u");
        assert_eq!(page.total_results, Some(29));
        assert_eq!(page.items.len(), 3);

        let a = &page.items[0];
        assert_eq!(a.id, "3512071373");
        assert_eq!(
            a.title,
            "ZWILLING ENFINIGY elektrische Pfeffer-/Salzmühle schwarz"
        );
        assert_eq!(
            a.url,
            "https://www.kleinanzeigen.de/s-anzeige/zwilling-enfinigy-elektrische-pfeffer-salzmuehle-schwarz/3512071373-86-27977"
        );
        let p = a.price.as_ref().unwrap();
        assert_eq!(p.amount, Some(35.0));
        assert!(p.negotiable);
        assert_eq!(a.location.as_deref(), Some("01237 Seidnitz/Dobritz"));
        assert_eq!(a.distance.as_deref(), Some("5 km"));
        assert_eq!(a.date.as_deref(), Some("13.09.2026"));
        assert_eq!(a.tags, vec!["Direkt kaufen", "Versand möglich"]);
        assert!(a.image.as_deref().unwrap().contains("68fad9cc"));

        let b = &page.items[1];
        assert_eq!(
            b.price.as_ref().unwrap().amount,
            Some(45.0),
            "current price, not the crossed-out one"
        );
        assert_eq!(b.date.as_deref(), Some("Heute, 14:47"));

        let c = &page.items[2];
        assert!(c.price.as_ref().unwrap().give_away);
        assert_eq!(c.tags, vec!["Nur Abholung"]);
    }

    #[test]
    fn drops_padding_results() {
        let mut page = parse_search_page(FIXTURE, "u");
        page.total_results = Some(1);
        assert_eq!(drop_results_outside_search(&mut page, 1), 2);
        assert_eq!(page.items.len(), 1);
        let mut page = parse_search_page(FIXTURE, "u");
        page.total_results = Some(27);
        assert_eq!(drop_results_outside_search(&mut page, 2), 1);
        let mut page = parse_search_page(FIXTURE, "u");
        page.total_results = None;
        assert_eq!(drop_results_outside_search(&mut page, 1), 0);
    }

    #[test]
    fn stats() {
        let page = parse_search_page(FIXTURE, "u");
        let s = price_stats(&page.items);
        assert_eq!(s.listings_analyzed, 3);
        assert_eq!(s.priced_listings, 2);
        assert_eq!(s.min, Some(35.0));
        assert_eq!(s.max, Some(45.0));
        assert_eq!(s.median, Some(40.0));
    }

    #[test]
    fn locations() {
        let j = r#"{ "_0" : "Deutschland", "_3820" : "Dresden - Sachsen", "_3864" : "Pieschen - Dresden" }"#;
        let l = parse_location_suggestions(j);
        assert_eq!(l[0], (3820, "Dresden - Sachsen".to_string()));
        assert_eq!(l.len(), 2);
    }
}
