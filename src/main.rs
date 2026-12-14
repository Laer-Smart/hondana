mod cards_api;
mod dictionary;
mod library;
mod manatan;
mod render;
mod store;
mod web;

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

const USAGE: &str = "usage:
  hondana serve                          start the web app
  hondana import manatan <url>           copy cards, media and schedule from a running Manatan

environment:
  HONDANA_DATA      data folder (default ./data)
  HONDANA_LISTEN    address to serve on (default 127.0.0.1:4600)
  HONDANA_PASSWORD  required to listen on anything but this machine
  HONDANA_SUWAYOMI  address of a Suwayomi-Server, for manga from online sources";

fn data_dir() -> PathBuf {
    std::env::var_os("HONDANA_DATA").map_or_else(|| PathBuf::from("data"), PathBuf::from)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["serve"] => {
            let listen: SocketAddr = std::env::var("HONDANA_LISTEN")
                .unwrap_or_else(|_| "127.0.0.1:4600".into())
                .parse()
                .context("HONDANA_LISTEN must be an address like 127.0.0.1:4600")?;
            let password = std::env::var("HONDANA_PASSWORD")
                .ok()
                .filter(|p| !p.is_empty());
            if password.is_none() && !listen.ip().is_loopback() {
                bail!("set HONDANA_PASSWORD before listening on {listen}");
            }
            web::serve(data_dir(), listen, password).await
        }
        ["import", "manatan", url] => {
            let summary = manatan::import(&data_dir(), url)?;
            println!(
                "{} cards in {} decks, {} media files copied, {} missing",
                summary.cards, summary.decks, summary.media, summary.missing
            );
            Ok(())
        }
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}
