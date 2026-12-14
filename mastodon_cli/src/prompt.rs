//! `prompt` — Interactive resolution of unknown emoji shortcodes
//!
//! Mirrors `spell::check_and_correct_with_io`: the reader/writer are
//! parameters so the whole flow is unit-testable without a terminal, and
//! nothing here calls `process::exit` — the caller decides what "abort" means.

use std::io::{self, BufRead, Write};

use crate::format::{EmojiWarning, replace_emojis};

/// Outcome of the interactive emoji prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EmojiPromptResult {
    /// The (possibly corrected) message, with remaining known shortcodes expanded.
    Corrected(String),
    /// The user chose to abort (or hit EOF); nothing should be posted.
    Aborted,
}

/// Writes one `warning: unknown emoji shortcode` line per warning.
pub(crate) fn write_emoji_warnings<W: Write>(
    writer: &mut W,
    warnings: &[EmojiWarning],
) -> io::Result<()> {
    for warning in warnings {
        let list: String = warning
            .suggestions
            .iter()
            .map(|(sc, em)| format!(":{sc}: {em}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            writer,
            "warning: unknown emoji shortcode :{}: - did you mean {}? (kept as-is)",
            warning.shortcode,
            if list.is_empty() {
                "no close matches".to_string()
            } else {
                list
            }
        )?;
    }
    Ok(())
}

/// Asks the user how to handle each unknown shortcode in `message`.
///
/// For every warning the user may keep it as-is (`0`), pick a numbered
/// suggestion, or abort (`a`/`abort`/`q`/`quit`/`exit`, or EOF).
pub(crate) fn resolve_emoji_warnings<R: BufRead, W: Write>(
    message: &str,
    warnings: &[EmojiWarning],
    mut reader: R,
    mut writer: W,
) -> io::Result<EmojiPromptResult> {
    let mut corrected = message.to_string();
    write_emoji_warnings(&mut writer, warnings)?;

    for warning in warnings {
        writeln!(writer, "Choose a replacement for :{}:", warning.shortcode)?;
        writeln!(writer, "  0) Keep as-is :{}:", warning.shortcode)?;
        for (i, (sc, em)) in warning.suggestions.iter().enumerate() {
            writeln!(writer, "  {}) :{}: {}", i + 1, sc, em)?;
        }
        writeln!(writer, "  a) Abort - exit without posting")?;

        let choice = loop {
            write!(writer, "Enter choice [0-{},a]: ", warning.suggestions.len())?;
            writer.flush()?;
            let mut input = String::new();
            if reader.read_line(&mut input)? == 0 {
                // EOF (Ctrl-D) -> abort without posting
                writeln!(writer, "\nAborted. Message not posted.")?;
                return Ok(EmojiPromptResult::Aborted);
            }
            let trimmed = input.trim();
            if ["a", "abort", "q", "quit", "exit"]
                .iter()
                .any(|w| trimmed.eq_ignore_ascii_case(w))
            {
                writeln!(writer, "Aborted. Message not posted.")?;
                return Ok(EmojiPromptResult::Aborted);
            }
            match trimmed.parse::<usize>() {
                Ok(num) if num <= warning.suggestions.len() => break num,
                _ => writeln!(
                    writer,
                    "Invalid choice, please enter 0..{} or 'a' to abort",
                    warning.suggestions.len()
                )?,
            }
        };

        if choice == 0 {
            writeln!(writer, " -> keeping :{}: as-is", warning.shortcode)?;
        } else {
            let (chosen_sc, chosen_emoji) = &warning.suggestions[choice - 1];
            let placeholder = format!(":{}:", warning.shortcode);
            corrected = corrected.replace(&placeholder, chosen_emoji);
            writeln!(
                writer,
                " -> replaced :{}: with :{}: {}",
                warning.shortcode, chosen_sc, chosen_emoji
            )?;
        }
    }
    writeln!(writer, "\nCorrected message: {corrected}")?;
    // Re-expand any remaining known shortcodes (e.g. :rocket: in the same msg)
    Ok(EmojiPromptResult::Corrected(replace_emojis(&corrected)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::replace_emojis_with_warnings;

    fn run(msg: &str, input: &str) -> (EmojiPromptResult, String) {
        let (_, warnings) = replace_emojis_with_warnings(msg);
        let mut out = Vec::new();
        let result = resolve_emoji_warnings(msg, &warnings, input.as_bytes(), &mut out).unwrap();
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn picks_a_suggestion_and_expands_known_codes() {
        let (result, _) = run("Hi :fox: :rocket:", "1\n");
        assert_eq!(result, EmojiPromptResult::Corrected("Hi 🦊 🚀".to_string()));
    }

    #[test]
    fn keep_as_is_leaves_shortcode() {
        let (result, out) = run("Hi :fox:", "0\n");
        assert_eq!(result, EmojiPromptResult::Corrected("Hi :fox:".to_string()));
        assert!(out.contains("keeping :fox: as-is"));
    }

    #[test]
    fn invalid_input_reprompts() {
        let (result, out) = run("Hi :fox:", "zzz\n99\n0\n");
        assert_eq!(result, EmojiPromptResult::Corrected("Hi :fox:".to_string()));
        assert_eq!(out.matches("Invalid choice").count(), 2);
    }

    #[test]
    fn abort_and_eof_abort() {
        assert_eq!(run("Hi :fox:", "a\n").0, EmojiPromptResult::Aborted);
        assert_eq!(run("Hi :fox:", "QUIT\n").0, EmojiPromptResult::Aborted);
        assert_eq!(run("Hi :fox:", "").0, EmojiPromptResult::Aborted);
    }
}
