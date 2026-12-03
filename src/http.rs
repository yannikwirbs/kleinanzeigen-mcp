//! Plain HTTP access to public pages. Falls back to the managed Chrome when Kleinanzeigen blocks
//! non-browser requests.

use anyhow::{Result, anyhow};
use std::time::Duration;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";

pub enum Fetched {
    Ok { body: String, final_url: String },
    Blocked(u16),
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .cookie_store(true)
        .timeout(Duration::from_secs(30))
        .default_headers({
            let mut h = reqwest::header::HeaderMap::new();
            h.insert("accept-language", "de-DE,de;q=0.9,en;q=0.6".parse().unwrap());
            h.insert(
                "accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,application/json;q=0.8,*/*;q=0.7".parse().unwrap(),
            );
            h
        })
        .build()
        .expect("http client")
}

pub async fn get(client: &reqwest::Client, url: &str) -> Result<Fetched> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow!("Anfrage an {url} fehlgeschlagen: {e}"))?;
    let status = resp.status();
    let final_url = resp.url().to_string();
    if matches!(status.as_u16(), 403 | 429 | 503) {
        return Ok(Fetched::Blocked(status.as_u16()));
    }
    if !status.is_success() {
        return Err(anyhow!("{url} antwortete mit HTTP {status}"));
    }
    let body = resp.text().await?;
    // Bot walls sometimes answer 200 with a challenge page.
    if body.len() < 20_000
        && (body.contains("captcha") || body.contains("Access Denied"))
        && !body.contains("data-adid")
        && !final_url.contains(".json")
    {
        return Ok(Fetched::Blocked(status.as_u16()));
    }
    Ok(Fetched::Ok { body, final_url })
}
