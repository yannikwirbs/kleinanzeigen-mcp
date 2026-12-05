//! Everything that needs the signed-in Kleinanzeigen session (runs inside the managed Chrome).

use crate::ad::{AdDraft, PriceType, condition_value, price_label};
use crate::browser::{self, current_url, eval, eval_value, goto, kamcp, set_text, wait_until};
use crate::search::BASE_URL;
use anyhow::{Context, Result, anyhow, bail};
use chromiumoxide::page::Page;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;

const POST_AD_URL: &str = "https://www.kleinanzeigen.de/p-anzeige-aufgeben-schritt2.html";
const LOGIN_URL: &str = "https://www.kleinanzeigen.de/m-einloggen.html";
const MY_ADS_URL: &str = "https://www.kleinanzeigen.de/m-meine-anzeigen.html";

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct AccountStatus {
    pub logged_in: bool,
    pub name: Option<String>,
    pub user_id: Option<Value>,
}

/// Checks the session by calling the "my ads" JSON endpoint from inside the page.
pub async fn status(page: &Page) -> Result<AccountStatus> {
    browser::ensure_on_site(page).await?;
    let r = eval_value(
        page,
        "(async () => { try { const r = await fetch('/m-meine-anzeigen-verwalten.json?sort=DEFAULT&pageNum=1', {credentials:'include', headers:{accept:'application/json'}}); \
         const t = await r.text(); try { const j = JSON.parse(t); return {ok: r.ok && Array.isArray(j.ads)}; } catch { return {ok:false}; } } catch(e) { return {ok:false}; } })()",
    )
    .await?;
    let logged_in = r["ok"].as_bool().unwrap_or(false);
    let user = if logged_in {
        kamcp(page, "loggedInUser()").await.unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Ok(AccountStatus {
        logged_in,
        name: user["name"].as_str().map(str::to_string),
        user_id: user.get("userId").cloned().filter(|v| !v.is_null()),
    })
}

/// Opens the login page in the visible browser window and waits up to `wait` for the user to
/// sign in. Returns the current status either way; the window stays open.
pub async fn login(page: &Page, wait: Duration) -> Result<AccountStatus> {
    let s = status(page).await?;
    if s.logged_in {
        return Ok(s);
    }
    goto(page, LOGIN_URL).await?;
    let _ = page.bring_to_front().await;
    let end = tokio::time::Instant::now() + wait;
    while tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_secs(3)).await;
        // Only check once the user has left the login/SSO pages, so typing isn't disturbed.
        let url = current_url(page).await;
        if url.starts_with(BASE_URL) && !url.contains("einloggen") {
            let s = status(page).await?;
            if s.logged_in {
                return Ok(s);
            }
        }
    }
    Ok(AccountStatus {
        logged_in: false,
        name: None,
        user_id: None,
    })
}

pub async fn require_login(page: &Page) -> Result<()> {
    if !status(page).await?.logged_in {
        bail!(
            "Nicht bei Kleinanzeigen angemeldet. Zuerst das Tool `login` aufrufen und im Browser-Fenster anmelden."
        );
    }
    Ok(())
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct MyAd {
    pub id: Value,
    pub title: String,
    pub price: Option<String>,
    pub price_type: Option<String>,
    pub state: Option<String>,
    pub category: Option<String>,
    pub created: Option<String>,
    pub activated: Option<String>,
    pub ends: Option<String>,
    pub buy_now: Option<bool>,
    pub views: Option<i64>,
    pub watchers: Option<i64>,
    pub replies: Option<i64>,
    pub url: Option<String>,
}

pub async fn list_my_ads(page: &Page) -> Result<Vec<MyAd>> {
    require_login(page).await?;
    let mut out = Vec::new();
    for page_num in 1..=40 {
        let j = eval_value(
            page,
            &format!(
                "(async () => {{ const r = await fetch('/m-meine-anzeigen-verwalten.json?sort=DEFAULT&pageNum={page_num}', {{credentials:'include'}}); return await r.json(); }})()"
            ),
        )
        .await?;
        let ads = j["ads"].as_array().cloned().unwrap_or_default();
        for a in &ads {
            let s = |k: &str| a[k].as_str().map(str::to_string);
            out.push(MyAd {
                id: a["id"].clone(),
                title: s("title").unwrap_or_default(),
                price: s("price"),
                price_type: s("adPriceType"),
                state: s("state"),
                category: s("category"),
                created: s("creationDate"),
                activated: s("activationDate"),
                ends: s("endDate"),
                buy_now: a["buyNowEligible"].as_bool(),
                views: a["viewCount"].as_i64(),
                watchers: a["watchCount"].as_i64(),
                replies: a["replies"].as_i64(),
                url: s("seoUrl"),
            });
        }
        let last = j["paging"]["last"].as_u64().unwrap_or(1);
        if ads.is_empty() || page_num as u64 >= last {
            break;
        }
    }
    Ok(out)
}

/// CSRF token for account actions, read from the profile JSON (works on any kleinanzeigen.de page).
pub async fn csrf_token(page: &Page) -> Result<String> {
    browser::ensure_on_site(page).await?;
    let v = eval_value(
        page,
        "(async () => { try { const r = await fetch('/m-mein-profil.json', {credentials:'include'}); return (await r.json()).csrfToken || null; } catch { return null; } })()",
    )
    .await?;
    if let Some(t) = v.as_str() {
        return Ok(t.to_string());
    }
    let t = kamcp(page, "csrfToken()").await?;
    t.as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("CSRF-Token nicht gefunden"))
}

pub async fn delete_ad(page: &Page, ad_id: u64) -> Result<String> {
    require_login(page).await?;
    goto(page, MY_ADS_URL).await?;
    wait_until(
        page,
        "document.readyState === 'complete'",
        Duration::from_secs(15),
    )
    .await?;
    let mut token = Value::Null;
    for _ in 0..20 {
        token = kamcp(page, "csrfToken()").await?;
        if token.is_string() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let token = token
        .as_str()
        .ok_or_else(|| anyhow!("CSRF-Token nicht gefunden"))?
        .to_string();
    let r = eval_value(
        page,
        &format!(
            "(async () => {{ const r = await fetch('/m-anzeigen-loeschen.json?ids={ad_id}', {{method:'POST', credentials:'include', headers:{{'x-csrf-token': {}}}}}); return {{status: r.status}}; }})()",
            q(&token)
        ),
    )
    .await?;
    match r["status"].as_u64() {
        Some(200) => Ok(format!("Anzeige {ad_id} gelöscht.")),
        Some(404) => Ok(format!(
            "Anzeige {ad_id} nicht gefunden (evtl. schon gelöscht)."
        )),
        other => bail!("Löschen fehlgeschlagen, HTTP-Status {other:?}"),
    }
}

#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct FormReport {
    pub dry_run: bool,
    pub submitted: bool,
    pub ad_id: Option<String>,
    pub ad_url: Option<String>,
    /// Snapshot of the filled form as Kleinanzeigen sees it.
    pub form: Value,
    pub warnings: Vec<String>,
    /// Kleinanzeigen's price comparison for this ad, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_check: Option<Value>,
    pub next_step: Option<String>,
}

async fn select_price_type(
    page: &Page,
    ptype: PriceType,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let current: String = eval(
        page,
        "document.querySelector('input[name=\"priceType\"]')?.value || ''",
    )
    .await?;
    let want = match ptype {
        PriceType::Fixed => "FIXED",
        PriceType::Negotiable => "NEGOTIABLE",
        PriceType::GiveAway => "GIVE_AWAY",
    };
    if current == want {
        return Ok(());
    }
    let r = kamcp(
        page,
        &format!("selectCombo('ad-price-type', {})", q(ptype.label())),
    )
    .await?;
    if !r["ok"].as_bool().unwrap_or(false) {
        warnings.push(format!(
            "Preistyp konnte nicht gesetzt werden: {}",
            r["error"]
        ));
    }
    Ok(())
}

async fn choose_category(page: &Page, want: &[String], warnings: &mut Vec<String>) -> Result<()> {
    kamcp(page, "waitForSuggestions(10000)").await?;
    let want_js = serde_json::to_string(want)?;
    let picked = kamcp(page, &format!("pickSuggestion({want_js})")).await?;
    if picked.is_object() {
        tokio::time::sleep(Duration::from_millis(1200)).await;
        return Ok(());
    }
    if want.is_empty() {
        bail!("Kleinanzeigen hat keine Kategorie vorgeschlagen – bitte `category` angeben.");
    }
    let r = kamcp(page, &format!("pickViaDialog({want_js})")).await?;
    if !r["ok"].as_bool().unwrap_or(false) {
        let available = r.get("available").cloned().unwrap_or(Value::Null);
        bail!(
            "Kategorie konnte nicht gewählt werden: {}. Gewählter Pfad: {}. Mögliche Werte an dieser Stelle: {}. \
             Vorschläge von Kleinanzeigen: {}",
            r["error"],
            r["path"],
            available,
            kamcp(page, "suggestions()").await.unwrap_or(Value::Null)
        );
    }
    if let Some(path) = r["path"].as_array()
        && path.len() > want.len()
    {
        warnings.push(format!("Kategorie automatisch ergänzt zu {}", r["path"]));
    }
    tokio::time::sleep(Duration::from_millis(1200)).await;
    Ok(())
}

async fn set_condition(page: &Page, c: &str, warnings: &mut Vec<String>) -> Result<()> {
    match condition_value(c) {
        Some(v) => {
            let r = kamcp(page, &format!("setCondition({})", q(v))).await?;
            if !r["ok"].as_bool().unwrap_or(false) {
                warnings.push(format!("Zustand: {}", r["error"]));
            }
        }
        None => warnings.push(format!(
            "Unbekannter Zustand \"{c}\" – erlaubt: Neu, Sehr Gut, Gut, In Ordnung"
        )),
    }
    Ok(())
}

fn field_matches(f: &Value, key: &str) -> bool {
    let k = key.to_lowercase();
    f["key"]
        .as_str()
        .is_some_and(|id| id.to_lowercase() == k || id.to_lowercase().ends_with(&format!(".{k}")))
        || f["label"].as_str().is_some_and(|l| l.to_lowercase() == k)
}

async fn fill_attributes(
    page: &Page,
    attributes: &std::collections::BTreeMap<String, String>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let fields = kamcp(page, "attributeFields()").await?;
    let fields = fields.as_array().cloned().unwrap_or_default();
    for (key, value) in attributes {
        let k = key.to_lowercase();
        let field = fields.iter().find(|f| field_matches(f, key));
        let Some(field) = field else {
            if k == "zustand" || k == "condition" {
                continue; // handled separately
            }
            warnings.push(format!(
                "Merkmal \"{key}\" gibt es in dieser Kategorie nicht. Vorhanden: {}",
                fields
                    .iter()
                    .filter_map(|f| f["label"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            continue;
        };
        let id = field["key"].as_str().unwrap_or_default();
        let r = kamcp(page, &format!("selectCombo({}, {})", q(id), q(value))).await?;
        if !r["ok"].as_bool().unwrap_or(false) {
            warnings.push(format!(
                "{key}: {} – mögliche Werte: {}",
                r["error"], r["available"]
            ));
        }
    }
    // Report required attributes that are still empty, with their options.
    let fields = kamcp(page, "attributeFields()").await?;
    for f in fields.as_array().into_iter().flatten() {
        if f["required"].as_bool().unwrap_or(false)
            && f["value"].as_str().unwrap_or_default().is_empty()
        {
            let id = f["key"].as_str().unwrap_or_default();
            let opts = kamcp(page, &format!("comboOptions({})", q(id)))
                .await
                .unwrap_or(Value::Null);
            warnings.push(format!(
                "Pflichtfeld \"{}\" ist leer. Über attributes setzen, mögliche Werte: {}",
                f["label"].as_str().unwrap_or(id),
                opts
            ));
        } else if !f["required"].as_bool().unwrap_or(false)
            && !f["value"].as_str().unwrap_or_default().is_empty()
            && !attributes.keys().any(|k| field_matches(f, k))
        {
            // Kleinanzeigen guesses some attributes from the title (e.g. "Braun" -> colour brown).
            warnings.push(format!(
                "Hinweis: Kleinanzeigen hat \"{} = {}\" selbst eingetragen – bitte prüfen, ggf. über attributes korrigieren.",
                f["label"].as_str().unwrap_or_default(),
                f["display"].as_str().unwrap_or_default()
            ));
        }
    }
    Ok(())
}

async fn upload_images(
    page: &Page,
    images: &[std::path::PathBuf],
    warnings: &mut Vec<String>,
) -> Result<()> {
    browser::inject(page).await?;
    if !wait_until(
        page,
        "window.__kamcp.uploaderReady()",
        Duration::from_secs(15),
    )
    .await?
    {
        warnings.push("Bild-Upload war nach 15 s noch nicht bereit".into());
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let n = images.len();
    let target = |k: usize| format!("window.__kamcp.imageCount() >= {k}");

    browser::upload_files(page, "input[type=file]", images).await?;
    if wait_until(page, &target(n), Duration::from_secs(20 + 3 * n as u64)).await? {
        return Ok(());
    }

    // Fallback: pass each photo's bytes into the page and add it like a drop would.
    tracing::info!("file input upload not picked up, using fallback");
    for (i, img) in images.iter().enumerate() {
        let before: u64 = eval(page, "window.__kamcp.imageCount()").await.unwrap_or(0);
        if before as usize >= n {
            break;
        }
        let bytes =
            std::fs::read(img).with_context(|| format!("{} nicht lesbar", img.display()))?;
        let name = img
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("bild{i}.jpg"));
        let mime = match img
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .as_deref()
        {
            Some("png") => "image/png",
            Some("gif") => "image/gif",
            Some("heic") | Some("heif") => "image/heic",
            _ => "image/jpeg",
        };
        let b64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes);
        let _ = eval_value(
            page,
            &format!(
                "window.__kamcp.addFileFromBase64({}, {}, {})",
                q(&name),
                q(mime),
                q(&b64)
            ),
        )
        .await?;
        wait_until(page, &target(before as usize + 1), Duration::from_secs(30)).await?;
    }
    if !wait_until(page, &target(n), Duration::from_secs(10)).await? {
        let info = kamcp(page, "uploadInfo()").await.unwrap_or(Value::Null);
        warnings.push(format!(
            "{n} Bilder übergeben, im Formular erkannt: {}. Diagnose: {info}",
            info["thumbnails"]
        ));
    }
    Ok(())
}

/// Fills the "Anzeige aufgeben" form. With `dry_run` the form stays open in Chrome for review.
pub async fn publish(page: &Page, ad: &AdDraft, dry_run: bool) -> Result<FormReport> {
    ad.validate().map_err(|e| anyhow!(e))?;
    require_login(page).await?;
    let mut warnings = Vec::new();

    goto(page, POST_AD_URL).await?;
    if !wait_until(
        page,
        // The form is server-rendered first; wait until the page has activated it.
        "(() => { const t = document.getElementById('ad-title'); return t && !t.closest('astro-island[ssr]'); })()",
        Duration::from_secs(20),
    )
    .await?
    {
        bail!(
            "Formular nicht geladen (aktuelle Seite: {})",
            current_url(page).await
        );
    }
    let _ = page.bring_to_front().await;

    if ad.wanted {
        kamcp(page, "clickRadio('ad-type-WANTED')").await?;
    }
    set_text(page, "#ad-title", &ad.title).await?;
    choose_category(page, &ad.category, &mut warnings).await?;

    set_text(page, "#ad-description", &ad.description).await?;
    fill_attributes(page, &ad.attributes, &mut warnings).await?;

    let condition = ad.condition.clone().or_else(|| {
        ad.attributes
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("zustand") || k.eq_ignore_ascii_case("condition"))
            .map(|(_, v)| v.clone())
    });
    if let Some(c) = condition {
        set_condition(page, &c, &mut warnings).await?;
    }

    if let Some(ship) = ad.shipping {
        let id = if ship {
            "ad-shipping-enabled-yes"
        } else {
            "ad-shipping-enabled-no"
        };
        if !kamcp(page, &format!("clickRadio('{id}')"))
            .await?
            .as_bool()
            .unwrap_or(false)
        {
            warnings.push("Versand-Auswahl gibt es in dieser Kategorie nicht".into());
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
    }

    browser::inject(page).await?;
    if let Some(zip) = &ad.zip_code {
        let before: String = eval(page, "window.__kamcp.locationId()")
            .await
            .unwrap_or_default();
        set_text(page, "#ad-zip-code", zip).await?;
        let changed = wait_until(
            page,
            &format!(
                "window.__kamcp.locationId() && window.__kamcp.locationId() !== {}",
                q(&before)
            ),
            Duration::from_secs(8),
        )
        .await?;
        if !changed && before.is_empty() {
            warnings.push(format!("Zu PLZ {zip} wurde kein Ort gefunden"));
        }
    }
    let zip_now: String = eval(page, "document.getElementById('ad-zip-code')?.value || ''")
        .await
        .unwrap_or_default();
    if zip_now.trim().is_empty() {
        warnings.push(
            "Pflichtfeld \"PLZ\" ist leer. Mit zip_code (bzw. PLZ: in der Anzeige.txt) angeben."
                .into(),
        );
    }

    select_price_type(page, ad.price_type, &mut warnings).await?;
    let mut price_check = None;
    if let Some(mut p) = ad.price
        && ad.price_type != PriceType::GiveAway
    {
        if let Some((check, new_price)) =
            check_price(page, p, ad.raise_low_price, &mut warnings).await
        {
            p = new_price;
            price_check = Some(check);
        }
        set_text(page, "#ad-price-amount", &p.to_string()).await?;
    }
    tokio::time::sleep(Duration::from_millis(800)).await;

    if let Some(bn) = ad.buy_now {
        let id = if bn {
            "ad-buy-now-true"
        } else {
            "ad-buy-now-false"
        };
        if !kamcp(page, &format!("clickRadio('{id}')"))
            .await?
            .as_bool()
            .unwrap_or(false)
            && bn
        {
            warnings.push(
                "\"Direkt kaufen\" ist für diese Anzeige nicht verfügbar (meist nur mit Versand)"
                    .into(),
            );
        }
    }
    if !ad.images.is_empty() {
        upload_images(page, &ad.images, &mut warnings).await?;
    }
    let unchecked = kamcp(page, "uncheckPaidFeatures()").await?;
    if unchecked.as_u64().unwrap_or(0) > 0 {
        warnings.push(
            "Kostenpflichtige Zusatzoptionen waren vorausgewählt und wurden abgewählt".into(),
        );
    }

    let form = kamcp(page, "formState()").await?;
    if form["categoryId"].as_str().unwrap_or_default().is_empty() {
        warnings.push("Keine Kategorie gesetzt".into());
    }
    if dry_run {
        return Ok(FormReport {
            dry_run: true,
            form,
            warnings,
            price_check,
            next_step: Some(
                "Formular ist im Browser-Fenster ausgefüllt, aber NICHT abgeschickt. Prüfen und dann \
                 publish_ad mit dry_run=false aufrufen (oder im Fenster selbst auf \"Anzeige aufgeben\" klicken)."
                    .into(),
            ),
            ..Default::default()
        });
    }
    if warnings
        .iter()
        .any(|w| w.starts_with("Pflichtfeld") || w == "Keine Kategorie gesetzt")
    {
        return Ok(FormReport {
            dry_run: false,
            form,
            warnings,
            next_step: Some("Nicht abgeschickt, weil Pflichtangaben fehlen.".into()),
            ..Default::default()
        });
    }
    let mut report = submit_and_wait(page, &["Anzeige aufgeben"], form, warnings).await?;
    report.price_check = price_check;
    check_visible(page, &mut report).await;
    Ok(report)
}

/// After a new ad was accepted, tells whether it already shows up under "Meine Anzeigen".
async fn check_visible(page: &Page, report: &mut FormReport) {
    let Some(id) = report.ad_id.clone() else {
        return;
    };
    // Kleinanzeigen often holds new ads back for review; tell the user instead of looking lost.
    tokio::time::sleep(Duration::from_secs(3)).await;
    match list_my_ads(page).await {
        Ok(ads) if ads.iter().any(|a| id_matches(&a.id, &id)) => {
            report.next_step = Some("Anzeige ist unter \"Meine Anzeigen\" sichtbar.".into());
        }
        Ok(_) => {
            report.next_step = Some(
                "Von Kleinanzeigen angenommen, aber noch nicht unter \"Meine Anzeigen\" sichtbar – \
                 vermutlich in Prüfung. Später mit list_my_ads nachsehen."
                    .into(),
            );
        }
        Err(e) => report
            .warnings
            .push(format!("Sichtbarkeit nicht geprüft: {e}")),
    }
}

/// Submits whatever is currently in the ad form in the browser window (new ad or edit),
/// e.g. after the user changed something by hand.
pub async fn submit_open_form(page: &Page) -> Result<FormReport> {
    let url = current_url(page).await;
    let editing = url.contains("anzeige-bearbeiten");
    if !editing && !url.contains("anzeige-aufgeben-schritt2") {
        bail!("Im Browser-Fenster ist kein Anzeigen-Formular offen (aktuelle Seite: {url})");
    }
    browser::inject(page).await?;
    kamcp(page, "uncheckPaidFeatures()").await?;
    let form = kamcp(page, "formState()").await?;
    let buttons: &[&str] = if editing {
        &["Anzeige speichern", "Änderungen speichern"]
    } else {
        &["Anzeige aufgeben"]
    };
    let mut report = submit_and_wait(page, buttons, form, Vec::new()).await?;
    if !editing {
        check_visible(page, &mut report).await;
    }
    Ok(report)
}

fn id_matches(v: &Value, id: &str) -> bool {
    match v {
        Value::String(s) => s == id,
        Value::Number(n) => n.to_string() == id,
        _ => false,
    }
}

/// Asks Kleinanzeigen's price comparison about `price`. Returns the report entry and the price to use
/// (raised to the lower end of the typical range if `raise_low` is set and the price is below it).
async fn check_price(
    page: &Page,
    price: u32,
    raise_low: bool,
    warnings: &mut Vec<String>,
) -> Option<(Value, u32)> {
    let r = match kamcp(page, "priceRecommendation()").await {
        Ok(r) => r,
        Err(e) => {
            warnings.push(format!("Preisvergleich nicht abrufbar: {e}"));
            return None;
        }
    };
    if !r["ok"].as_bool().unwrap_or(false) {
        return None;
    }
    let num = |k: &str| r[k].as_f64().map(|v| v.round() as u32);
    let (Some(recommended), Some(min), Some(max)) =
        (num("recommended"), num("typicalMin"), num("typicalMax"))
    else {
        return None;
    };
    let range = num("lowest").zip(num("highest"));
    let label = price_label(price, recommended, (min, max), range);
    let mut new_price = price;
    if raise_low && price < min {
        new_price = min;
        warnings.push(format!(
            "Preis von {price} € auf {min} € angehoben – Kleinanzeigen stuft {price} € als \"{label}\" ein \
             (typisch {min}–{max} €)."
        ));
    }
    let check = serde_json::json!({
        "requested_price": price,
        "label": label,
        "price": new_price,
        "label_after": price_label(new_price, recommended, (min, max), range),
        "recommended": recommended,
        "typical_range": [min, max],
        "comparable_ads": r["comparableAds"],
    });
    Some((check, new_price))
}

async fn submit_and_wait(
    page: &Page,
    button_texts: &[&str],
    mut form: Value,
    mut warnings: Vec<String>,
) -> Result<FormReport> {
    let before = current_url(page).await;
    let texts = serde_json::to_string(button_texts)?;
    let clicked: bool = eval(
        page,
        &format!("(() => {{ const b = window.__kamcp.submitButton({texts}); if (!b) return false; b.scrollIntoView({{block:'center'}}); b.click(); return true; }})()"),
    )
    .await?;
    if !clicked {
        bail!("Absende-Button {button_texts:?} nicht gefunden");
    }
    // Wait for the confirmation page; give the user time for a captcha or extra step in the window.
    let started = tokio::time::Instant::now();
    let end = started + Duration::from_secs(180);
    loop {
        tokio::time::sleep(Duration::from_millis(1000)).await;
        let url = current_url(page).await;
        if let Some(id) = url
            .split("adId=")
            .nth(1)
            .filter(|_| url.contains("bestaetigung"))
        {
            let id = id.split('&').next().unwrap_or(id).to_string();
            form["url"] = Value::String(url.clone());
            return Ok(FormReport {
                submitted: true,
                ad_url: Some(format!("{BASE_URL}/s-anzeige/{id}")),
                ad_id: Some(id),
                form,
                warnings,
                ..Default::default()
            });
        }
        // Edit forms go back to "Meine Anzeigen" after saving.
        if url != before && url.contains("meine-anzeigen") {
            form["url"] = Value::String(url.clone());
            return Ok(FormReport {
                submitted: true,
                form,
                warnings,
                ad_url: Some(url),
                ..Default::default()
            });
        }
        // After saving an edit Kleinanzeigen offers paid "Hochschieben"; always take the free way out.
        if url == before
            && let Ok(v) = kamcp(page, "declineUpsell()").await
            && let Some(t) = v.as_str()
        {
            warnings.push(format!("Kostenpflichtiges Angebot übersprungen (\"{t}\")."));
            continue;
        }
        if url == before && started.elapsed() > Duration::from_secs(4) {
            let errors = kamcp(page, "errors()").await.unwrap_or(Value::Null);
            if errors.as_array().is_some_and(|a| !a.is_empty()) {
                warnings.push(format!("Kleinanzeigen meldet: {errors}"));
                return Ok(FormReport {
                    submitted: false,
                    form: kamcp(page, "formState()").await.unwrap_or(form),
                    warnings,
                    next_step: Some(
                        "Nicht gespeichert – Fehler im Formular korrigieren (siehe warnings)."
                            .into(),
                    ),
                    ..Default::default()
                });
            }
        }
        if tokio::time::Instant::now() >= end {
            return Ok(FormReport {
                submitted: false,
                form,
                warnings,
                next_step: Some(format!(
                    "Keine Bestätigung nach 3 Minuten. Aktuelle Seite: {url}. Evtl. ist im Browser-Fenster ein \
                     Zwischenschritt (z. B. Captcha) offen – dort abschließen und mit list_my_ads prüfen."
                )),
                ..Default::default()
            });
        }
    }
}

/// Changes to an existing ad. Fields left empty stay as they are.
#[derive(Debug, Default, Clone)]
pub struct AdEdit {
    pub title: Option<String>,
    pub description: Option<String>,
    pub price: Option<u32>,
    pub price_type: Option<PriceType>,
    /// Replaces all photos of the ad.
    pub images: Option<Vec<std::path::PathBuf>>,
    /// Category attributes to set, by label or field id (e.g. "Farbe" -> "Schwarz").
    pub attributes: std::collections::BTreeMap<String, String>,
    pub condition: Option<String>,
}

/// Edits an existing ad via Kleinanzeigen's edit form.
pub async fn update_ad(
    page: &Page,
    ad_id: u64,
    edit: &AdEdit,
    dry_run: bool,
) -> Result<FormReport> {
    if let Some(t) = &edit.title
        && t.chars().count() > 65
    {
        bail!("Titel ist länger als 65 Zeichen");
    }
    if let Some(d) = &edit.description
        && d.chars().count() > 4000
    {
        bail!("Beschreibung ist länger als 4000 Zeichen");
    }
    if let Some(imgs) = &edit.images {
        if imgs.is_empty() || imgs.len() > 20 {
            bail!("images: 1 bis 20 Fotos angeben");
        }
        if let Some(missing) = imgs.iter().find(|p| !p.is_file()) {
            bail!("Foto nicht gefunden: {}", missing.display());
        }
    }
    require_login(page).await?;
    goto(
        page,
        &format!("{BASE_URL}/p-anzeige-bearbeiten.html?adId={ad_id}"),
    )
    .await?;
    if !wait_until(
        page,
        "(() => { const t = document.getElementById('ad-price-amount') || document.getElementById('ad-title'); return t && !t.closest('astro-island[ssr]'); })()",
        Duration::from_secs(20),
    )
    .await?
    {
        bail!(
            "Bearbeiten-Formular für {ad_id} nicht geladen (aktuelle Seite: {}). Anzeigen in Prüfung lassen sich nicht bearbeiten.",
            current_url(page).await
        );
    }
    let _ = page.bring_to_front().await;
    let mut warnings = Vec::new();
    if let Some(t) = &edit.title {
        set_text(page, "#ad-title", t).await?;
    }
    if let Some(d) = &edit.description {
        set_text(page, "#ad-description", d).await?;
    }
    if !edit.attributes.is_empty() {
        fill_attributes(page, &edit.attributes, &mut warnings).await?;
        // Only report on what was asked for when editing.
        warnings.retain(|w| !w.starts_with("Hinweis: Kleinanzeigen hat"));
    }
    if let Some(c) = &edit.condition {
        set_condition(page, c, &mut warnings).await?;
    }
    if let Some(pt) = edit.price_type {
        select_price_type(page, pt, &mut warnings).await?;
    }
    if let Some(p) = edit.price {
        set_text(page, "#ad-price-amount", &p.to_string()).await?;
    }
    if let Some(imgs) = &edit.images {
        let removed = kamcp(page, "removeAllImages()").await?;
        if removed["left"].as_u64().unwrap_or(0) > 0 {
            warnings.push(format!("Nicht alle alten Fotos entfernt: {removed}"));
        }
        upload_images(page, imgs, &mut warnings).await?;
    }
    tokio::time::sleep(Duration::from_millis(600)).await;
    kamcp(page, "uncheckPaidFeatures()").await?;
    let form = kamcp(page, "formState()").await?;
    if dry_run {
        return Ok(FormReport {
            dry_run: true,
            form,
            warnings,
            next_step: Some("Änderung im Browser-Fenster eingetragen, aber nicht gespeichert. Mit dry_run=false speichern (oder submit_open_form).".into()),
            ..Default::default()
        });
    }
    submit_and_wait(
        page,
        &["Anzeige speichern", "Änderungen speichern"],
        form,
        warnings,
    )
    .await
}

/// Changes price (and optionally price type) of an existing ad via the edit form.
pub async fn update_price(
    page: &Page,
    ad_id: u64,
    price: Option<u32>,
    price_type: Option<PriceType>,
    dry_run: bool,
) -> Result<FormReport> {
    let edit = AdEdit {
        price,
        price_type,
        ..Default::default()
    };
    update_ad(page, ad_id, &edit, dry_run).await
}

/// Collects a short JSON overview for the status tool.
pub async fn status_json(
    page: &Page,
    profile: &std::path::Path,
    browser: Option<std::path::PathBuf>,
) -> Result<Value> {
    let s = status(page)
        .await
        .context("Status konnte nicht ermittelt werden")?;
    Ok(json!({
        "logged_in": s.logged_in,
        "name": s.name,
        "user_id": s.user_id,
        "browser": browser.map(|b| b.display().to_string()),
        "browser_profile": profile.display().to_string(),
    }))
}

/// Saves one of the user's ads into `dir` as Anzeige.txt plus photos, so it can be
/// re-published later with publish_ad_from_folder.
pub async fn export_ad(
    page: &Page,
    http: &reqwest::Client,
    ad_id: u64,
    dir: &std::path::Path,
) -> Result<Value> {
    require_login(page).await?;
    goto(
        page,
        &format!("{BASE_URL}/p-anzeige-bearbeiten.html?adId={ad_id}"),
    )
    .await?;
    if !wait_until(
        page,
        "(() => { const t = document.getElementById('ad-title'); return t && t.value && !t.closest('astro-island[ssr]'); })()",
        Duration::from_secs(20),
    )
    .await?
    {
        bail!(
            "Bearbeiten-Formular für {ad_id} nicht geladen (aktuelle Seite: {})",
            current_url(page).await
        );
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    let f = kamcp(page, "exportForm()").await?;
    let category_id = f["categoryId"].as_str().unwrap_or_default().to_string();
    let category: Vec<String> = if category_id.is_empty() {
        vec![]
    } else {
        kamcp(page, &format!("categoryPath({})", q(&category_id)))
            .await
            .ok()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    };
    let price_type = match f["priceType"].as_str() {
        Some("FIXED") => PriceType::Fixed,
        Some("GIVE_AWAY") => PriceType::GiveAway,
        _ => PriceType::Negotiable,
    };
    let mut ad = AdDraft {
        title: f["title"].as_str().unwrap_or_default().to_string(),
        description: f["description"].as_str().unwrap_or_default().to_string(),
        price: f["price"]
            .as_str()
            .and_then(|p| p.trim().replace(',', ".").parse::<f64>().ok())
            .map(|p| p.round() as u32),
        price_type,
        category,
        condition: f["condition"].as_str().map(str::to_string),
        shipping: f["shipping"].as_bool(),
        buy_now: f["buyNow"].as_str().map(|v| v == "true"),
        ..Default::default()
    };
    for a in f["attributes"].as_array().into_iter().flatten() {
        if let (Some(l), Some(v)) = (a["label"].as_str(), a["value"].as_str())
            && !l.is_empty()
            && !v.is_empty()
        {
            ad.attributes.insert(l.to_string(), v.to_string());
        }
    }
    if ad.title.is_empty() {
        bail!("Anzeige {ad_id}: Titel konnte nicht gelesen werden");
    }

    std::fs::create_dir_all(dir).with_context(|| format!("{} nicht anlegbar", dir.display()))?;
    let mut saved = Vec::new();
    let mut warnings = Vec::new();
    for (i, base) in f["images"].as_array().into_iter().flatten().enumerate() {
        let Some(base) = base.as_str() else { continue };
        let url = format!("{base}?rule=$_57.JPG");
        let name = format!("foto_{:02}.jpg", i + 1);
        match http.get(&url).send().await {
            Ok(r) if r.status().is_success() => {
                let bytes = r.bytes().await?;
                std::fs::write(dir.join(&name), &bytes)?;
                saved.push(name);
            }
            Ok(r) => warnings.push(format!("Foto {} nicht geladen: HTTP {}", i + 1, r.status())),
            Err(e) => warnings.push(format!("Foto {} nicht geladen: {e}", i + 1)),
        }
    }
    std::fs::write(dir.join("Anzeige.txt"), crate::folder::render_ad_text(&ad))?;
    if ad.category.is_empty() {
        warnings.push(format!("Kategorie {category_id} nicht in Namen übersetzbar – KATEGORIE in der Anzeige.txt ergänzen"));
    }
    Ok(json!({
        "ad_id": ad_id,
        "folder": dir.display().to_string(),
        "ad": ad,
        "photos": saved,
        "warnings": warnings,
    }))
}
