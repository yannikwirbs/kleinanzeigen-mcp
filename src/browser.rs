//! A long-lived Chrome instance with its own profile, used for everything that needs the
//! user's Kleinanzeigen session. The user signs in once by hand in that window; the session
//! is kept in the profile directory.

use anyhow::{Context, Result, anyhow, bail};
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::cdp::browser_protocol::dom::SetFileInputFilesParams;
use chromiumoxide::cdp::browser_protocol::input::InsertTextParams;
use chromiumoxide::page::Page;
use futures::StreamExt;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::search::BASE_URL;

const FORM_JS: &str = include_str!("js/form.js");

#[derive(Debug, Clone)]
pub struct BrowserSettings {
    pub chrome_path: Option<PathBuf>,
    pub profile_dir: PathBuf,
    pub headless: bool,
}

impl BrowserSettings {
    pub fn from_env() -> Self {
        let profile_dir = std::env::var_os("KLEINANZEIGEN_PROFILE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                dirs::data_local_dir()
                    .unwrap_or_else(std::env::temp_dir)
                    .join("kleinanzeigen-mcp")
                    .join("chrome-profile")
            });
        Self {
            chrome_path: std::env::var_os("KLEINANZEIGEN_CHROME").map(PathBuf::from),
            profile_dir,
            headless: std::env::var("KLEINANZEIGEN_HEADLESS")
                .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")),
        }
    }
}

/// Chromium-based browsers that can be remote-controlled, in order of preference.
fn browser_candidates() -> Vec<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(|v| std::env::var_os(v).map(PathBuf::from))
            .collect();
        for rel in [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            r"Chromium\Application\chrome.exe",
            r"Vivaldi\Application\vivaldi.exe",
        ] {
            for root in &roots {
                c.push(root.join(rel));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for app in [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ] {
            c.push(PathBuf::from(app));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        for name in [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "brave-browser",
        ] {
            for dir in std::env::split_paths(&path) {
                c.push(dir.join(name));
            }
        }
    }
    c
}

/// The browser to use: KLEINANZEIGEN_CHROME if set, otherwise the first installed candidate.
pub fn find_browser(configured: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = configured {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        bail!(
            "KLEINANZEIGEN_CHROME zeigt auf {}, dort gibt es keine Datei.",
            p.display()
        );
    }
    browser_candidates().into_iter().find(|p| p.is_file()).ok_or_else(|| {
        anyhow!(
            "Kein passender Browser gefunden. Benötigt wird Google Chrome, Microsoft Edge, Brave oder Chromium. \
             Wenn einer installiert ist, den Pfad zur .exe in der Umgebungsvariable KLEINANZEIGEN_CHROME angeben."
        )
    })
}

struct Session {
    browser: Browser,
    page: Page,
    handler: JoinHandle<()>,
}

pub struct BrowserManager {
    settings: BrowserSettings,
    executable: std::sync::Mutex<Option<PathBuf>>,
    session: Mutex<Option<Session>>,
}

impl BrowserManager {
    pub fn new(settings: BrowserSettings) -> Self {
        Self {
            settings,
            executable: std::sync::Mutex::new(None),
            session: Mutex::new(None),
        }
    }

    async fn launch(&self) -> Result<Session> {
        std::fs::create_dir_all(&self.settings.profile_dir).with_context(|| {
            format!(
                "Profilordner {} kann nicht angelegt werden",
                self.settings.profile_dir.display()
            )
        })?;
        // A crashed Chrome leaves a lock behind that blocks the next start.
        for lock in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
            let _ = std::fs::remove_file(self.settings.profile_dir.join(lock));
        }
        let mut builder = BrowserConfig::builder()
            .user_data_dir(&self.settings.profile_dir)
            .disable_default_args()
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-blink-features=AutomationControlled",
                "--lang=de-DE",
                "--password-store=basic",
            ])
            .window_size(1280, 1000)
            .viewport(None)
            .hide()
            .launch_timeout(Duration::from_secs(30))
            .request_timeout(Duration::from_secs(60));
        if !self.settings.headless {
            builder = builder.with_head();
        }
        let exe = find_browser(self.settings.chrome_path.as_deref())?;
        tracing::info!("starting browser {}", exe.display());
        *self.executable.lock().unwrap() = Some(exe.clone());
        builder = builder.chrome_executable(&exe);
        let config = builder
            .build()
            .map_err(|e| anyhow!("Chrome-Konfiguration: {e}"))?;
        let (browser, mut handler) = tokio::time::timeout(Duration::from_secs(60), Browser::launch(config))
            .await
            .map_err(|_| {
                anyhow!(
                    "Browser {} hat sich nach 60 Sekunden nicht gemeldet. Läuft er schon mit demselben Profil, \
                     oder hängt ein Dialog? Fenster schließen und erneut versuchen.",
                    exe.display()
                )
            })?
            .with_context(|| format!("Browser {} konnte nicht gestartet werden", exe.display()))?;
        let handler = tokio::spawn(async move {
            while let Some(ev) = handler.next().await {
                if ev.is_err() {
                    break;
                }
            }
        });
        let page = match browser.pages().await.ok().and_then(|mut p| p.pop()) {
            Some(p) => p,
            None => browser.new_page("about:blank").await?,
        };
        auto_leave_page(&page).await;
        Ok(Session {
            browser,
            page,
            handler,
        })
    }

    /// Returns the working tab, starting Chrome if needed (or again if the user closed it).
    pub async fn page(&self) -> Result<Page> {
        let mut guard = self.session.lock().await;
        if let Some(s) = guard.as_ref() {
            let alive = !s.handler.is_finished()
                && tokio::time::timeout(Duration::from_secs(5), s.page.evaluate("1"))
                    .await
                    .is_ok_and(|r| r.is_ok());
            if alive {
                return Ok(s.page.clone());
            }
            if let Some(mut old) = guard.take() {
                let _ = old.browser.close().await;
                old.handler.abort();
            }
        }
        let s = self.launch().await?;
        let page = s.page.clone();
        *guard = Some(s);
        Ok(page)
    }

    pub async fn close(&self) -> bool {
        let mut guard = self.session.lock().await;
        if let Some(mut s) = guard.take() {
            let _ = s.browser.close().await;
            let _ = s.browser.wait().await;
            s.handler.abort();
            true
        } else {
            false
        }
    }

    /// The browser executable that is (or would be) used.
    pub fn executable(&self) -> Option<PathBuf> {
        self.executable
            .lock()
            .unwrap()
            .clone()
            .or_else(|| find_browser(self.settings.chrome_path.as_deref()).ok())
    }

    pub fn profile_dir(&self) -> &Path {
        &self.settings.profile_dir
    }
}

// ---------- page helpers ----------

pub async fn eval<T: DeserializeOwned>(page: &Page, js: &str) -> Result<T> {
    let v = page
        .evaluate(js)
        .await
        .map_err(|e| anyhow!("JavaScript-Fehler: {e}"))?;
    v.into_value::<T>()
        .map_err(|e| anyhow!("Unerwartetes Ergebnis: {e}"))
}

pub async fn eval_value(page: &Page, js: &str) -> Result<Value> {
    let v = page
        .evaluate(js)
        .await
        .map_err(|e| anyhow!("JavaScript-Fehler: {e}"))?;
    Ok(v.value().cloned().unwrap_or(Value::Null))
}

/// Injects the helper library (window.__kamcp) into the current document.
pub async fn inject(page: &Page) -> Result<()> {
    let _: Value = eval_value(page, FORM_JS).await?;
    Ok(())
}

/// Runs `window.__kamcp.<call>` after making sure the helpers are present.
pub async fn kamcp(page: &Page, call: &str) -> Result<Value> {
    inject(page).await?;
    eval_value(
        page,
        &format!("(async () => await window.__kamcp.{call})()"),
    )
    .await
}

pub async fn current_url(page: &Page) -> String {
    page.url().await.ok().flatten().unwrap_or_default()
}

/// A half-filled ad form asks "Seite verlassen?" when navigating away, which would block the next
/// navigation until it times out. Accept exactly that kind of dialog; leave all others alone.
async fn auto_leave_page(page: &Page) {
    use chromiumoxide::cdp::browser_protocol::page::{
        DialogType, EventJavascriptDialogOpening, HandleJavaScriptDialogParams,
    };
    let Ok(mut events) = page.event_listener::<EventJavascriptDialogOpening>().await else {
        tracing::warn!("Dialog-Listener konnte nicht registriert werden");
        return;
    };
    let page = page.clone();
    tokio::spawn(async move {
        while let Some(ev) = events.next().await {
            if ev.r#type == DialogType::Beforeunload {
                let _ = page.execute(HandleJavaScriptDialogParams::new(true)).await;
            }
        }
    });
}

pub async fn goto(page: &Page, url: &str) -> Result<()> {
    page.goto(url)
        .await
        .with_context(|| format!("Seite {url} konnte nicht geladen werden"))?;
    let _ = tokio::time::timeout(Duration::from_secs(20), page.wait_for_navigation()).await;
    Ok(())
}

/// Makes sure the tab is on kleinanzeigen.de so same-origin fetch() calls work.
pub async fn ensure_on_site(page: &Page) -> Result<()> {
    if !current_url(page).await.starts_with(BASE_URL) {
        goto(page, BASE_URL).await?;
    }
    Ok(())
}

pub async fn wait_until(page: &Page, js_condition: &str, timeout: Duration) -> Result<bool> {
    let end = tokio::time::Instant::now() + timeout;
    loop {
        let ok: bool = eval(page, &format!("!!({js_condition})"))
            .await
            .unwrap_or(false);
        if ok {
            return Ok(true);
        }
        if tokio::time::Instant::now() >= end {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// Replaces the content of an input/textarea by focusing it, selecting everything and inserting
/// the new text the way typing would, so the page's own handlers see the change.
pub async fn set_text(page: &Page, css: &str, text: &str) -> Result<()> {
    let sel = serde_json::to_string(css)?;
    let found: bool = eval(
        page,
        &format!(
            "(() => {{ const el = document.querySelector({sel}); if (!el) return false; \
             el.scrollIntoView({{block: 'center'}}); el.focus(); \
             if (typeof el.select === 'function') el.select(); return true; }})()"
        ),
    )
    .await?;
    if !found {
        bail!("Feld {css} nicht gefunden");
    }
    if text.is_empty() {
        let _: Value = eval_value(
            page,
            &format!("(() => {{ const el = document.querySelector({sel}); document.execCommand('delete'); return el.value; }})()"),
        )
        .await?;
    } else {
        page.execute(InsertTextParams::new(text))
            .await
            .context("Texteingabe fehlgeschlagen")?;
    }
    let _: Value = eval_value(
        page,
        &format!("(() => {{ document.querySelector({sel})?.blur(); return true; }})()"),
    )
    .await?;
    Ok(())
}

/// Absolute path in a form the browser accepts. `std::fs::canonicalize` would return a verbatim
/// path (`\\?\D:\...`) on Windows, which Chromium silently ignores in file inputs.
fn browser_path(p: &Path) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let s = abs.to_string_lossy().into_owned();
    match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s),
    }
}

pub async fn upload_files(page: &Page, css: &str, files: &[PathBuf]) -> Result<()> {
    let el = page
        .find_element(css)
        .await
        .with_context(|| format!("Upload-Feld {css} nicht gefunden"))?;
    let files: Vec<String> = files.iter().map(|f| browser_path(f)).collect();
    tracing::debug!("uploading {files:?}");
    let params = SetFileInputFilesParams::builder()
        .files(files)
        .backend_node_id(el.backend_node_id)
        .build()
        .map_err(|e| anyhow!(e))?;
    page.execute(params)
        .await
        .context("Bilder konnten nicht übergeben werden")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_prefix_is_removed() {
        // The prefix handling itself is platform independent string work.
        let strip = |s: &str| match s.strip_prefix(r"\\?\UNC\") {
            Some(rest) => format!(r"\\{rest}"),
            None => s
                .strip_prefix(r"\\?\")
                .map(str::to_string)
                .unwrap_or(s.to_string()),
        };
        assert_eq!(strip(r"\\?\D:\Desktop\a.jpg"), r"D:\Desktop\a.jpg");
        assert_eq!(
            strip(r"\\?\UNC\server\share\a.jpg"),
            r"\\server\share\a.jpg"
        );
        assert_eq!(strip("/home/a.jpg"), "/home/a.jpg");
        assert!(browser_path(Path::new("a.jpg")).ends_with("a.jpg"));
    }
}
