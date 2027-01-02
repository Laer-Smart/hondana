mod ai;
mod anime;
mod cards_api;
mod dictionary;
mod games;
mod gate;
mod library;
mod manatan;
mod novels;
mod progress;
mod read;
mod render;
mod shorts;
mod store;
mod web;
mod words;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

const USAGE: &str = "usage:
  hondana serve                          start the web app
  hondana import manatan <url>           for moving away from Manatan: copy its cards, media,
                                         schedule and known words
  hondana import library <manatan-url> <suwayomi-url> [--apply]
                                         for moving away from Manatan: move followed manga, read
                                         marks and places to Suwayomi; without --apply only says what it would do
  hondana import dictionary [--first] <zip>...
                                         add or update Yomitan dictionaries
  hondana mcp                            let an AI agent use hondana (MCP over stdio)

environment:
  HONDANA_DATA      data folder (default ./data)
  HONDANA_LISTEN    address to serve on (default 127.0.0.1:4600)
  HONDANA_PASSWORD  required to listen on anything but this machine
  HONDANA_AGENT     agent CLI that explains pages (default claude)
  HONDANA_AGENT_MODEL    model the agent uses (default: the agent's own)
  HONDANA_AGENT_TIMEOUT  seconds before an agent run is stopped (default 600)
  HONDANA_SHORTS    address of the Shorts helper (optional)
  HONDANA_VOICEVOX  address of a VOICEVOX engine for speech (optional)
  HONDANA_VOICEVOX_SPEAKER  voice number (default 2)
  HONDANA_SUWAYOMI  address of a Suwayomi-Server, for manga from online sources
  HONDANA_LENS      on: send page pictures to Google Lens to recognise their text";

fn data_dir() -> PathBuf {
    std::env::var_os("HONDANA_DATA").map_or_else(|| PathBuf::from("data"), PathBuf::from)
}

fn move_library(from: &str, to: &str, apply: bool) -> Result<()> {
    let report = library::migrate(from, to, apply)?;
    for (title, did) in &report.changes {
        println!("{title}: {did}");
    }
    if !report.problems.is_empty() {
        println!("\nCould not be moved:");
        for (title, why) in &report.problems {
            println!("  {title}: {why}");
        }
    }
    let [added, marked, placed] = if apply {
        ["added", "marked read", "places kept in"]
    } else {
        ["would add", "would mark read", "would keep places in"]
    };
    println!(
        "\n{} of {} followed manga found in Suwayomi; {added} {}; {marked} {}; {placed} {}",
        report.found,
        report.followed,
        report.added,
        library::count(report.marked, "chapter"),
        library::count(report.placed, "chapter"),
    );
    if !apply {
        println!("Nothing was changed. Add --apply to do it.");
    }
    Ok(())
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
        ["mcp"] => ai::mcp::serve(&data_dir()),
        ["import", "manatan", url] => {
            let summary = manatan::import(&data_dir(), url)?;
            println!(
                "{} cards in {} decks, {} media files copied, {} missing",
                summary.cards, summary.decks, summary.media, summary.missing
            );
            match summary.words {
                Ok(words) => println!("{words} word statuses"),
                Err(e) => println!("word statuses were not imported: {e:#}"),
            }
            Ok(())
        }
        ["import", "library", from, to, rest @ ..] if matches!(rest, [] | ["--apply"]) => {
            move_library(from, to, !rest.is_empty())
        }
        ["import", "dictionary", rest @ ..] if !rest.is_empty() => {
            let first = rest[0] == "--first";
            let zips = &rest[usize::from(first)..];
            if zips.is_empty() {
                bail!("name at least one zip file");
            }
            // Each --first import goes to the top, so go backwards to keep the order given.
            let mut zips = zips.to_vec();
            if first {
                zips.reverse();
            }
            for zip in zips {
                let summary = dictionary::import(&data_dir(), Path::new(zip), first)
                    .with_context(|| format!("importing {zip}"))?;
                println!(
                    "{}: {} terms, {} frequencies, {} rows skipped",
                    summary.title, summary.terms, summary.frequencies, summary.skipped
                );
            }
            Ok(())
        }
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}
