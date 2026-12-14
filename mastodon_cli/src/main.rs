/*!
 * mastodon_cli — A simple Mastodon CLI for Rust learners
 *
 * WORKFLOW OVERVIEW:
 * 1. Argument Parsing: `clap` parses CLI flags into `cli::Args`.
 * 2. Configuration Resolution: token and instance are resolved from
 *    flag → env var → default (see `resolve_instance` and token logic).
 * 3. Async Runtime: `tokio` runs the `async` networking code.
 * 4. Branching: if `--message` is present we POST a new status,
 *    otherwise we GET recent statuses and pretty-print them.
 * 5. Response Handling: check HTTP status, print success or error.
 *
 * PROJECT STRUCTURE:
 * - `cli.rs`    — CLI argument definitions (clap)
 * - `api.rs`    — Mastodon API types + URL helpers + media upload
 * - `format.rs` — HTML cleaning, emoji expansion, text wrapping, box rendering
 * - `prompt.rs` — interactive emoji-shortcode resolution (testable I/O)
 * - `spell.rs`  — spell checking and interactive correction
 * - `main.rs`   — glue code: config, branching, HTTP orchestration
 *
 * LIBRARIES USED:
 * - `clap` (derive): declarative CLI parsing.
 * - `reqwest`: async HTTP client (needs `tokio` to run).
 * - `tokio`: async runtime — provides the executor for `Future`s.
 * - `serde`/`serde_json`: struct ↔ JSON conversion.
 * - `regex` + `emojis`: shortcode → emoji replacement.
 * - `html-escape`: decode `&amp;` etc.
 * - `unicode-width`: correct terminal column width for emojis/CJK.
 */

// Declare sub-modules — each corresponds to a file in `src/*.rs`.
// `mod` tells the compiler to load and compile those files as part of the crate.
mod api;
mod cli;
mod format;
mod prompt;
mod spell;

use api::{Account, Status, StatusRequest, api_url};
use clap::Parser; // brings `Args::parse()` into scope — `Parser` is a trait
use cli::Args;
use format::replace_emojis_with_warnings;
use prompt::EmojiPromptResult;
use reqwest::header::AUTHORIZATION;
use std::io::{self, IsTerminal};
use std::process::ExitCode;
use std::time::Duration;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Default Mastodon instance when the user provides no `--instance` and no
/// `MASTODON_INSTANCE` env var. Keeping this as a `const` makes it easy to
/// find and change in one place.
const DEFAULT_INSTANCE: &str = "https://mastodon.social";

/// Resolves the Mastodon instance URL from (in priority order):
/// 1. `--instance` flag (`arg`)
/// 2. `MASTODON_INSTANCE` environment variable
/// 3. `DEFAULT_INSTANCE` constant
///
/// Learner notes:
/// - `Option<String>` represents "maybe a value". `None` means not provided.
/// - `or_else(|| ...)` lazily evaluates the fallback only if `arg` is `None`.
///   The closure `|| ...` is a zero-argument anonymous function.
/// - `std::env::var` reads an env var and returns `Result<String, VarError>`;
///   `.ok()` turns that into `Option<String>` (discarding the error).
/// - `unwrap_or_else` provides the final default if both flag and env are missing.
/// - We normalize the result via `api::normalize_instance` to handle
///   `mastodon.social` vs `https://mastodon.social/` consistently.
fn resolve_instance(arg: Option<String>) -> String {
    let configured = arg
        .or_else(|| std::env::var("MASTODON_INSTANCE").ok())
        .unwrap_or_else(|| DEFAULT_INSTANCE.to_string());
    api::normalize_instance(&configured)
}

/// Program entry point.
///
/// `#[tokio::main]` creates a `tokio` runtime and blocks on the future so
/// `await` works. All real work lives in `run()`, which *returns* errors
/// instead of calling `process::exit` — that keeps destructors running and
/// makes the logic testable. Here we turn the final `Result` into an exit code.
#[tokio::main]
async fn main() -> ExitCode {
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> Result<()> {
    // Token priority: `--token` flag > `MASTODON_TOKEN` env var > error.
    let token = args
        .token
        .clone()
        .or_else(|| std::env::var("MASTODON_TOKEN").ok())
        .ok_or("Mastodon token not provided. Please use --token or set MASTODON_TOKEN env var.")?;
    let instance = resolve_instance(args.instance.clone());

    // One reusable client (connection pool). A default timeout prevents a
    // stalled instance from hanging the CLI forever; uploads override it.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()?;

    match args.message.clone() {
        Some(msg) => post_status(&client, &token, &instance, &args, &msg).await,
        None => list_statuses(&client, &token, &instance, args.list).await,
    }
}

/// Resolves unknown emoji shortcodes. Returns `None` if the user aborted.
fn resolve_emojis(msg: &str) -> Result<Option<String>> {
    let (expanded, warnings) = replace_emojis_with_warnings(msg);
    if warnings.is_empty() {
        return Ok(Some(expanded));
    }
    if !io::stdin().is_terminal() {
        // Non-interactive (pipe/CI) — cannot prompt, so fail without posting.
        prompt::write_emoji_warnings(&mut io::stderr(), &warnings)?;
        return Err("unknown emoji shortcode(s) found. Aborting without posting. Run interactively to choose a replacement or fix your message.".into());
    }
    match prompt::resolve_emoji_warnings(msg, &warnings, io::stdin().lock(), io::stderr())? {
        EmojiPromptResult::Corrected(text) => Ok(Some(text)),
        EmojiPromptResult::Aborted => Ok(None),
    }
}

/// Runs the US English spell check. Returns `None` if the user aborted.
fn check_spelling(text: String, args: &Args) -> Result<Option<String>> {
    let custom_dict_path = args.custom_dict.as_ref().map(std::path::Path::new);
    let spell_enabled = args.spell_check
        && !args.no_spell_check
        && std::env::var("MASTODON_SPELL_CHECK")
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
    if !spell_enabled {
        return Ok(Some(text));
    }
    if io::stdin().is_terminal() {
        return match spell::check_and_correct_interactively(&text, custom_dict_path)? {
            spell::InteractiveResult::Corrected(msg) => Ok(Some(msg)),
            spell::InteractiveResult::Aborted => Ok(None),
        };
    }
    for warning in spell::check_message(&text, custom_dict_path) {
        eprintln!(
            "warning: potential misspelling \"{}\" detected (suggestions: {})",
            warning.word,
            if warning.suggestions.is_empty() {
                "none".to_string()
            } else {
                warning.suggestions.join(", ")
            }
        );
    }
    Ok(Some(text))
}

/// Posts a new status (optionally with an image).
async fn post_status(
    client: &reqwest::Client,
    token: &str,
    instance: &str,
    args: &Args,
    msg: &str,
) -> Result<()> {
    // Check emojis and spelling before any network I/O so we can correct the
    // message *before* uploading media or posting.
    // (The prompt functions already print "Aborted. Message not posted.")
    let Some(text) = resolve_emojis(msg)? else {
        return Ok(());
    };
    let Some(final_status) = check_spelling(text, args)? else {
        return Ok(());
    };

    // The Mastodon API needs two steps for media: 1) POST /api/v1/media → ID,
    // 2) POST /api/v1/statuses with that ID.
    let mut media_ids = None;
    if let Some(image_path) = &args.image {
        println!("Uploading image: {image_path}...");
        let media_id = api::upload_media(client, token, instance, image_path).await?;
        media_ids = Some(vec![media_id]);
        println!("Image uploaded successfully.");
    }

    let body = StatusRequest {
        status: final_status,
        media_ids,
    };
    let response = client
        .post(api_url(instance, "/api/v1/statuses"))
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&body)
        .send()
        .await?;

    if response.status().is_success() {
        println!("Successfully posted message to Mastodon!");
        Ok(())
    } else {
        let status = response.status();
        let error_text = response.text().await?;
        Err(format!("posting message failed: {status} - {error_text}").into())
    }
}

/// Lists the authenticated account's most recent statuses.
async fn list_statuses(
    client: &reqwest::Client,
    token: &str,
    instance: &str,
    limit: u32,
) -> Result<()> {
    let auth_header = format!("Bearer {token}");

    // Step 1: verify credentials → our account ID.
    let account_resp = client
        .get(api_url(instance, "/api/v1/accounts/verify_credentials"))
        .header(AUTHORIZATION, &auth_header)
        .send()
        .await?;
    if !account_resp.status().is_success() {
        let status = account_resp.status();
        let error_text = account_resp.text().await?;
        return Err(format!("verifying credentials failed: {status} - {error_text}").into());
    }
    let account_id = account_resp.json::<Account>().await?.id;

    // Step 2: fetch recent statuses (`limit` is validated by clap, 1..=40).
    let statuses_resp = client
        .get(api_url(
            instance,
            &format!("/api/v1/accounts/{account_id}/statuses?limit={limit}"),
        ))
        .header(AUTHORIZATION, &auth_header)
        .send()
        .await?;
    if !statuses_resp.status().is_success() {
        let status = statuses_resp.status();
        let error_text = statuses_resp.text().await?;
        return Err(format!("fetching statuses failed: {status} - {error_text}").into());
    }

    let statuses = statuses_resp.json::<Vec<Status>>().await?;
    if statuses.is_empty() {
        println!("No recent statuses found.");
    } else {
        println!("Recent {limit} statuses:\n");
        for (i, status) in statuses.iter().enumerate() {
            println!("{}\n", format::format_status(i, status));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // `#[cfg(test)]` means this module is only compiled when running `cargo test`.
    // It is not included in the release binary.
    use super::*;

    #[test]
    fn normalizes_default_instance() {
        // Bare hostname with trailing slash → adds https:// and strips slash
        assert_eq!(
            api::normalize_instance("mastodon.social/"),
            "https://mastodon.social"
        );
        // Full URL with trailing slash → just strips slash, keeps scheme
        assert_eq!(
            api_url("https://example.social/", "/api/v1/statuses"),
            "https://example.social/api/v1/statuses"
        );
    }
}
