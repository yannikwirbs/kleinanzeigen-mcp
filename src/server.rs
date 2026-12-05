use crate::account;
use crate::ad::{AdDraft, PriceType};
use crate::browser::{self, BrowserManager, BrowserSettings};
use crate::folder;
use crate::http::{self, Fetched};
use crate::listing::{listing_url, parse_listing};
use crate::manage::{self, AdState, ReduceRule};
use crate::messages;
use crate::search::{self, SearchQuery, Sort, build_search_url, parse_search_page, price_stats};
use anyhow::{Result, anyhow};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct KleinanzeigenServer {
    http: reqwest::Client,
    browser: Arc<BrowserManager>,
    /// Only one tool may drive the browser tab at a time.
    browser_lock: Arc<Mutex<()>>,
    tool_router: ToolRouter<Self>,
}

fn to_json<T: Serialize>(v: &T) -> Result<String, String> {
    serde_json::to_string_pretty(v).map_err(|e| e.to_string())
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

// ---------- tool arguments ----------

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Search terms, e.g. "Peugeot Pfeffermühle".
    pub query: String,
    /// City or postcode to search around, e.g. "Dresden" or "01309".
    #[serde(default)]
    pub location: Option<String>,
    /// Radius in km around `location` (e.g. 5, 10, 20, 50, 100, 200).
    #[serde(default)]
    pub radius_km: Option<u32>,
    /// Kleinanzeigen category id, e.g. 80 = Haus & Garten, 161 = Elektronik, 153 = Mode & Beauty.
    #[serde(default)]
    pub category_id: Option<u32>,
    #[serde(default)]
    pub min_price: Option<u32>,
    #[serde(default)]
    pub max_price: Option<u32>,
    /// "newest" (default) or "price_asc".
    #[serde(default)]
    pub sort: Sort,
    /// Result page, 25 results each. Default 1.
    #[serde(default)]
    pub page: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PriceCheckArgs {
    /// What to compare, e.g. "Manfrotto Compact Light Stativ".
    pub query: String,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub radius_km: Option<u32>,
    #[serde(default)]
    pub category_id: Option<u32>,
    /// Ignore listings below this price (filters out accessories and "Suche"-ads).
    #[serde(default)]
    pub min_price: Option<u32>,
    #[serde(default)]
    pub max_price: Option<u32>,
    /// Result pages to analyse (1-5, default 2 = up to 50 listings).
    #[serde(default)]
    pub pages: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetAdArgs {
    /// Ad id (e.g. "3589341275") or the ad's URL.
    pub id_or_url: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LoginArgs {
    /// How long to wait for the user to finish signing in before returning (default 20 s, max 50 s).
    #[serde(default)]
    pub wait_seconds: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PublishArgs {
    #[serde(flatten)]
    pub ad: AdDraft,
    /// true (default): only fill the form and leave it open in Chrome for review.
    /// false: submit the ad.
    #[serde(default = "default_true")]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FolderArgs {
    /// Absolute path of a folder containing Anzeige.txt and the photos.
    pub folder: PathBuf,
    /// Overrides the condition (Neu / Sehr Gut / Gut / In Ordnung).
    #[serde(default)]
    pub condition: Option<String>,
    /// Overrides the category path from the file, e.g. ["Haus & Garten", "Küche & Esszimmer"].
    #[serde(default)]
    pub category: Option<Vec<String>>,
    /// Extra category attributes, e.g. {"Farbe": "Schwarz"}.
    #[serde(default)]
    pub attributes: Option<std::collections::BTreeMap<String, String>>,
    /// Postcode, if the account has no address or the item is elsewhere (overrides PLZ: in the file).
    #[serde(default)]
    pub zip_code: Option<String>,
    /// true: raise a price that Kleinanzeigen rates below the typical range to its lower end.
    #[serde(default)]
    pub raise_low_price: bool,
    /// Overrides the price from the file (whole euros).
    #[serde(default)]
    pub price: Option<u32>,
    /// Overrides the price type from the file.
    #[serde(default)]
    pub price_type: Option<PriceType>,
    /// true (default): fill the form but don't submit. false: submit.
    #[serde(default = "default_true")]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadFolderArgs {
    /// Absolute path of a folder containing Anzeige.txt and the photos.
    pub folder: PathBuf,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdatePriceArgs {
    /// Id of one of your own ads (see list_my_ads).
    pub ad_id: u64,
    /// New price in whole euros.
    #[serde(default)]
    pub price: Option<u32>,
    /// Optionally change the price type as well.
    #[serde(default)]
    pub price_type: Option<PriceType>,
    /// true: fill in but don't save. Default false.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DeleteArgs {
    /// Id of one of your own ads (see list_my_ads).
    pub ad_id: u64,
    /// Must be true. Deleting cannot be undone – ask the user first.
    pub confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateAdArgs {
    /// Id of one of your own ads (see list_my_ads).
    pub ad_id: u64,
    /// New title (max. 65 characters).
    #[serde(default)]
    pub title: Option<String>,
    /// New description (max. 4000 characters).
    #[serde(default)]
    pub description: Option<String>,
    /// New price in whole euros.
    #[serde(default)]
    pub price: Option<u32>,
    #[serde(default)]
    pub price_type: Option<PriceType>,
    /// Replaces ALL photos with these files (absolute paths, max. 20).
    #[serde(default)]
    pub images: Option<Vec<PathBuf>>,
    /// Category attributes by label or field id, e.g. {"Farbe": "Schwarz"}.
    #[serde(default)]
    pub attributes: std::collections::BTreeMap<String, String>,
    /// Condition: "Neu", "Sehr Gut", "Gut" or "In Ordnung".
    #[serde(default)]
    pub condition: Option<String>,
    /// true (default): fill in the edit form but don't save. false: save.
    #[serde(default = "default_true")]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetStateArgs {
    /// Id of one of your own ads (see list_my_ads).
    pub ad_id: u64,
    /// reserved = "Reserviert" (paused, hidden from search), active = back online, extend = extend runtime.
    pub state: AdState,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReduceArgs {
    /// Only ads unchanged for at least this many days (since publishing or the last reduction). Default 7.
    #[serde(default)]
    pub min_age_days: Option<i64>,
    /// Lower by this many percent. Default 20.
    #[serde(default)]
    pub percent: Option<u32>,
    /// Never go below this price in euros. Default 1.
    #[serde(default)]
    pub min_price: Option<u32>,
    /// true (default): only show the plan. false: change the prices.
    #[serde(default = "default_true")]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OverviewArgs {
    /// Folder that contains one subfolder per item (each with Anzeige.txt + photos).
    pub root: PathBuf,
    /// Also check which items are already online in the signed-in account (needs the browser). Default true.
    #[serde(default = "default_true")]
    pub check_account: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ConversationsArgs {
    /// Maximum number of conversations, newest first. Default 20.
    #[serde(default)]
    pub limit: Option<u32>,
    /// Only conversations with unread messages.
    #[serde(default)]
    pub unread_only: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ConversationArgs {
    /// Conversation id from list_conversations.
    pub conversation_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendMessageArgs {
    /// Conversation id from list_conversations.
    pub conversation_id: String,
    /// The message text.
    pub text: String,
    /// Must be true. Only send after the user approved this exact text.
    pub confirm: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportArgs {
    /// Id of one of your own ads (see list_my_ads).
    pub ad_id: u64,
    /// Folder to write Anzeige.txt and the photos into (created if missing), e.g. D:\\Verkaufen\\Alt\\Rucksack.
    pub folder: PathBuf,
}

fn default_true() -> bool {
    true
}

// ---------- server ----------

#[tool_router]
impl KleinanzeigenServer {
    pub fn new() -> Self {
        Self {
            http: http::client(),
            browser: Arc::new(BrowserManager::new(BrowserSettings::from_env())),
            browser_lock: Arc::new(Mutex::new(())),
            tool_router: Self::tool_router(),
        }
    }

    /// GET a public page; if Kleinanzeigen blocks plain HTTP, load it through Chrome instead.
    async fn fetch_public(&self, url: &str) -> Result<(String, String)> {
        match http::get(&self.http, url).await? {
            Fetched::Ok { body, final_url } => Ok((body, final_url)),
            Fetched::Blocked(status) => {
                tracing::info!("HTTP {status} for {url}, retrying through Chrome");
                let _guard =
                    tokio::time::timeout(Duration::from_secs(20), self.browser_lock.lock())
                        .await
                        .map_err(|_| {
                            anyhow!(
                                "Kleinanzeigen blockt die Anfrage und der Browser ist gerade belegt"
                            )
                        })?;
                let page = self.browser.page().await?;
                browser::ensure_on_site(&page).await?;
                let r = browser::eval_value(
                    &page,
                    &format!(
                        "(async () => {{ const r = await fetch({}, {{credentials:'include'}}); return {{status: r.status, url: r.url, body: await r.text()}}; }})()",
                        serde_json::to_string(url)?
                    ),
                )
                .await?;
                let body = r["body"].as_str().unwrap_or_default().to_string();
                if r["status"].as_u64() != Some(200) {
                    return Err(anyhow!("{url}: HTTP {} (auch über Chrome)", r["status"]));
                }
                Ok((body, r["url"].as_str().unwrap_or(url).to_string()))
            }
        }
    }

    async fn resolve_location(&self, location: &str) -> Result<(u64, String)> {
        let url = format!(
            "{}/s-ort-empfehlungen.json?query={}",
            search::BASE_URL,
            percent_encoding::utf8_percent_encode(
                location.trim(),
                percent_encoding::NON_ALPHANUMERIC
            )
        );
        let (body, _) = self.fetch_public(&url).await?;
        search::parse_location_suggestions(&body)
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("Ort \"{location}\" nicht gefunden"))
    }

    async fn run_search(&self, a: &SearchArgs) -> Result<(search::SearchPage, Option<String>)> {
        let (location_id, location_name) = match &a.location {
            Some(l) if !l.trim().is_empty() => {
                let (id, name) = self.resolve_location(l).await?;
                (Some(id), Some(name))
            }
            _ => (None, None),
        };
        let q = SearchQuery {
            query: a.query.clone(),
            category_id: a.category_id,
            location_id,
            radius_km: a.radius_km,
            min_price: a.min_price,
            max_price: a.max_price,
            sort: a.sort,
            page: a.page.unwrap_or(1).max(1),
        };
        let url = build_search_url(&q);
        let (html, final_url) = self.fetch_public(&url).await?;
        let mut page = parse_search_page(&html, &final_url);
        let removed = search::drop_results_outside_search(&mut page, q.page);
        if removed > 0 {
            tracing::debug!("dropped {removed} listings outside the search area");
        }
        Ok((page, location_name))
    }

    /// Runs `f` with the browser tab. Fails instead of hanging if the browser is busy, doesn't
    /// start, or the action takes longer than `limit`.
    async fn with_page<T, F, Fut>(&self, limit: Duration, f: F) -> Result<T>
    where
        F: FnOnce(chromiumoxide::page::Page) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let _guard = tokio::time::timeout(Duration::from_secs(20), self.browser_lock.lock())
            .await
            .map_err(|_| anyhow!("Der Browser ist gerade mit einer anderen Aktion beschäftigt. Bitte gleich nochmal versuchen."))?;
        let work = async {
            let page = self.browser.page().await?;
            f(page).await
        };
        tokio::time::timeout(limit, work).await.map_err(|_| {
            anyhow!(
                "Zeitüberschreitung nach {} Sekunden. Bitte ins Browser-Fenster schauen (Dialog, Captcha, Ladefehler?) \
                 und den Status mit account_status prüfen.",
                limit.as_secs()
            )
        })?
    }

    #[tool(
        name = "search_ads",
        description = "Search Kleinanzeigen.de listings. Returns title, price, location, date, link and badges \
                       (Versand möglich, Direkt kaufen …) for up to 25 results per page."
    )]
    async fn search_ads(&self, Parameters(a): Parameters<SearchArgs>) -> Result<String, String> {
        if a.query.trim().is_empty() {
            return Err("query darf nicht leer sein".into());
        }
        let (page, location) = self.run_search(&a).await.map_err(err)?;
        to_json(&json!({
            "url": page.url,
            "location": location,
            "total_results": page.total_results,
            "page": a.page.unwrap_or(1),
            "results": page.items,
        }))
    }

    #[tool(
        name = "price_check",
        description = "Estimate the market price of an item: searches Kleinanzeigen and returns min / quartiles / \
                       median / max of the asking prices plus the cheapest listings. Asking prices are usually \
                       above what items actually sell for."
    )]
    async fn price_check(
        &self,
        Parameters(a): Parameters<PriceCheckArgs>,
    ) -> Result<String, String> {
        let pages = a.pages.unwrap_or(2).clamp(1, 5);
        let mut items = Vec::new();
        let mut first_url = String::new();
        let mut total = None;
        let mut location = None;
        for p in 1..=pages {
            let args = SearchArgs {
                query: a.query.clone(),
                location: a.location.clone(),
                radius_km: a.radius_km,
                category_id: a.category_id,
                min_price: a.min_price,
                max_price: a.max_price,
                sort: Sort::Newest,
                page: Some(p),
            };
            let (page, loc) = self.run_search(&args).await.map_err(err)?;
            if p == 1 {
                first_url = page.url.clone();
                total = page.total_results;
                location = loc;
            }
            let n = page.items.len();
            items.extend(page.items);
            if n < 25 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        let stats = price_stats(&items);
        let mut cheapest: Vec<_> = items
            .iter()
            .filter(|i| {
                i.price
                    .as_ref()
                    .and_then(|p| p.amount)
                    .is_some_and(|v| v > 0.0)
            })
            .collect();
        cheapest.sort_by(|x, y| {
            let px = x.price.as_ref().and_then(|p| p.amount).unwrap_or(f64::MAX);
            let py = y.price.as_ref().and_then(|p| p.amount).unwrap_or(f64::MAX);
            px.partial_cmp(&py).unwrap()
        });
        let sample: Vec<_> = cheapest
            .iter()
            .take(5)
            .map(|i| json!({"title": i.title, "price": i.price.as_ref().map(|p| &p.raw), "url": i.url, "location": i.location}))
            .collect();
        to_json(&json!({
            "query": a.query,
            "search_url": first_url,
            "location": location,
            "total_results_on_site": total,
            "stats": stats,
            "cheapest": sample,
            "note": "Angebotspreise, keine Verkaufspreise. Unpassende Treffer (Zubehör, Defekte) verzerren die Werte – \
                     ggf. Suchbegriff präzisieren oder min_price setzen.",
        }))
    }

    #[tool(
        name = "get_ad",
        description = "Full details of a single Kleinanzeigen ad: description, price, shipping, attributes, seller."
    )]
    async fn get_ad(&self, Parameters(a): Parameters<GetAdArgs>) -> Result<String, String> {
        let url = listing_url(&a.id_or_url);
        let (html, final_url) = self.fetch_public(&url).await.map_err(err)?;
        let listing = parse_listing(&html, &final_url);
        if listing.title.is_empty() {
            return Err(format!(
                "Keine Anzeige unter {final_url} gefunden (gelöscht oder deaktiviert?)"
            ));
        }
        to_json(&listing)
    }

    #[tool(
        name = "login",
        description = "Opens a browser window (Chrome / Edge / Brave) on the Kleinanzeigen login page. The user signs \
                       in there by hand – never ask for or type their password. Waits up to wait_seconds (default 20) \
                       and returns the status; if not signed in yet, ask the user to finish in the window and then \
                       call account_status. The session is kept in a separate browser profile."
    )]
    async fn login(&self, Parameters(a): Parameters<LoginArgs>) -> Result<String, String> {
        let wait = Duration::from_secs(a.wait_seconds.unwrap_or(20).min(50));
        let s = self
            .with_page(wait + Duration::from_secs(90), |page| async move {
                account::login(&page, wait).await
            })
            .await
            .map_err(err)?;
        let message = if s.logged_in {
            "Angemeldet."
        } else {
            "Login-Seite ist im Browser-Fenster geöffnet. Bitte dort anmelden und danach account_status aufrufen."
        };
        to_json(
            &json!({"logged_in": s.logged_in, "name": s.name, "user_id": s.user_id, "message": message}),
        )
    }

    #[tool(
        name = "account_status",
        description = "Shows whether the browser session is signed in to Kleinanzeigen, and which browser is used."
    )]
    async fn account_status(&self) -> Result<String, String> {
        let profile = self.browser.profile_dir().to_path_buf();
        let exe = self.browser.executable();
        let v = self
            .with_page(Duration::from_secs(90), |page| async move {
                account::status_json(&page, &profile, exe).await
            })
            .await
            .map_err(err)?;
        to_json(&v)
    }

    #[tool(
        name = "list_my_ads",
        description = "Lists the signed-in user's own ads with id, price, state, views, watchers and replies."
    )]
    async fn list_my_ads(&self) -> Result<String, String> {
        let ads = self
            .with_page(Duration::from_secs(120), |page| async move {
                account::list_my_ads(&page).await
            })
            .await
            .map_err(err)?;
        to_json(&json!({"count": ads.len(), "ads": ads}))
    }

    #[tool(
        name = "publish_ad",
        description = "Creates a new ad in the signed-in account. Types the data into Kleinanzeigen's own form in the \
                       Chrome window (title, photos, category, attributes, condition, description, shipping, price, \
                       Direkt kaufen). dry_run defaults to true: the form is filled but not submitted, so the user can \
                       review it. Paid extras are always left off. Only set dry_run=false after the user agreed."
    )]
    async fn publish_ad(&self, Parameters(a): Parameters<PublishArgs>) -> Result<String, String> {
        let ad = a.ad;
        let dry = a.dry_run;
        let r = self
            .with_page(Duration::from_secs(420), |page| async move {
                account::publish(&page, &ad, dry).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "read_ad_folder",
        description = "Reads an ad prepared in a folder (Anzeige.txt + photos) and shows what would be published, \
                       without opening Kleinanzeigen."
    )]
    async fn read_ad_folder(
        &self,
        Parameters(a): Parameters<ReadFolderArgs>,
    ) -> Result<String, String> {
        let ad = folder::load_ad_folder(&a.folder).map_err(err)?;
        let validation = ad.validate().err();
        to_json(&json!({"ad": ad, "problems": validation}))
    }

    #[tool(
        name = "publish_ad_from_folder",
        description = "Publishes an ad prepared in a folder: Anzeige.txt (ÜBERSCHRIFT, BESCHREIBUNG, PREIS, KATEGORIE, \
                       ZUSTAND, VERSAND, DIREKT KAUFEN) plus up to 20 photos. dry_run defaults to true (fill only)."
    )]
    async fn publish_ad_from_folder(
        &self,
        Parameters(a): Parameters<FolderArgs>,
    ) -> Result<String, String> {
        let mut ad = folder::load_ad_folder(&a.folder).map_err(err)?;
        if let Some(c) = a.condition {
            ad.condition = Some(c);
        }
        if let Some(c) = a.category {
            ad.category = c;
        }
        if let Some(attrs) = a.attributes {
            ad.attributes.extend(attrs);
        }
        if let Some(z) = a.zip_code {
            ad.zip_code = Some(z);
        }
        ad.raise_low_price = a.raise_low_price;
        if let Some(p) = a.price {
            ad.price = Some(p);
        }
        if let Some(t) = a.price_type {
            ad.price_type = t;
        }
        let dry = a.dry_run;
        let r = self
            .with_page(Duration::from_secs(420), |page| async move {
                account::publish(&page, &ad, dry).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "update_ad_price",
        description = "Changes the price and/or price type (fixed / negotiable / give_away) of one of your own ads."
    )]
    async fn update_ad_price(
        &self,
        Parameters(a): Parameters<UpdatePriceArgs>,
    ) -> Result<String, String> {
        if a.price.is_none() && a.price_type.is_none() {
            return Err("price oder price_type angeben".into());
        }
        let r = self
            .with_page(Duration::from_secs(300), |page| async move {
                account::update_price(&page, a.ad_id, a.price, a.price_type, a.dry_run).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "export_ad",
        description = "Downloads one of your own ads into a folder: Anzeige.txt (title, description, price, category, \
                       condition, attributes, shipping) plus the photos in full size. The folder can be re-published \
                       with publish_ad_from_folder, e.g. to post an old ad fresh."
    )]
    async fn export_ad(&self, Parameters(a): Parameters<ExportArgs>) -> Result<String, String> {
        let http = self.http.clone();
        let r = self
            .with_page(Duration::from_secs(180), |page| async move {
                account::export_ad(&page, &http, a.ad_id, &a.folder).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "submit_open_form",
        description = "Submits the ad form exactly as it is in the browser window right now (new ad or edit), \
                       e.g. after the user changed something by hand. Only call after the user agreed."
    )]
    async fn submit_open_form(&self) -> Result<String, String> {
        let r = self
            .with_page(Duration::from_secs(240), |page| async move {
                account::submit_open_form(&page).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "update_ad",
        description = "Edits one of your own ads: title, description, price, price type, attributes, condition and/or photos (replaces all). \
                       dry_run defaults to true (fill the edit form only)."
    )]
    async fn update_ad(&self, Parameters(a): Parameters<UpdateAdArgs>) -> Result<String, String> {
        let edit = account::AdEdit {
            title: a.title,
            description: a.description,
            price: a.price,
            price_type: a.price_type,
            images: a.images,
            attributes: a.attributes,
            condition: a.condition,
        };
        if edit.title.is_none()
            && edit.description.is_none()
            && edit.price.is_none()
            && edit.price_type.is_none()
            && edit.images.is_none()
            && edit.attributes.is_empty()
            && edit.condition.is_none()
        {
            return Err("Nichts zu ändern: title, description, price, price_type, images, attributes oder condition angeben".into());
        }
        let (id, dry) = (a.ad_id, a.dry_run);
        let r = self
            .with_page(Duration::from_secs(400), |page| async move {
                account::update_ad(&page, id, &edit, dry).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "set_ad_state",
        description = "Marks one of your own ads as reserved (\"Reserviert\", paused), active again, or extends its runtime. \
                       To mark an item as sold, delete the ad with delete_ad."
    )]
    async fn set_ad_state(
        &self,
        Parameters(a): Parameters<SetStateArgs>,
    ) -> Result<String, String> {
        self.with_page(Duration::from_secs(90), |page| async move {
            manage::set_state(&page, a.ad_id, a.state).await
        })
        .await
        .map_err(err)
    }

    #[tool(
        name = "reduce_stale_prices",
        description = "Lowers the price of active ads that haven't sold for a while: ads unchanged for min_age_days \
                       (default 7) get percent (default 20) off, never below min_price (default 1 €). Remembers its own \
                       reductions. dry_run defaults to true (plan only)."
    )]
    async fn reduce_stale_prices(
        &self,
        Parameters(a): Parameters<ReduceArgs>,
    ) -> Result<String, String> {
        let rule = ReduceRule {
            min_age_days: a.min_age_days.unwrap_or(7),
            percent: a.percent.unwrap_or(20),
            min_price: a.min_price.unwrap_or(1),
        };
        let dry = a.dry_run;
        let r = self
            .with_page(Duration::from_secs(1800), |page| async move {
                manage::reduce_stale_prices(&page, rule, dry).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "overview_folders",
        description = "Lists all prepared ad folders below a root folder (title, price, category, photos, problems) and, \
                       if signed in, whether each item is already online in the account."
    )]
    async fn overview_folders(
        &self,
        Parameters(a): Parameters<OverviewArgs>,
    ) -> Result<String, String> {
        let mut entries = folder::overview(&a.root).map_err(err)?;
        let mut note = None;
        if a.check_account {
            let ads = self
                .with_page(Duration::from_secs(120), |page| async move {
                    account::list_my_ads(&page).await
                })
                .await;
            match ads {
                Ok(ads) => {
                    for e in &mut entries {
                        let Some(t) = &e.title else { continue };
                        e.listed = Some(
                            ads.iter()
                                .find(|ad| folder::same_title(&ad.title, t))
                                .map(|ad| json!({"id": ad.id, "price": ad.price, "state": ad.state, "views": ad.views, "watchers": ad.watchers}))
                                .unwrap_or(json!(false)),
                        );
                    }
                }
                Err(e) => note = Some(format!("Account nicht geprüft: {e:#}")),
            }
        }
        let ready = entries.iter().filter(|e| e.problems.is_none()).count();
        to_json(&json!({"folders": entries.len(), "ready": ready, "note": note, "items": entries}))
    }

    #[tool(
        name = "list_conversations",
        description = "Lists your Kleinanzeigen message conversations (newest first): item, other person, unread count, \
                       last message, and whether it looks like a sale via \"Direkt kaufen\" (possible_sale)."
    )]
    async fn list_conversations(
        &self,
        Parameters(a): Parameters<ConversationsArgs>,
    ) -> Result<String, String> {
        let limit = a.limit.unwrap_or(20);
        let r = self
            .with_page(Duration::from_secs(90), |page| async move {
                messages::list_conversations(&page, limit, a.unread_only).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "get_conversation",
        description = "Shows all messages of one conversation plus payment status (Direkt kaufen / Sicher bezahlen). \
                       Opening it may mark it as read, like on the website."
    )]
    async fn get_conversation(
        &self,
        Parameters(a): Parameters<ConversationArgs>,
    ) -> Result<String, String> {
        let r = self
            .with_page(Duration::from_secs(90), |page| async move {
                messages::get_conversation(&page, &a.conversation_id).await
            })
            .await
            .map_err(err)?;
        to_json(&r)
    }

    #[tool(
        name = "send_message",
        description = "Sends a reply in a conversation. Show the user the exact text first and only send with confirm=true \
                       after they approved it."
    )]
    async fn send_message(
        &self,
        Parameters(a): Parameters<SendMessageArgs>,
    ) -> Result<String, String> {
        if !a.confirm {
            return Err(
                "Nicht gesendet: confirm muss true sein (Text vorher vom Nutzer freigeben lassen)."
                    .into(),
            );
        }
        self.with_page(Duration::from_secs(90), |page| async move {
            messages::send_message(&page, &a.conversation_id, &a.text).await
        })
        .await
        .map_err(err)
    }

    #[tool(
        name = "delete_ad",
        description = "Permanently deletes one of your own ads. Cannot be undone – confirm with the user first and pass confirm=true."
    )]
    async fn delete_ad(&self, Parameters(a): Parameters<DeleteArgs>) -> Result<String, String> {
        if !a.confirm {
            return Err(
                "Nicht gelöscht: confirm muss true sein (vorher beim Nutzer nachfragen).".into(),
            );
        }
        self.with_page(Duration::from_secs(90), |page| async move {
            account::delete_ad(&page, a.ad_id).await
        })
        .await
        .map_err(err)
    }

    #[tool(
        name = "close_browser",
        description = "Closes the browser window used by this server. The login is kept for next time."
    )]
    async fn close_browser(&self) -> Result<String, String> {
        let _guard = self.browser_lock.lock().await;
        Ok(if self.browser.close().await {
            "Chrome geschlossen.".into()
        } else {
            "Chrome lief nicht.".into()
        })
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for KleinanzeigenServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("kleinanzeigen-mcp", env!("CARGO_PKG_VERSION")).with_title("Kleinanzeigen"))
            .with_instructions(
            "Kleinanzeigen.de (Germany's classifieds site). Public tools (no login): search_ads, get_ad, price_check. \
             Account tools run in a separate Chrome window where the user signs in once with `login`: \
             list_my_ads, publish_ad, publish_ad_from_folder, overview_folders, submit_open_form, update_ad, \
             update_ad_price, set_ad_state, reduce_stale_prices, delete_ad, list_conversations, get_conversation, \
             send_message. publish/update/reduce tools default to dry_run=true – show the user the result and only \
             submit (dry_run=false) after they agree. send_message and delete_ad need explicit confirmation. \
             Never enter passwords; \
             the user signs in themselves in the Chrome window.",
        )
    }
}
