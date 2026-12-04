//! Managing existing ads: reserve / reactivate / extend, and the weekly price reduction.

use crate::account::{self, MyAd, csrf_token, list_my_ads, require_login};
use crate::browser::eval_value;
use crate::price::parse_price;
use anyhow::{Result, bail};
use chromiumoxide::page::Page;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdState {
    /// "Reserviert" – the ad is paused and hidden from search.
    Reserved,
    /// Back online after being reserved.
    Active,
    /// Extend the runtime of an ad (free for private sellers).
    Extend,
}

/// Reserves, reactivates or extends one of the user's ads.
pub async fn set_state(page: &Page, ad_id: u64, state: AdState) -> Result<String> {
    require_login(page).await?;
    let token = csrf_token(page).await?;
    let (url, done) = match state {
        AdState::Reserved => (
            format!("/m-anzeige-pausieren.json?adId={ad_id}"),
            "als reserviert markiert (pausiert)",
        ),
        AdState::Active => (
            format!("/m-anzeige-fortsetzen.json?adId={ad_id}"),
            "wieder aktiviert",
        ),
        AdState::Extend => (
            format!("/m-anzeigen-verlaengern.json?ids={ad_id}"),
            "verlängert",
        ),
    };
    let r = eval_value(
        page,
        &format!(
            "(async () => {{ const r = await fetch({}, {{method:'POST', credentials:'include', headers:{{'x-csrf-token': {}}}}}); \
             let body = null; try {{ body = await r.json(); }} catch {{}} return {{status: r.status, body}}; }})()",
            serde_json::to_string(&url)?,
            serde_json::to_string(&token)?
        ),
    )
    .await?;
    match r["status"].as_u64() {
        Some(200..=299) if r["body"]["success"].as_bool() != Some(false) => {
            Ok(format!("Anzeige {ad_id} {done}."))
        }
        other => bail!("Aktion fehlgeschlagen (HTTP {other:?}): {}", r["body"]),
    }
}

// ---------- weekly price reduction ----------

/// Days since 1970-01-01 for a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Parses "13.11.2026" into days since the epoch.
pub fn parse_de_date(s: &str) -> Option<i64> {
    let mut it = s.trim().split('.');
    let d = it.next()?.trim().parse().ok()?;
    let m = it.next()?.trim().parse().ok()?;
    let y = it.next()?.trim().parse().ok()?;
    Some(days_from_civil(y, m, d))
}

fn today() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Kleinanzeigen dates are German local dates; one hour offset is close enough for day counts.
    (secs + 3600) / 86_400
}

/// Remembers when the MCP last lowered the price of an ad, so it isn't lowered again too soon.
#[derive(Debug, Default, Serialize, Deserialize)]
struct History {
    /// ad id -> day (since epoch) of the last price reduction
    reduced: BTreeMap<String, i64>,
}

fn history_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("kleinanzeigen-mcp")
        .join("price-history.json")
}

fn load_history() -> History {
    std::fs::read_to_string(history_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_history(h: &History) -> Result<()> {
    let p = history_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(p, serde_json::to_string_pretty(h)?)?;
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct ReduceRule {
    /// Only ads unchanged (since publishing or the last reduction) for at least this many days.
    pub min_age_days: i64,
    /// Lower by this many percent.
    pub percent: u32,
    /// Never go below this price.
    pub min_price: u32,
}

#[derive(Debug, Serialize, JsonSchema, Clone)]
pub struct Reduction {
    pub id: String,
    pub title: String,
    pub old_price: u32,
    pub new_price: u32,
    pub days_unchanged: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Skipped {
    pub id: String,
    pub title: String,
    pub reason: String,
}

/// The new price after one reduction step, or None if it can't go lower.
pub fn reduced_price(old: u32, rule: &ReduceRule) -> Option<u32> {
    let cut = (old as f64 * rule.percent as f64 / 100.0).round().max(1.0) as u32;
    let new = old.saturating_sub(cut).max(rule.min_price);
    (new < old).then_some(new)
}

fn plan(
    ads: &[MyAd],
    rule: &ReduceRule,
    history: &History,
    now: i64,
) -> (Vec<Reduction>, Vec<Skipped>) {
    let mut todo = Vec::new();
    let mut skipped = Vec::new();
    for ad in ads {
        let id = match &ad.id {
            Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        let skip = |reason: &str| Skipped {
            id: id.clone(),
            title: ad.title.clone(),
            reason: reason.to_string(),
        };
        if ad.state.as_deref() != Some("active") {
            skipped.push(skip(&format!(
                "nicht aktiv ({})",
                ad.state.as_deref().unwrap_or("?")
            )));
            continue;
        }
        if ad.price_type.as_deref() == Some("GIVE_AWAY") {
            skipped.push(skip("zu verschenken"));
            continue;
        }
        let Some(old) = ad
            .price
            .as_deref()
            .and_then(|p| parse_price(p).amount)
            .map(|a| a.round() as u32)
        else {
            skipped.push(skip("kein Preis"));
            continue;
        };
        let since = ad
            .created
            .as_deref()
            .or(ad.activated.as_deref())
            .and_then(parse_de_date)
            .into_iter()
            .chain(history.reduced.get(&id).copied())
            .max();
        let Some(since) = since else {
            skipped.push(skip("Einstelldatum unbekannt"));
            continue;
        };
        let age = now - since;
        if age < rule.min_age_days {
            skipped.push(skip(&format!(
                "erst {age} Tage unverändert (Regel: {} Tage)",
                rule.min_age_days
            )));
            continue;
        }
        match reduced_price(old, rule) {
            Some(new) => todo.push(Reduction {
                id,
                title: ad.title.clone(),
                old_price: old,
                new_price: new,
                days_unchanged: age,
                result: None,
            }),
            None => skipped.push(skip(&format!(
                "schon beim Mindestpreis ({} €)",
                rule.min_price
            ))),
        }
    }
    (todo, skipped)
}

/// Finds active ads that haven't changed for a while and lowers their price.
/// With `dry_run` only the plan is returned.
pub async fn reduce_stale_prices(page: &Page, rule: ReduceRule, dry_run: bool) -> Result<Value> {
    if rule.percent == 0 || rule.percent >= 100 {
        bail!("percent muss zwischen 1 und 99 liegen");
    }
    let ads = list_my_ads(page).await?;
    let mut history = load_history();
    let now = today();
    let (mut todo, skipped) = plan(&ads, &rule, &history, now);
    if !dry_run {
        for r in &mut todo {
            let Ok(id) = r.id.parse::<u64>() else {
                r.result = Some("ungültige Anzeigen-ID".into());
                continue;
            };
            match account::update_price(page, id, Some(r.new_price), None, false).await {
                Ok(rep) if rep.submitted => {
                    history.reduced.insert(r.id.clone(), now);
                    r.result = Some("gesenkt".into());
                }
                Ok(rep) => {
                    r.result = Some(format!(
                        "nicht gespeichert: {}",
                        rep.next_step.unwrap_or_else(|| rep.warnings.join("; "))
                    ))
                }
                Err(e) => r.result = Some(format!("Fehler: {e:#}")),
            }
        }
        save_history(&history)?;
    }
    Ok(json!({
        "dry_run": dry_run,
        "rule": {
            "min_age_days": rule.min_age_days,
            "percent": rule.percent,
            "min_price": rule.min_price,
        },
        "reduce": todo,
        "skipped": skipped,
        "next_step": if dry_run && !todo.is_empty() {
            Some("Nur geplant. Mit dry_run=false ausführen, nachdem der Nutzer zugestimmt hat.")
        } else {
            None
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ad(id: u64, price: &str, created: &str, state: &str) -> MyAd {
        MyAd {
            id: json!(id),
            title: format!("Ad {id}"),
            price: Some(price.into()),
            price_type: Some("NEGOTIABLE".into()),
            state: Some(state.into()),
            category: None,
            created: Some(created.into()),
            activated: None,
            ends: None,
            buy_now: None,
            views: None,
            watchers: None,
            replies: None,
            url: None,
        }
    }

    #[test]
    fn dates() {
        assert_eq!(parse_de_date("01.01.1970"), Some(0));
        assert_eq!(
            parse_de_date("13.11.2026").unwrap() - parse_de_date("06.11.2026").unwrap(),
            7
        );
        assert_eq!(
            parse_de_date("01.03.2028").unwrap() - parse_de_date("28.02.2028").unwrap(),
            2
        );
    }

    #[test]
    fn reduction_steps() {
        let rule = ReduceRule {
            min_age_days: 7,
            percent: 20,
            min_price: 2,
        };
        assert_eq!(reduced_price(30, &rule), Some(24));
        assert_eq!(reduced_price(3, &rule), Some(2));
        assert_eq!(reduced_price(2, &rule), None);
        assert_eq!(reduced_price(1, &rule), None);
    }

    #[test]
    fn plan_respects_age_state_and_history() {
        let rule = ReduceRule {
            min_age_days: 7,
            percent: 20,
            min_price: 1,
        };
        let now = parse_de_date("20.11.2026").unwrap();
        let ads = vec![
            ad(1, "30 € VB", "01.11.2026", "active"),
            ad(2, "30 € VB", "18.11.2026", "active"),
            ad(3, "30 € VB", "01.11.2026", "paused"),
            ad(4, "30 € VB", "01.11.2026", "active"),
        ];
        let mut h = History::default();
        h.reduced
            .insert("4".into(), parse_de_date("17.11.2026").unwrap());
        let (todo, skipped) = plan(&ads, &rule, &h, now);
        assert_eq!(todo.len(), 1);
        assert_eq!(todo[0].id, "1");
        assert_eq!(todo[0].new_price, 24);
        assert_eq!(skipped.len(), 3);
    }
}
