//! kleinanzeigen-mcp – an MCP server for Kleinanzeigen.de.

mod account;
mod ad;
mod browser;
mod folder;
mod http;
mod listing;
mod manage;
mod messages;
mod price;
mod search;
mod server;

use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::EnvFilter;

const HELP: &str = "kleinanzeigen-mcp – MCP server for Kleinanzeigen.de (stdio transport)

USAGE:
    kleinanzeigen-mcp            start the server (normally launched by your MCP client)
    kleinanzeigen-mcp --help     show this help
    kleinanzeigen-mcp --version  show the version

ENVIRONMENT:
    KLEINANZEIGEN_CHROME        path to chrome / msedge / brave / chromium (auto-detected if unset)
    KLEINANZEIGEN_PROFILE_DIR   browser profile used for the login session
    KLEINANZEIGEN_HEADLESS=1    run the browser without a window (login must already exist)
    RUST_LOG=debug              more logging on stderr
";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        Some("-h" | "--help") => {
            print!("{HELP}");
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("kleinanzeigen-mcp {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }

    // stdout belongs to the MCP protocol – log to stderr only.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    tracing::info!("kleinanzeigen-mcp {} starting", env!("CARGO_PKG_VERSION"));
    let service = server::KleinanzeigenServer::new().serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
