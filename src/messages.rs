//! Kleinanzeigen messages (Nachrichten): list conversations, read one, send a reply.
//! The calls run inside the signed-in browser page, like the website's own message box.

use crate::account::require_login;
use crate::browser::{self, eval_value};
use anyhow::{Result, anyhow, bail};
use chromiumoxide::page::Page;
use serde_json::{Value, json};

const GATEWAY: &str = "https://gateway.kleinanzeigen.de";

/// Runs `body` (JS using `uid`, `auth` and `api(path, opts)`) with a fresh access token.
async fn with_api(page: &Page, body: &str) -> Result<Value> {
    require_login(page).await?;
    browser::ensure_on_site(page).await?;
    let v = eval_value(page, &api_js(body)).await?;
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        bail!("{e}");
    }
    Ok(v)
}

fn api_js(body: &str) -> String {
    format!(
        "(async () => {{
          const prof = await fetch('/m-mein-profil.json', {{credentials:'include'}}).then(r => r.json());
          const tr = await fetch('/m-access-token.json', {{credentials:'include', headers: {{'x-csrf-token': prof.csrfToken}}}});
          const auth = tr.headers.get('authorization');
          if (!auth) return {{error: 'Kein Zugriffstoken für Nachrichten erhalten'}};
          const uid = prof.userId;
          const api = async (path, opts = {{}}) => {{
            const r = await fetch('{GATEWAY}' + path, {{
              ...opts,
              headers: {{accept: 'application/json', authorization: auth, 'X-ECG-USER-AGENT': 'messagebox-1', ...(opts.headers || {{}})}},
            }});
            let data = null; try {{ data = await r.json(); }} catch {{}}
            return {{status: r.status, data}};
          }};
          {body}
        }})()"
    )
}

fn latest_kind(c: &Value) -> &str {
    c["unichatLatestMessage"]["payload"]["type"]
        .as_str()
        .unwrap_or("")
}

/// Short form of a conversation for listings.
fn summarize(c: &Value) -> Value {
    let role = c["role"].as_str().unwrap_or("");
    let other = if role == "Seller" {
        &c["buyerName"]
    } else {
        &c["sellerName"]
    };
    let kind = latest_kind(c);
    json!({
        "id": c["id"],
        "ad_id": c["adId"],
        "ad_title": c["adTitle"],
        "ad_status": c["adStatus"],
        "role": if role == "Seller" { "Verkäufer" } else { "Käufer" },
        "with": other,
        "unread": c["unreadMessagesCount"],
        "last_message": c["textShortTrimmed"],
        "last_from_me": c["boundness"] == "OUTBOUND",
        "date": c["receivedDate"],
        "action_required": c["userActionRequired"],
        // Anything other than a plain text message is usually a payment / "Direkt kaufen" event.
        "possible_sale": role == "Seller" && (!kind.is_empty() && kind != "chat/text-message"
            || c["userActionRequired"].as_bool() == Some(true)),
    })
}

pub async fn list_conversations(page: &Page, limit: u32, unread_only: bool) -> Result<Value> {
    let size = limit.clamp(1, 100);
    let v = with_api(
        page,
        &format!(
            "const r = await api(`/messagebox/api/users/${{uid}}/conversations?page=0&size={size}`); return r;"
        ),
    )
    .await?;
    if v["status"].as_u64() != Some(200) {
        bail!("Nachrichten nicht abrufbar (HTTP {})", v["status"]);
    }
    let data = &v["data"];
    let list: Vec<Value> = data["conversations"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|c| !unread_only || c["unreadMessagesCount"].as_u64().unwrap_or(0) > 0)
        .map(summarize)
        .collect();
    Ok(json!({
        "total": data["_meta"]["numFound"],
        "unread_conversations": data["numUnread"],
        "conversations": list,
    }))
}

/// Full conversation. Note: opening a conversation can mark it as read, like on the website.
pub async fn get_conversation(page: &Page, id: &str) -> Result<Value> {
    let v = with_api(
        page,
        &format!(
            "return await api(`/messagebox/api/users/${{uid}}/conversations/${{encodeURIComponent({})}}?contentWarnings=true`);",
            serde_json::to_string(id)?
        ),
    )
    .await?;
    match v["status"].as_u64() {
        Some(200) => {}
        Some(404) => bail!("Unterhaltung {id} nicht gefunden"),
        s => bail!("Unterhaltung nicht abrufbar (HTTP {s:?})"),
    }
    let c = &v["data"];
    let role = c["role"].as_str().unwrap_or("");
    let other = if role == "Seller" {
        c["buyerName"].clone()
    } else {
        c["sellerName"].clone()
    };
    let messages: Vec<Value> = c["messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            let text = m["unichatMessage"]["payload"]["content"]["text"]
                .as_str()
                .or(m["textShort"].as_str())
                .unwrap_or("");
            json!({
                "from": if m["boundness"] == "OUTBOUND" { json!("ich") } else { other.clone() },
                "date": m["receivedDate"],
                "type": m["unichatMessage"]["payload"]["type"].as_str().unwrap_or(m["type"].as_str().unwrap_or("")),
                "text": text,
                "attachments": m["attachments"].as_array().map(|a| a.len()).unwrap_or(0),
            })
        })
        .collect();
    Ok(json!({
        "id": c["id"],
        "ad_id": c["adId"],
        "ad_title": c["adTitle"],
        "ad_status": c["adStatus"],
        "ad_price_eur": c["adPriceInEuroCent"].as_f64().map(|p| p / 100.0),
        "role": if role == "Seller" { "Verkäufer" } else { "Käufer" },
        "with": other,
        "payment": c["paymentStateSummary"],
        "buy_now_possible": c["buyNowPossible"],
        "messages": messages,
    }))
}

pub async fn send_message(page: &Page, id: &str, text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        bail!("Nachricht ist leer");
    }
    if text.chars().count() > 4000 {
        bail!("Nachricht ist zu lang (max. 4000 Zeichen)");
    }
    let v = with_api(
        page,
        &format!(
            "return await api(`/messagebox/api/users/${{uid}}/conversations/${{encodeURIComponent({})}}`, {{
               method: 'POST', headers: {{'Content-Type': 'application/json'}}, body: JSON.stringify({{message: {}}}) }});",
            serde_json::to_string(id)?,
            serde_json::to_string(text)?
        ),
    )
    .await?;
    match v["status"].as_u64() {
        Some(200..=299) => Ok(format!("Nachricht in Unterhaltung {id} gesendet.")),
        s => Err(anyhow!("Senden fehlgeschlagen (HTTP {s:?}): {}", v["data"])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dump_js_for_syntax_check() {
        if let Ok(dir) = std::env::var("KAMCP_DUMP_JS") {
            let list = "const r = await api(`/messagebox/api/users/${uid}/conversations?page=0&size=3`); return r;";
            std::fs::write(format!("{dir}/list.js"), api_js(list)).unwrap();
            let send = format!(
                "return await api(`/x/${{encodeURIComponent({})}}`, {{ method: 'POST', body: JSON.stringify({{message: {}}}) }});",
                serde_json::to_string("a\"b").unwrap(),
                serde_json::to_string("hi").unwrap()
            );
            std::fs::write(format!("{dir}/send.js"), api_js(&send)).unwrap();
        }
    }

    #[test]
    fn summary_flags_sales() {
        let text = json!({"role":"Seller","buyerName":"Jan","unichatLatestMessage":{"payload":{"type":"chat/text-message"}}});
        assert_eq!(summarize(&text)["possible_sale"], false);
        assert_eq!(summarize(&text)["with"], "Jan");
        let pay = json!({"role":"Seller","unichatLatestMessage":{"payload":{"type":"payment/order-paid"}}});
        assert_eq!(summarize(&pay)["possible_sale"], true);
        let buyer = json!({"role":"Buyer","unichatLatestMessage":{"payload":{"type":"payment/order-paid"}}});
        assert_eq!(summarize(&buyer)["possible_sale"], false);
    }
}
