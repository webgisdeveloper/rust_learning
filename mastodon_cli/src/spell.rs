//! `spell` — US English spell check engine, tokenization, and dictionary management
//!
//! This module handles pre-post spell checking for Mastodon messages.
//! It includes:
//! - Smart tokenization (ignoring URLs, handles, hashtags, emojis, code/numbers, acronyms)
//! - US English (`en_US`) dictionary lookups (built-in wordlist + aspell + custom user dict)
//! - Aspell-backed validation/suggestions (handles affix expansion like `re- + mind = remind`)
//! - Edit-distance fallback suggestions (Levenshtein distance) when aspell is unavailable
//! - Personal dictionary persistence (`~/.config/mastodon_cli/dict.txt`)

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::format::levenshtein;

/// A misspelling warning containing the raw word and top suggestions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpellWarning {
    /// Misspelled word as typed in the message.
    pub word: String,
    /// Top suggestions for replacement (up to 3-5).
    pub suggestions: Vec<String>,
}

/// Built-in core US English dictionary wordlist.
/// Built-in list guarantees out-of-the-box spell checking works offline
/// without requiring system dictionary packages.
static BUILTIN_WORDS: &[&str] = &[
    // Common tech & domain words
    "mastodon", "rust", "cli", "api", "url", "http", "https", "json", "html", "tokio",
    "cargo", "github", "git", "linux", "unix", "async", "await", "blog", "post", "status",
    "image", "media", "server", "instance", "token", "auth", "login", "user", "username",
    "email", "account", "profile", "feed", "timeline", "toot", "boost", "favourite",
    "favorite", "reply", "thread", "message", "text", "file", "path", "code", "data",
    // Pronouns & Basic words
    "i", "me", "my", "myself", "we", "our", "ours", "ourselves", "you", "your", "yours",
    "yourself", "yourselves", "he", "him", "his", "himself", "she", "her", "hers",
    "herself", "it", "its", "itself", "they", "them", "their", "theirs", "themselves",
    "what", "which", "who", "whom", "this", "that", "these", "those", "am", "is", "are",
    "was", "were", "be", "been", "being", "have", "has", "had", "having", "do", "does",
    "did", "doing", "a", "an", "the", "and", "but", "if", "or", "because", "as", "until",
    "while", "of", "at", "by", "for", "with", "about", "against", "between", "into",
    "through", "during", "before", "after", "above", "below", "to", "from", "up", "down",
    "in", "out", "on", "off", "over", "under", "again", "further", "then", "once", "here",
    "there", "when", "where", "why", "how", "all", "any", "both", "each", "few", "more",
    "most", "other", "some", "such", "no", "nor", "not", "only", "own", "same", "so",
    "than", "too", "very", "can", "will", "just", "should", "now",
    // Common Verbs & Nouns
    "say", "says", "said", "saying", "make", "makes", "made", "making", "go", "goes",
    "went", "going", "gone", "take", "takes", "took", "taking", "taken", "come", "comes",
    "came", "coming", "see", "sees", "saw", "seeing", "seen", "know", "knows", "knew",
    "knowing", "known", "get", "gets", "got", "getting", "gotten", "give", "gives",
    "gave", "giving", "given", "find", "finds", "found", "finding", "think", "thinks",
    "thought", "thinking", "tell", "tells", "told", "telling", "become", "becomes",
    "became", "becoming", "show", "shows", "showed", "showing", "shown", "leave",
    "leaves", "left", "leaving", "feel", "feels", "felt", "feeling", "put", "puts",
    "putting", "bring", "brings", "brought", "bringing", "begin", "begins", "began",
    "beginning", "begun", "keep", "keeps", "kept", "keeping", "hold", "holds", "held",
    "holding", "write", "writes", "wrote", "writing", "written", "stand", "stands",
    "stood", "standing", "hear", "hears", "heard", "hearing", "let", "lets", "letting",
    "mean", "means", "meant", "meaning", "set", "sets", "setting", "meet", "meets",
    "met", "meeting", "run", "runs", "ran", "running", "pay", "pays", "paid", "paying",
    "sit", "sits", "sat", "sitting", "speak", "speaks", "spoke", "speaking", "spoken",
    "lie", "lies", "lay", "lying", "lain", "lead", "leads", "led", "leading", "read",
    "reads", "reading", "grow", "grows", "grew", "growing", "grown", "lose", "loses",
    "lost", "losing", "fall", "falls", "fell", "falling", "fallen", "send", "sends",
    "sent", "sending", "build", "builds", "built", "building", "understand",
    "understands", "understood", "understanding", "draw", "draws", "drew", "drawing",
    "drawn", "break", "breaks", "broke", "breaking", "broken", "spend", "spends",
    "spent", "spending", "cut", "cuts", "cutting", "rise", "rises", "rose", "rising",
    "risen", "drive", "drives", "drove", "driving", "driven", "buy", "buys", "bought",
    "buying", "wear", "wears", "wore", "wearing", "worn", "choose", "chooses", "chose",
    "choosing", "chosen", "hello", "world", "quick", "brown", "fox", "jumps", "lazy",
    "dog", "test", "testing", "checked", "checking", "checker", "good", "great", "awesome",
    "nice", "cool", "new", "old", "first", "last", "long", "short", "high", "low",
    "big", "small", "large", "little", "right", "wrong", "true", "false", "early", "late",
    "important", "public", "private", "simple", "complex", "easy", "hard", "best", "better",
    "worse", "worst", "today", "tomorrow", "yesterday", "now", "later", "soon", "always",
    "never", "sometimes", "often", "usually", "maybe", "please", "thanks", "thank",
    "welcome", "hi", "hey", "yes", "yeah", "nope", "ok", "okay", "fine", "sure",
];

/// Hash-set view of `BUILTIN_WORDS` for O(1) membership checks.
static BUILTIN_SET: OnceLock<HashSet<&'static str>> = OnceLock::new();

fn is_builtin_word(word: &str) -> bool {
    BUILTIN_SET
        .get_or_init(|| BUILTIN_WORDS.iter().copied().collect())
        .contains(word)
}

/// Lazy static initialized default spell checker.
static DEFAULT_CHECKER: OnceLock<SpellChecker> = OnceLock::new();

/// Cached aspell availability probe (`aspell dicts` succeeds).
static ASPELL_AVAILABLE: OnceLock<bool> = OnceLock::new();

/// Returns true if the `aspell` binary with an English dictionary is usable.
fn aspell_available() -> bool {
    *ASPELL_AVAILABLE.get_or_init(|| {
        std::process::Command::new("aspell")
            .arg("dicts")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

/// Batch-query aspell (`aspell -a --lang=en_US`) for multiple words in one process.
///
/// Returns a map of lowercased word -> `None` (aspell says correct, `*`)
/// or `Some(suggestions)` (misspelled; possibly empty when aspell has no ideas, `#`).
/// Returns an empty map when aspell is unavailable or the query fails (caller falls back).
fn aspell_batch(words: &[String]) -> HashMap<String, Option<Vec<String>>> {
    let mut out = HashMap::new();
    if words.is_empty() || !aspell_available() {
        return out;
    }
    let input = words.join("\n");
    let output = std::process::Command::new("aspell")
        .args(["-a", "--lang=en_US"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write as _;
            if let Some(stdin) = child.stdin.as_mut() {
                let _ = stdin.write_all(input.as_bytes());
            }
            child.wait_with_output()
        });
    let output = match output {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => return out,
    };
    // `aspell -a` emits one result line per input word (plus blank lines),
    // in order. Skip the `@(#) ...` header and blank lines, then zip back.
    let result_lines: Vec<&str> = output
        .lines()
        .filter(|l| {
            let t = l.trim();
            !t.is_empty() && !t.starts_with("@(#)")
        })
        .collect();
    for (word, line) in words.iter().zip(result_lines) {
        let t = line.trim();
        if t.starts_with('*') || t.starts_with('+') {
            out.insert(word.to_lowercase(), None);
        } else if t.starts_with('&') {
            let sugs = t
                .split_once(':')
                .map(|(_, rest)| {
                    rest.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            out.insert(word.to_lowercase(), Some(sugs));
        } else if t.starts_with('#') {
            out.insert(word.to_lowercase(), Some(Vec::new()));
        }
        // Unrecognized lines are omitted -> caller treats as fallback.
    }
    out
}

/// Spell checker holding valid dictionary words and custom user additions.
#[derive(Debug, Clone)]
pub(crate) struct SpellChecker {
    words: HashSet<String>,
}

impl SpellChecker {
    /// Create a new spell checker initialized with built-in US English words,
    /// system dictionaries (if present), and any custom user dictionary files.
    pub(crate) fn load(custom_dict: Option<&Path>) -> Self {
        let mut words: HashSet<String> = HashSet::new();

        // 1. Add built-in US English words
        for &w in BUILTIN_WORDS {
            words.insert(w.to_lowercase());
        }

        // 2. Try loading system dictionary files if available (/usr/share/hunspell/en_US.dic or /usr/share/dict/words)
        let system_dicts = [
            Path::new("/usr/share/hunspell/en_US.dic"),
            Path::new("/usr/share/dict/words"),
            Path::new("/usr/share/dict/american-english"),
        ];
        for dict_path in &system_dicts {
            if let Ok(content) = fs::read_to_string(dict_path) {
                for line in content.lines() {
                    let word = line.trim().split('/').next().unwrap_or("").trim();
                    if !word.is_empty() && word.chars().all(|c| c.is_alphabetic() || c == '\'') {
                        words.insert(word.to_lowercase());
                    }
                }
            }
        }

        // 3. Load default user personal dictionary (~/.config/mastodon_cli/dict.txt)
        if let Some(user_dict_path) = default_personal_dict_path()
            && let Ok(content) = fs::read_to_string(&user_dict_path)
        {
            for line in content.lines() {
                let word = line.trim();
                if !word.is_empty() {
                    words.insert(word.to_lowercase());
                }
            }
        }

        // 4. Load explicit custom dictionary if provided
        if let Some(path) = custom_dict
            && let Ok(content) = fs::read_to_string(path)
        {
            for line in content.lines() {
                let word = line.trim();
                if !word.is_empty() {
                    words.insert(word.to_lowercase());
                }
            }
        }

        SpellChecker { words }
    }

    /// Check if a word is recognized in the dictionary.
    ///
    /// Apostrophe forms are validated structurally so they work even when the
    /// full form is absent from the dictionary (e.g. hunspell lists "don't"
    /// literally, but a minimal wordlist may not):
    /// "don't" -> "do" + "not", "they're" -> "they" + "are", "user's" -> possessive.
    pub(crate) fn is_valid(&self, word: &str) -> bool {
        let lc = word.to_lowercase();
        if self.words.contains(&lc) {
            return true;
        }

        // "n't" contractions -> base word + "not" (e.g. "don't" -> "do" + "not")
        for suffix in ["n't", "'nt", "n’t", "’nt"] {
            if let Some(base) = word.strip_suffix(suffix) {
                if self.words.contains(&base.to_lowercase()) && self.words.contains("not") {
                    return true;
                }
                break; // fall through to generic apostrophe handling
            }
        }

        // Possessives ("user's") and other contractions ("they're", "we'll", "i'm")
        if let Some((base, tail)) = word.split_once(['\'', '’']) {
            let base_ok = self.words.contains(&base.to_lowercase());
            match tail {
                "s" | "" => return base_ok,
                "re" => return base_ok && self.words.contains("are"),
                "ll" => return base_ok && self.words.contains("will"),
                "ve" => return base_ok && self.words.contains("have"),
                "m" => return base_ok && self.words.contains("am"),
                _ => {}
            }
            // Fallback: de-apostrophed form ("dont") or the bare base word.
            return self.words.contains(&word.replace(['\'', '’'], "").to_lowercase()) || base_ok;
        }

        false
    }

    /// Generate replacement suggestions for a misspelled word via local
    /// Levenshtein search over the built-in + user wordlist (offline path).
    ///
    /// Aspell-backed suggestions are handled batched in `check_message`.
    pub(crate) fn suggest(&self, query: &str, limit: usize) -> Vec<String> {
        let query_lc = query.to_lowercase();
        let is_title_case = query
            .chars()
            .next()
            .map(|c| c.is_uppercase())
            .unwrap_or(false);

        let mut candidates: Vec<(usize, usize, usize, String)> = Vec::new();

        for dict_word in &self.words {
            // Quick length filter: skip words with length difference > 3
            let len_diff = dict_word.len().abs_diff(query_lc.len());
            if len_diff > 3 {
                continue;
            }

            let dist = levenshtein(&query_lc, dict_word);
            let is_builtin = is_builtin_word(dict_word.as_str());
            let freq_rank = if is_builtin { 0 } else { 1 };

            // Accept candidates with Levenshtein distance <= 2, or distance <= 3 for long words (> 6 chars)
            let max_allowed_dist = if query_lc.len() > 6 { 3 } else { 2 };

            if dist <= max_allowed_dist {
                candidates.push((dist, freq_rank, len_diff, dict_word.clone()));
            }
        }

        // Sort candidates:
        // 1. Edit distance (lower is better)
        // 2. Frequency rank (built-in common words preferred)
        // 3. Length difference (closer in length is better)
        // 4. Alphabetical
        candidates.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.cmp(&b.3))
        });

        candidates.dedup_by(|a, b| a.3 == b.3);

        candidates
            .into_iter()
            .take(limit)
            .map(|(_, _, _, word)| {
                if is_title_case {
                    capitalize(&word)
                } else {
                    word
                }
            })
            .collect()
    }
}



/// Returns the default personal dictionary path (`~/.config/mastodon_cli/dict.txt`).
pub(crate) fn default_personal_dict_path() -> Option<PathBuf> {
    if let Ok(home) = std::env::var("HOME") {
        Some(PathBuf::from(home).join(".config").join("mastodon_cli").join("dict.txt"))
    } else {
        None
    }
}

/// Appends a word to the user's personal dictionary.
pub(crate) fn add_word_to_personal_dict(word: &str, custom_path: Option<&Path>) -> io::Result<()> {
    let target_path = match custom_path {
        Some(p) => p.to_path_buf(),
        None => match default_personal_dict_path() {
            Some(p) => p,
            None => return Err(io::Error::new(io::ErrorKind::NotFound, "Home directory not found")),
        },
    };

    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&target_path)?;

    writeln!(file, "{}", word.trim().to_lowercase())?;
    Ok(())
}

/// Capitalizes the first letter of a string.
fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

/// Extracts cleaned words suitable for US English spell checking from a message.
///
/// Skips non-prose tokens:
/// - URLs (starts with http:// or https://)
/// - Handles (starts with @)
/// - Hashtags (starts with #)
/// - Emoji shortcodes (e.g. :rocket:)
/// - Digits/numbers (e.g. 123, v1.0)
/// - ALL_CAPS acronyms of length >= 2 (e.g. API, HTTP, CLI, JSON)
/// - Identifiers with code symbols (containing _, /, \, <, >)
pub(crate) fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();

    for raw_word in text.split_whitespace() {
        // Skip URLs
        if raw_word.starts_with("http://") || raw_word.starts_with("https://") || raw_word.starts_with("www.") {
            continue;
        }

        // Skip Handles (@user or @user@domain)
        if raw_word.starts_with('@') {
            continue;
        }

        // Skip Hashtags (#topic)
        if raw_word.starts_with('#') {
            continue;
        }

        // Skip Emoji Shortcodes (:shortcode:)
        if raw_word.starts_with(':') && raw_word.ends_with(':') && raw_word.len() > 2 {
            continue;
        }

        // Skip code symbols or path-like strings containing slashes, backticks, underscores
        if raw_word.contains('/') || raw_word.contains('\\') || raw_word.contains('`') || raw_word.contains('_') {
            continue;
        }

        // Clean surrounding punctuation (keep apostrophes for contractions)
        let cleaned = raw_word
            .trim_matches(|c: char| !c.is_alphabetic() && c != '\'');

        if cleaned.is_empty() {
            continue;
        }

        // Skip digits/numbers
        if cleaned.chars().any(|c| c.is_numeric()) {
            continue;
        }

        // Skip ALL_CAPS acronyms of length >= 2 (e.g. "API", "CLI", "HTTP", "POST")
        if cleaned.len() >= 2 && cleaned.chars().all(|c| c.is_uppercase() || !c.is_alphabetic()) {
            continue;
        }

        // Must contain at least one alphabetic character
        if !cleaned.chars().any(|c| c.is_alphabetic()) {
            continue;
        }

        tokens.push(cleaned.to_string());
    }

    tokens
}

/// Evaluates a message string for US English misspellings.
///
/// Two-stage: fast local allowlist (`BUILTIN_WORDS` + personal/custom dicts,
/// covering tech terms like `tokio` that aspell lacks) then a single batched
/// `aspell -a` call for the remainder so affix-derived words like `remind`
/// (`re- + mind`) are accepted. Falls back to local-only when aspell is missing.
///
/// Returns a list of `SpellWarning`s for any unrecognised words.
pub(crate) fn check_message(text: &str, custom_dict: Option<&Path>) -> Vec<SpellWarning> {
    // Borrow the cached default checker (no clone); only a custom dictionary
    // forces a fresh, owned load.
    let custom_checker;
    let checker: &SpellChecker = match custom_dict {
        Some(p) => {
            custom_checker = SpellChecker::load(Some(p));
            &custom_checker
        }
        None => DEFAULT_CHECKER.get_or_init(|| SpellChecker::load(None)),
    };

    let tokens = tokenize(text);

    // Stage 1: local allowlist miss (deduped, case-insensitive).
    let mut candidates: Vec<String> = Vec::new();
    for word in &tokens {
        if !checker.is_valid(word)
            && !candidates.iter().any(|w: &String| w.eq_ignore_ascii_case(word))
        {
            candidates.push(word.clone());
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }

    // Stage 2: one batched aspell query for all candidates.
    let aspell_results = aspell_batch(&candidates);
    let use_aspell = aspell_available() && !aspell_results.is_empty();

    let mut warnings = Vec::new();
    for word in candidates {
        let key = word.to_lowercase();
        if use_aspell {
            match aspell_results.get(&key) {
                Some(None) => continue, // aspell says correct (e.g. "remind")
                Some(Some(sugs)) if !sugs.is_empty() => {
                    warnings.push(SpellWarning {
                        word,
                        suggestions: sugs.iter().take(3).cloned().collect(),
                    });
                    continue;
                }
                // `Some(empty)` (no aspell ideas) or missing entry ->
                // keep warning with local Levenshtein suggestions.
                _ => {}
            }
        }
        warnings.push(SpellWarning {
            suggestions: checker.suggest(&word, 3),
            word,
        });
    }

    warnings
}

/// Result of interactive correction prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InteractiveResult {
    /// User confirmed or corrected the text.
    Corrected(String),
    /// User chose to abort the operation.
    Aborted,
}

/// Prompt user interactively in terminal mode for spell check corrections.
/// Returns the corrected message text or indicates an abort.
pub(crate) fn check_and_correct_interactively(
    message: &str,
    custom_dict: Option<&Path>,
) -> io::Result<InteractiveResult> {
    let stdin = io::stdin();
    let stderr = io::stderr();
    check_and_correct_with_io(message, custom_dict, stdin.lock(), stderr)
}

/// Core interactive spell check logic parameterized by input reader and output writer for testability.
pub(crate) fn check_and_correct_with_io<R: io::BufRead, W: io::Write>(
    message: &str,
    custom_dict: Option<&Path>,
    mut reader: R,
    mut writer: W,
) -> io::Result<InteractiveResult> {
    let warnings = check_message(message, custom_dict);
    if warnings.is_empty() {
        return Ok(InteractiveResult::Corrected(message.to_string()));
    }

    let mut corrected = message.to_string();

    for warning in &warnings {
        writeln!(
            writer,
            "\nwarning: misspelled word \"{}\" detected",
            warning.word
        )?;
        writeln!(writer, "Suggestions for \"{}\":", warning.word)?;
        writeln!(writer, "  0) Keep as-is \"{}\"", warning.word)?;

        for (i, sug) in warning.suggestions.iter().enumerate() {
            writeln!(writer, "  {}) Replace with \"{}\"", i + 1, sug)?;
        }
        writeln!(writer, "  r) Enter replacement word")?;
        writeln!(writer, "  i) Ignore & Add \"{}\" to personal dictionary", warning.word)?;
        writeln!(writer, "  a) Abort - exit without posting")?;

        let choice = loop {
            write!(
                writer,
                "Enter choice [0-{}, r, i, a]: ",
                warning.suggestions.len()
            )?;
            writer.flush()?;

            let mut input = String::new();
            let n = reader.read_line(&mut input)?;
            if n == 0 {
                // EOF / Ctrl-D
                writeln!(writer, "\nAborted. Message not posted.")?;
                return Ok(InteractiveResult::Aborted);
            }

            // Split an optional inline replacement off the verb:
            // "r Hi" -> ("r", Some("Hi")), bare "i" -> ("i", None).
            let (verb, inline) = match input.trim().split_once(' ') {
                Some((v, rest)) => (v, Some(rest.trim())),
                None => (input.trim(), None),
            };
            let inline = inline.filter(|s| !s.is_empty());

            match verb.to_ascii_lowercase().as_str() {
                "a" | "q" => {
                    writeln!(writer, "Aborted. Message not posted.")?;
                    return Ok(InteractiveResult::Aborted);
                }
                "i" => {
                    if let Err(e) = add_word_to_personal_dict(&warning.word, custom_dict) {
                        writeln!(writer, "Warning: failed to write to personal dictionary: {}", e)?;
                    } else {
                        writeln!(writer, " -> Added \"{}\" to personal dictionary", warning.word)?;
                    }
                    break Choice::Ignore;
                }
                "r" | "e" | "c" => {
                    let replacement = match inline {
                        Some(word) => Some(word.to_string()),
                        None => prompt_replacement_word(&mut reader, &mut writer)?,
                    };
                    match replacement {
                        Some(word) => break Choice::Replace(word),
                        None => return Ok(InteractiveResult::Aborted),
                    }
                }
                _ => match verb.parse::<usize>() {
                    Ok(0) => break Choice::Keep,
                    Ok(num) if num <= warning.suggestions.len() => {
                        break Choice::Replace(warning.suggestions[num - 1].clone());
                    }
                    _ => {
                        writeln!(
                            writer,
                            "Invalid choice. Please enter 0..{}, 'r' to enter replacement, 'i' to ignore/add, or 'a' to abort.",
                            warning.suggestions.len()
                        )?;
                        continue;
                    }
                },
            }
        };

        match choice {
            Choice::Keep | Choice::Ignore => {
                writeln!(writer, " -> keeping \"{}\" as-is", warning.word)?;
            }
            Choice::Replace(replacement) => {
                // Replace instances of misspelled word matching word boundary
                corrected = replace_word(&corrected, &warning.word, &replacement);
                writeln!(
                    writer,
                    " -> replaced \"{}\" with \"{}\"",
                    warning.word, replacement
                )?;
            }
        }
    }

    writeln!(writer, "\nFinal corrected message: {}", corrected)?;
    Ok(InteractiveResult::Corrected(corrected))
}

/// Prompts the user to enter a custom word to replace the misspelled word.
fn prompt_replacement_word<R: io::BufRead, W: io::Write>(
    reader: &mut R,
    writer: &mut W,
) -> io::Result<Option<String>> {
    loop {
        write!(writer, "Enter replacement word: ")?;
        writer.flush()?;

        let mut input = String::new();
        let n = reader.read_line(&mut input)?;
        if n == 0 {
            // EOF / Ctrl-D
            writeln!(writer, "\nAborted. Message not posted.")?;
            return Ok(None);
        }

        let trimmed = input.trim();
        if trimmed.is_empty() {
            writeln!(writer, "Replacement word cannot be empty. Please enter a valid word.")?;
            continue;
        }

        return Ok(Some(trimmed.to_string()));
    }
}

enum Choice {
    Keep,
    Ignore,
    Replace(String),
}

/// Replaces whole instances of `target` word with `replacement` in `text`.
fn replace_word(text: &str, target: &str, replacement: &str) -> String {
    let mut result = String::new();
    let mut remaining = text;

    while let Some(idx) = remaining.find(target) {
        let before = &remaining[..idx];
        let after = &remaining[idx + target.len()..];

        // Check word boundaries before and after target
        let char_before = before.chars().next_back();
        let char_after = after.chars().next();

        let is_start_boundary = char_before.map(|c| !c.is_alphanumeric()).unwrap_or(true);
        let is_end_boundary = char_after.map(|c| !c.is_alphanumeric()).unwrap_or(true);

        if is_start_boundary && is_end_boundary {
            result.push_str(before);
            result.push_str(replacement);
            remaining = after;
        } else {
            result.push_str(&remaining[..idx + target.len()]);
            remaining = after;
        }
    }

    result.push_str(remaining);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tokenization_ignores_urls_handles_hashtags_emojis() {
        let msg = "Helo world! Visit https://example.com or email @alice@mastodon.social with #rustlang :rocket: and API v1.0";
        let words: Vec<String> = tokenize(msg);

        assert!(words.contains(&"Helo".to_string()));
        assert!(words.contains(&"world".to_string()));
        assert!(!words.contains(&"https://example.com".to_string()));
        assert!(!words.contains(&"@alice@mastodon.social".to_string()));
        assert!(!words.contains(&"#rustlang".to_string()));
        assert!(!words.contains(&":rocket:".to_string()));
        assert!(!words.contains(&"API".to_string()));
        assert!(!words.contains(&"v1.0".to_string()));
    }

    #[test]
    fn test_checker_validates_known_words() {
        let checker = SpellChecker::load(None);
        assert!(checker.is_valid("hello"));
        assert!(checker.is_valid("world"));
        assert!(checker.is_valid("rust"));
        assert!(checker.is_valid("mastodon"));
        assert!(!checker.is_valid("helo"));
        assert!(!checker.is_valid("roket"));
    }

    #[test]
    fn test_suggests_corrections() {
        let checker = SpellChecker::load(None);
        let suggestions = checker.suggest("Helo", 3);
        assert!(suggestions.contains(&"Hello".to_string()) || suggestions.contains(&"help".to_string()) || suggestions.contains(&"Help".to_string()));
    }

    #[test]
    fn test_check_message_detects_misspellings() {
        let warnings = check_message("Helo world this is a testt", None);
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0].word, "Helo");
        assert_eq!(warnings[1].word, "testt");
    }

    #[test]
    fn test_word_replacement_respects_boundaries() {
        let original = "Helo world! Helo again.";
        let replaced = replace_word(original, "Helo", "Hello");
        assert_eq!(replaced, "Hello world! Hello again.");
    }

    #[test]
    fn test_custom_dictionary_loading() {
        let temp_dir = std::env::temp_dir();
        let dict_path = temp_dir.join("test_custom_dict.txt");
        fs::write(&dict_path, "customword\nanothertest\n").unwrap();

        let checker = SpellChecker::load(Some(&dict_path));
        assert!(checker.is_valid("customword"));
        assert!(checker.is_valid("anothertest"));
        let _ = fs::remove_file(dict_path);
    }

    #[test]
    fn test_contractions_and_possessives() {
        let checker = SpellChecker::load(None);
        assert!(checker.is_valid("don't"));
        assert!(checker.is_valid("user's"));
        assert!(checker.is_valid("it's"));
    }

    #[test]
    fn test_interactive_correction_flows() {
        // (stdin, exact expected result ("" = any replacement), output fragments)
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "r\nBonjour\n",
                "Bonjour world!",
                &[
                    "r) Enter replacement word",
                    "Enter replacement word: ",
                    "-> replaced \"Helo\" with \"Bonjour\"",
                ],
            ),
            ("r Hi\n", "Hi world!", &["-> replaced \"Helo\" with \"Hi\""]),
            (
                "r\n\nGreetings\n",
                "Greetings world!",
                &["Replacement word cannot be empty. Please enter a valid word."],
            ),
            // Numbered choice: replaces with the top-ranked suggestion.
            ("1\n", "", &["-> replaced"]),
        ];
        for (input, expected, fragments) in cases {
            let mut output = Vec::new();
            let res =
                check_and_correct_with_io("Helo world!", None, input.as_bytes(), &mut output)
                    .unwrap();
            let result = match res {
                InteractiveResult::Corrected(text) => text,
                InteractiveResult::Aborted => panic!("unexpected abort"),
            };
            if expected.is_empty() {
                assert_ne!(result, "Helo world!", "input={input:?}");
                assert!(result.ends_with(" world!"), "input={input:?} -> {result:?}");
            } else {
                assert_eq!(result, *expected, "input={input:?}");
            }
            let out = String::from_utf8(output).unwrap();
            for fragment in fragments.iter() {
                assert!(out.contains(fragment), "input={input:?} missing {fragment:?}");
            }
        }
    }

    #[test]
    fn test_interactive_correction_abort() {
        let abort_cases = ["a\n", "q\n", ""];
        for input in abort_cases {
            let mut output = Vec::new();
            let res =
                check_and_correct_with_io("Helo world!", None, input.as_bytes(), &mut output)
                    .unwrap();
            assert_eq!(res, InteractiveResult::Aborted, "input={input:?}");
            let out = String::from_utf8(output).unwrap();
            assert!(out.contains("Aborted. Message not posted."));
        }
    }
}

