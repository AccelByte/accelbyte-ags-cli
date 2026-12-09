//! Shared string transforms for naming, sanitization, and display formatting.

use std::collections::HashSet;
use std::sync::LazyLock;

use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use regex::Regex;

use ags_protocol::error::{RuntimeError, RuntimeErrorKind};

/// Characters that must be percent-encoded in URL path segments.
const PATH_SEGMENT_ENCODE: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

/// Regex matching ANSI CSI and OSC escape sequences.
static ANSI_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-9;]*[A-Za-z]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").unwrap()
});

static KEBAB_CONNECTORS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([a-z]{3})(by|for|from|with)([A-Z])").unwrap());

static KEBAB_LOWER_UPPER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").unwrap());

static KEBAB_ACRONYM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Z]+)([A-Z][a-z])").unwrap());

/// Acronym substitutions applied before the regex passes so that mixed-case
/// runs like "userIDs" lower-case cleanly to "user-ids" instead of "user-i-ds".
const ACRONYM_REPLACEMENTS: &[(&str, &str)] = &[
    ("IDs", "Ids"),
    ("URLs", "Urls"),
    ("APIs", "Apis"),
    ("QoS", "Qos"),
    ("S2S", "S2s"),
];

// ── Identifier Transforms ──

/// Convert CamelCase or snake_case to kebab-case.
pub fn to_kebab_case(name: &str) -> String {
    let mut s = name.replace('_', "-");
    for (from, to) in ACRONYM_REPLACEMENTS {
        s = s.replace(from, to);
    }

    s = KEBAB_CONNECTORS_RE
        .replace_all(&s, "${1}-${2}-${3}")
        .to_string();
    s = KEBAB_LOWER_UPPER_RE
        .replace_all(&s, "${1}-${2}")
        .to_string();
    s = KEBAB_ACRONYM_RE.replace_all(&s, "${1}-${2}").to_string();

    s.to_lowercase()
}

/// Convert a kebab-case identifier to space-separated words.
pub(crate) fn kebab_case_to_words(name: &str) -> String {
    name.replace('-', " ")
}

/// Capitalize the first character of a string, leaving the rest unchanged.
pub(crate) fn capitalize_first(string: &str) -> String {
    let mut characters = string.chars();
    match characters.next() {
        None => String::new(),
        Some(first) => {
            let upper: String = first.to_uppercase().collect();
            upper + characters.as_str()
        }
    }
}

// ── Word Transforms ──

/// Nouns whose trailing `s` is not a plural marker, so the heuristic below
/// would wrongly strip it (`qos` to `qo`, `status` to `statu`): acronyms
/// (`qos` = Quality of Service), proper nouns (`oculus`), singular nouns
/// ending in `us` (`status`), and resources that are one object under a
/// plural name (`settings`, so a success line reads "Updated settings").
/// Compared case-insensitively against the whole identifier, including
/// kebab-case resource names.
const UNCOUNTABLE: &[&str] = &["qos", "iap-oculus", "status", "settings"];

/// Plural endings after which `singularize` drops the whole "es" (`crashes`
/// gives `crash`), unless the word is in [`KEEPS_E_BEFORE_ES`]. Compared
/// case-insensitively.
const ES_AFTER_CH_SH_X: &[&str] = &["ches", "shes", "xes"];

/// Plurals ending in -ches, -shes or -xes whose singular itself ends in "e",
/// so they lose only the "s" (`caches` gives `cache`, not `cach`). Compared
/// case-insensitively against the last kebab-case word of the name.
///
/// When a bundled resource name ends in -ches, -shes or -xes, decide whether
/// its singular ends in "e": if so, add it to this list; otherwise add it to
/// the reviewed list `REVIEWED_LOSES_ES` in this file's tests. The test
/// `every_bundled_es_plural_is_reviewed` fails until one of the two holds it.
const KEEPS_E_BEFORE_ES: &[&str] = &[
    "caches",
    "niches",
    "avalanches",
    "headaches",
    "moustaches",
    "mustaches",
    "quiches",
];

/// Convert a plural noun to singular form.
pub(crate) fn singularize(name: &str) -> String {
    if UNCOUNTABLE
        .iter()
        .any(|word| word.eq_ignore_ascii_case(name))
    {
        return name.to_string();
    }
    let last_word = name.rsplit('-').next().unwrap_or(name);
    let keeps_e = KEEPS_E_BEFORE_ES
        .iter()
        .any(|word| word.eq_ignore_ascii_case(last_word));
    let lowercase = name.to_ascii_lowercase();
    if let Some(stem) = name.strip_suffix("ies") {
        format!("{stem}y")
    } else if ES_AFTER_CH_SH_X
        .iter()
        .any(|suffix| lowercase.ends_with(suffix))
    {
        // The suffix is ASCII, so slicing the original name by its byte
        // length lands on a char boundary and keeps the original casing.
        let dropped = if keeps_e { "s".len() } else { "es".len() };
        name[..name.len() - dropped].to_string()
    } else if let Some(stem) = name
        .strip_suffix("es")
        .filter(|s| s.ends_with("ss") || s.ends_with("us"))
    {
        // Only -sses and -uses (`passes`, `statuses`) lose "es". Other -ses
        // plurals (`releases`, `databases`) lose just the "s" below.
        stem.to_string()
    } else if let Some(stem) = name.strip_suffix('s').filter(|s| !s.ends_with('s')) {
        stem.to_string()
    } else {
        name.to_string()
    }
}

/// Return the plural form of a noun, or singularize if count is 1.
pub fn pluralize(noun: &str, count: usize) -> String {
    if count == 1 {
        return singularize(noun);
    }
    if noun.ends_with("sh")
        || noun.ends_with("ch")
        || noun.ends_with('x')
        || noun.ends_with('z')
        || noun.ends_with("ss")
        || noun.ends_with("us")
    {
        return format!("{noun}es");
    }
    if noun.ends_with('s') {
        return noun.to_string();
    }
    if let Some(stem) = noun.strip_suffix('y') {
        if let Some(c) = stem.chars().last() {
            if !"aeiou".contains(c) {
                return format!("{stem}ies");
            }
        }
    }
    format!("{noun}s")
}

/// Derive a display noun from a method name like "get-ban" -> "ban".
pub fn derive_noun_from_method(method_name: &str, resource_name: &str) -> String {
    if let Some(pos) = method_name.find('-') {
        let after = &method_name[pos + 1..];
        let first_word = after.split('-').next().unwrap_or("");
        if matches!(first_word, "by" | "for" | "with" | "from" | "of") {
            return kebab_case_to_words(resource_name);
        }
        if first_word == "my" {
            let rest = after.strip_prefix("my").unwrap_or(after);
            let rest = rest.strip_prefix('-').unwrap_or(rest);
            if rest.is_empty() {
                return kebab_case_to_words(resource_name);
            }
            return rest.replace('-', " ");
        }
        after.replace('-', " ")
    } else {
        kebab_case_to_words(resource_name)
    }
}

// ── Description And Display Helpers ──

/// Truncate summary text for list views.
pub fn truncate_summary(text: &str, max_len: usize) -> String {
    if text.len() <= max_len {
        return text.to_string();
    }
    format!("{}...", text[..max_len - 3].trim_end())
}

/// Draft a resource description from its method names.
pub(crate) fn draft_resource_description(resource: &str, method_names: &[&str]) -> String {
    let method_set: HashSet<&str> = method_names.iter().copied().collect();
    let resource_display = resource.replace('-', " ");

    let crud_verbs: HashSet<&str> = ["list", "create", "get", "update", "delete"]
        .into_iter()
        .collect();
    if method_set.intersection(&crud_verbs).count() >= 3 {
        return format!("Manage {resource_display}");
    }

    let read_only: HashSet<&str> = ["list", "get", "get-all", "list-all", "query"]
        .into_iter()
        .collect();
    if method_set.is_subset(&read_only) {
        return format!("Query {resource_display}");
    }

    if resource.ends_with("config") || resource.ends_with("configuration") {
        return format!("Configure {resource_display}");
    }

    let mut cap = resource_display.clone();
    if let Some(first) = cap.chars().next() {
        cap = format!(
            "{}{}",
            first.to_uppercase(),
            &resource_display[first.len_utf8()..]
        );
    }
    format!("{cap} operations")
}

/// Truncate display text to `max_len` bytes, appending "... (truncated)" if shortened.
pub fn truncate_display_text(body: &str, max_len: usize) -> String {
    if body.len() <= max_len {
        return body.to_string();
    }
    let mut boundary = max_len;
    while boundary > 0 && !body.is_char_boundary(boundary) {
        boundary -= 1;
    }
    format!("{}... (truncated)", &body[..boundary])
}

// ── Sanitization And Encoding ──

/// Validate and percent-encode a user-supplied value for use in a URL path segment.
pub fn encode_url_path_segment(value: &str, param_name: &str) -> Result<String, RuntimeError> {
    if value.is_empty() {
        return Err(RuntimeError {
            kind: RuntimeErrorKind::Validation,
            message: format!("Parameter '{param_name}' cannot be empty"),
            details: None,
            hint: Some(format!(
                "Provide a value for --{param_name}. Run with --help to see expected format."
            )),
            trace: None,
        });
    }
    if value.contains("..") {
        return Err(RuntimeError {
            kind: RuntimeErrorKind::Validation,
            message: "Invalid parameter value: path traversal ('..') is not allowed".to_string(),
            details: None,
            hint: None,
            trace: None,
        });
    }
    if value.contains('?') {
        return Err(RuntimeError {
            kind: RuntimeErrorKind::Validation,
            message: "Invalid parameter value: '?' is not allowed".to_string(),
            details: None,
            hint: None,
            trace: None,
        });
    }
    if value.contains('#') {
        return Err(RuntimeError {
            kind: RuntimeErrorKind::Validation,
            message: "Invalid parameter value: '#' is not allowed".to_string(),
            details: None,
            hint: None,
            trace: None,
        });
    }
    if value.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(RuntimeError {
            kind: RuntimeErrorKind::Validation,
            message: "Invalid parameter value: control characters are not allowed".to_string(),
            details: None,
            hint: None,
            trace: None,
        });
    }

    Ok(utf8_percent_encode(value, PATH_SEGMENT_ENCODE).to_string())
}

/// Error from [`read_stdin_line`] / [`read_line_from`].
#[derive(Debug)]
pub enum StdinLineError {
    /// IO failure reading from the input source.
    Io(std::io::Error),
    /// The line was empty (or whitespace/control-only) after sanitization.
    Empty,
}

impl std::fmt::Display for StdinLineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "Failed to read from stdin: {e}"),
            Self::Empty => write!(f, "Expected a value from stdin but got empty input"),
        }
    }
}

impl std::error::Error for StdinLineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Empty => None,
        }
    }
}

/// Read a single line from stdin, trimming whitespace and stripping terminal
/// control sequences. Returns [`StdinLineError::Empty`] if the result is empty
/// after sanitization.
///
/// This is the production entry point — tests should use [`read_line_from`]
/// with a `Cursor` to avoid touching real stdin.
pub fn read_stdin_line() -> Result<String, StdinLineError> {
    read_line_from(&mut std::io::stdin().lock())
}

/// Read a single line from a [`BufRead`] source, trimming whitespace and
/// stripping terminal control sequences. Returns [`StdinLineError::Empty`]
/// if the result is empty after sanitization.
///
/// Injectable-seam counterpart of [`read_stdin_line`] — tests pass a `Cursor`,
/// production passes `stdin().lock()`.
pub fn read_line_from(reader: &mut dyn std::io::BufRead) -> Result<String, StdinLineError> {
    let mut line = String::new();
    reader.read_line(&mut line).map_err(StdinLineError::Io)?;
    let value = strip_terminal_control_sequences(line.trim());
    if value.is_empty() {
        return Err(StdinLineError::Empty);
    }
    Ok(value)
}

/// Strip terminal control sequences and control characters from a string before display.
pub fn strip_terminal_control_sequences(value: &str) -> String {
    let without_ansi = ANSI_RE.replace_all(value, "");
    without_ansi
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || (c >= ' ' && c != '\x7f'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CamelCase operation IDs become kebab-case CLI method names.
    #[test]
    fn test_kebab_simple_camel() {
        assert_eq!(to_kebab_case("GetUsers"), "get-users");
        assert_eq!(to_kebab_case("CreateUser"), "create-user");
    }

    /// Consecutive uppercase like "IDs" or "URLs" is normalised before splitting.
    #[test]
    fn test_kebab_consecutive_uppercase() {
        assert_eq!(to_kebab_case("GetUserIDs"), "get-user-ids");
        assert_eq!(to_kebab_case("ListURLs"), "list-urls");
    }

    /// Known acronyms are kept as single segments in kebab output.
    #[test]
    fn test_kebab_acronyms() {
        assert_eq!(to_kebab_case("QoSRegions"), "qos-regions");
        assert_eq!(to_kebab_case("S2SToken"), "s2s-token");
    }

    /// Lowercase connector words get their own kebab segment.
    #[test]
    fn test_kebab_connector_words() {
        assert_eq!(to_kebab_case("getUserbyId"), "get-user-by-id");
        assert_eq!(to_kebab_case("listItemsforUser"), "list-items-for-user");
    }

    /// Digit-to-uppercase transitions insert a hyphen.
    #[test]
    fn test_kebab_digits() {
        assert_eq!(to_kebab_case("AdminV3"), "admin-v3");
    }

    /// Already-lowercase input passes through unchanged.
    #[test]
    fn test_kebab_already_lowercase() {
        assert_eq!(to_kebab_case("list"), "list");
    }

    /// snake_case names are converted to kebab-case.
    #[test]
    fn test_to_kebab_case_handles_snake_case() {
        assert_eq!(to_kebab_case("user_id"), "user-id");
        assert_eq!(to_kebab_case("client_id"), "client-id");
        assert_eq!(to_kebab_case("response_type"), "response-type");
    }

    /// Common English plurals reduce to singular.
    #[test]
    fn test_singularize() {
        assert_eq!(singularize("clients"), "client");
        assert_eq!(singularize("policies"), "policy");
        assert_eq!(singularize("statuses"), "status");
        assert_eq!(singularize("users"), "user");
        assert_eq!(singularize("access"), "access");
        assert_eq!(singularize("config"), "config");
    }

    /// Acronyms and proper nouns whose trailing `s` is not a plural marker are
    /// left intact (regression: `qos` was singularized to `qo`).
    #[test]
    fn test_singularize_leaves_uncountable_nouns_intact() {
        assert_eq!(singularize("qos"), "qos");
        assert_eq!(singularize("QoS"), "QoS");
        assert_eq!(singularize("iap-oculus"), "iap-oculus");
        assert_eq!(singularize("status"), "status");
        assert_eq!(singularize("settings"), "settings");
    }

    /// `status` and `settings` are kept whole for every service. Each resource
    /// listed below is one object per namespace (no ID in its paths), so its
    /// messages read "Settings not found" and "Updated settings", not
    /// "Setting ...". A new service with one of these resource names fails
    /// here, so its messages are checked on purpose rather than changed by
    /// accident.
    #[test]
    fn test_uncountable_resource_names_are_reviewed_per_service() {
        use crate::catalogue::Catalogue;

        let mut found: Vec<(String, String)> = Vec::new();
        for service in Catalogue::service_ids() {
            let schema = Catalogue::load_bundled(service)
                .unwrap_or_else(|e| panic!("bundled spec '{service}' must load: {e:?}"));
            for resource in &schema.resources {
                if matches!(resource.name.as_str(), "status" | "settings") {
                    found.push((service.to_string(), resource.name.clone()));
                }
            }
        }
        found.sort();
        assert_eq!(
            found,
            [
                ("amsinsights".to_string(), "settings".to_string()),
                ("amsinsights".to_string(), "status".to_string()),
                ("crashreporting".to_string(), "settings".to_string()),
            ]
        );
    }

    /// A plural ending in -ches, -shes or -xes drops the whole "es", so
    /// `crashes` names a `crash`, not a `crashe`.
    #[test]
    fn singularize_drops_es_after_ch_sh_and_x() {
        assert_eq!(singularize("crashes"), "crash");
        assert_eq!(singularize("matches"), "match");
        assert_eq!(singularize("wishes"), "wish");
        assert_eq!(singularize("boxes"), "box");
        assert_eq!(singularize("build-matches"), "build-match");
    }

    /// A word whose singular already ends in "e" keeps it, including when it
    /// is the last word of a kebab-case name, and -zes stays on the plain "s"
    /// rule.
    #[test]
    fn singularize_keeps_the_e_of_words_that_end_in_e() {
        assert_eq!(singularize("caches"), "cache");
        assert_eq!(singularize("niches"), "niche");
        assert_eq!(singularize("build-caches"), "build-cache");
        assert_eq!(singularize("sizes"), "size");
        assert_eq!(singularize("devices"), "device");
        assert_eq!(singularize("files"), "file");
        assert_eq!(singularize("images"), "image");
        assert_eq!(singularize("templates"), "template");
    }

    /// The -sses, -uses and plain "s" rules are unchanged by the -ches,
    /// -shes and -xes rule.
    #[test]
    fn singularize_keeps_sses_uses_and_plain_s_rules() {
        assert_eq!(singularize("classes"), "class");
        assert_eq!(singularize("addresses"), "address");
        assert_eq!(singularize("statuses"), "status");
        assert_eq!(singularize("users"), "user");
        assert_eq!(singularize("releases"), "release");
        assert_eq!(singularize("databases"), "database");
        assert_eq!(singularize("passes"), "pass");
    }

    /// The -ches, -shes and -xes rule ignores case, like the keep-e list and
    /// the uncountable list, and keeps the original casing of the stem.
    #[test]
    fn singularize_ignores_case_for_ch_sh_and_x() {
        assert_eq!(singularize("CRASHES"), "CRASH");
        assert_eq!(singularize("Build-Matches"), "Build-Match");
        assert_eq!(singularize("BOXES"), "BOX");
        assert_eq!(singularize("Build-CACHES"), "Build-CACHE");
    }

    /// Only the last kebab-case word is compared against the keep-e list, so
    /// an earlier word that happens to be on the list changes nothing.
    #[test]
    fn singularize_checks_only_the_last_kebab_word_against_keeps_e() {
        assert_eq!(singularize("caches-matches"), "caches-match");
        assert_eq!(singularize("matches-caches"), "matches-cache");
    }

    /// Plurals ending in -ches, -shes or -xes that have been reviewed and
    /// correctly lose the whole "es" (`crashes` gives `crash`). A word whose
    /// singular ends in "e" belongs in `KEEPS_E_BEFORE_ES` instead.
    const REVIEWED_LOSES_ES: &[&str] = &["crashes"];

    /// Return the `(service, resource)` pairs whose last kebab-case word ends
    /// in -ches, -shes or -xes (ignoring case) and is in neither
    /// `KEEPS_E_BEFORE_ES` nor `REVIEWED_LOSES_ES`.
    fn unreviewed_es_plurals<'a>(
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Vec<(&'a str, &'a str)> {
        pairs
            .into_iter()
            .filter(|(_, resource)| {
                let last_word = resource
                    .rsplit('-')
                    .next()
                    .unwrap_or(resource)
                    .to_ascii_lowercase();
                ES_AFTER_CH_SH_X
                    .iter()
                    .any(|suffix| last_word.ends_with(suffix))
                    && !KEEPS_E_BEFORE_ES
                        .iter()
                        .chain(REVIEWED_LOSES_ES)
                        .any(|word| word.eq_ignore_ascii_case(&last_word))
            })
            .collect()
    }

    /// A new -ches name is flagged until it is reviewed; a keep-e word and a
    /// plain "s" plural are not.
    #[test]
    fn unreviewed_es_plurals_flags_a_new_name() {
        let flagged =
            unreviewed_es_plurals([("iam", "cliches"), ("iam", "caches"), ("iam", "users")]);
        assert_eq!(flagged, vec![("iam", "cliches")]);
    }

    /// Every bundled resource name whose last kebab-case word ends in -ches,
    /// -shes or -xes has been reviewed: its last word is either in
    /// `KEEPS_E_BEFORE_ES` (keeps the "e") or in `REVIEWED_LOSES_ES` (loses
    /// "es"). Membership is exact on purpose, so each new name is a decision.
    #[test]
    fn every_bundled_es_plural_is_reviewed() {
        let schemas: Vec<(&str, ags_protocol::catalogue::ServiceSchema)> =
            crate::catalogue::Catalogue::service_ids()
                .map(|service| {
                    let schema = crate::catalogue::Catalogue::load_bundled(service).unwrap_or_else(
                        |error| panic!("bundled spec {service} must load: {}", error.message),
                    );
                    (service, schema)
                })
                .collect();
        assert!(
            !schemas.is_empty(),
            "no bundled services found; the guard would silently pass"
        );
        let pairs = schemas.iter().flat_map(|(service, schema)| {
            schema
                .resources
                .iter()
                .map(move |resource| (*service, resource.name.as_str()))
        });
        let unreviewed = unreviewed_es_plurals(pairs);
        assert!(
            unreviewed.is_empty(),
            "resource names ending in -ches, -shes or -xes have not been reviewed:\n{}\n\
             If the singular ends in \"e\", add the last word to KEEPS_E_BEFORE_ES; \
             otherwise add it to REVIEWED_LOSES_ES.",
            unreviewed
                .iter()
                .map(|(service, resource)| format!(
                    "  resource `{resource}` in service `{service}`"
                ))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    /// Count-aware pluralization returns singular for 1, plural otherwise.
    #[test]
    fn test_pluralize() {
        assert_eq!(pluralize("user", 0), "users");
        assert_eq!(pluralize("user", 1), "user");
        assert_eq!(pluralize("user", 2), "users");
        assert_eq!(pluralize("users", 3), "users");
        assert_eq!(pluralize("policy", 1), "policy");
        assert_eq!(pluralize("country", 2), "countries");
        assert_eq!(pluralize("policy", 2), "policies");
        assert_eq!(pluralize("key", 2), "keys");
        assert_eq!(pluralize("match", 2), "matches");
        assert_eq!(pluralize("status", 2), "statuses");
        assert_eq!(pluralize("batch", 2), "batches");
        assert_eq!(pluralize("box", 2), "boxes");
    }

    /// Kebab-case resource names are rendered with spaces when falling back to the resource name.
    #[test]
    fn test_derive_noun_from_method_strips_kebab_in_resource_fallback() {
        assert_eq!(
            derive_noun_from_method("list", "stat-config"),
            "stat config"
        );
        assert_eq!(
            derive_noun_from_method("get", "global-achievement"),
            "global achievement"
        );
        assert_eq!(
            derive_noun_from_method("list-by-user", "game-record"),
            "game record"
        );
    }

    /// The "-my" marker on /me endpoints is stripped.
    #[test]
    fn test_derive_noun_from_method_strips_my_prefix() {
        assert_eq!(
            derive_noun_from_method("get-my-info", "user-profile"),
            "info"
        );
        assert_eq!(
            derive_noun_from_method("update-my-zip-code", "user-profile"),
            "zip code"
        );
        assert_eq!(
            derive_noun_from_method("list-my-joined", "member"),
            "joined"
        );
        assert_eq!(
            derive_noun_from_method("get-my-rewards", "player-reward"),
            "rewards"
        );
    }

    /// Verb-only "-my" methods fall back to the resource name.
    #[test]
    fn test_derive_noun_from_method_verb_plus_my_falls_back_to_resource() {
        assert_eq!(
            derive_noun_from_method("subscribe-my", "notification-subscription"),
            "notification subscription"
        );
        assert_eq!(
            derive_noun_from_method("create-my", "user-profile"),
            "user profile"
        );
        assert_eq!(
            derive_noun_from_method("update-my", "user-profile"),
            "user profile"
        );
    }

    /// Short text within the limit passes through without truncation.
    #[test]
    fn test_truncate_summary_short() {
        assert_eq!(truncate_summary("hello", 10), "hello");
    }

    /// Text exceeding the limit is cut and suffixed with "...".
    #[test]
    fn test_truncate_summary_long() {
        assert_eq!(
            truncate_summary("this is a very long summary", 15),
            "this is a ve..."
        );
    }

    /// Resources with 3+ CRUD verbs get a "Manage" prefix.
    #[test]
    fn test_auto_draft_crud_resource() {
        assert_eq!(
            draft_resource_description("users", &["list", "create", "get", "update", "delete"]),
            "Manage users"
        );
    }

    /// Read-only resources get a "Query" prefix.
    #[test]
    fn test_auto_draft_read_only_resource() {
        assert_eq!(
            draft_resource_description("users", &["list", "get"]),
            "Query users"
        );
    }

    /// Resources ending in "config" get a "Configure" prefix.
    #[test]
    fn test_auto_draft_config_resource() {
        assert_eq!(
            draft_resource_description("session-config", &["get", "update"]),
            "Configure session config"
        );
    }

    /// Empty values are rejected with a message naming the parameter.
    #[test]
    fn test_rejects_empty_value() {
        let err = encode_url_path_segment("", "userId").unwrap_err();
        assert!(err.message.contains("userId"));
    }

    /// Alphanumeric values pass through without encoding.
    #[test]
    fn test_normal_value_unchanged() {
        assert_eq!(encode_url_path_segment("abc123", "id").unwrap(), "abc123");
    }

    /// UUIDs with hyphens are preserved.
    #[test]
    fn test_uuid_with_hyphens_preserved() {
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        assert_eq!(encode_url_path_segment(uuid, "id").unwrap(), uuid);
    }

    /// Underscores and dots are unreserved and pass through.
    #[test]
    fn test_underscores_and_dots_preserved() {
        assert_eq!(
            encode_url_path_segment("foo_bar.baz", "id").unwrap(),
            "foo_bar.baz"
        );
    }

    /// Forward slashes are percent-encoded.
    #[test]
    fn test_slashes_encoded() {
        let result = encode_url_path_segment("foo/bar", "id").unwrap();
        assert_eq!(result, "foo%2Fbar");
    }

    /// Spaces are percent-encoded.
    #[test]
    fn test_spaces_encoded() {
        let result = encode_url_path_segment("hello world", "id").unwrap();
        assert!(result.contains("%20"));
    }

    /// Path traversal sequences are rejected.
    #[test]
    fn test_rejects_path_traversal() {
        assert!(encode_url_path_segment("../../admin", "id").is_err());
        assert!(encode_url_path_segment("foo/../bar", "id").is_err());
    }

    /// A bare ".." is also rejected.
    #[test]
    fn test_rejects_single_dot_dot() {
        assert!(encode_url_path_segment("..", "id").is_err());
    }

    /// Question marks are rejected.
    #[test]
    fn test_rejects_question_mark() {
        assert!(encode_url_path_segment("foo?x=1", "id").is_err());
    }

    /// Hash characters are rejected.
    #[test]
    fn test_rejects_hash() {
        assert!(encode_url_path_segment("foo#bar", "id").is_err());
    }

    /// Null bytes are rejected.
    #[test]
    fn test_rejects_null_byte() {
        assert!(encode_url_path_segment("foo\x00bar", "id").is_err());
    }

    /// Control characters are rejected.
    #[test]
    fn test_rejects_control_chars() {
        assert!(encode_url_path_segment("foo\x01bar", "id").is_err());
        assert!(encode_url_path_segment("foo\x1fbar", "id").is_err());
    }

    /// DEL is rejected alongside other control characters.
    #[test]
    fn test_rejects_del() {
        assert!(encode_url_path_segment("foo\x7fbar", "id").is_err());
    }

    /// Printable ASCII text passes through unchanged.
    #[test]
    fn test_normal_text_unchanged() {
        let input = "Hello, world! 123 @#$%";
        assert_eq!(strip_terminal_control_sequences(input), input);
    }

    /// ANSI color escape sequences are stripped.
    #[test]
    fn test_strips_ansi_color_codes() {
        assert_eq!(
            strip_terminal_control_sequences("\x1b[31mred\x1b[0m"),
            "red"
        );
    }

    /// ANSI cursor movement sequences are stripped.
    #[test]
    fn test_strips_ansi_cursor_movement() {
        assert_eq!(strip_terminal_control_sequences("\x1b[2Aup two"), "up two");
    }

    /// OSC title-setting sequences are stripped.
    #[test]
    fn test_strips_osc_sequences() {
        assert_eq!(
            strip_terminal_control_sequences("\x1b]0;terminal title\x07hello"),
            "hello"
        );
    }

    /// Tabs and newlines are preserved while other control chars are removed.
    #[test]
    fn test_preserves_tabs_and_newlines() {
        assert_eq!(strip_terminal_control_sequences("a\tb\nc\r"), "a\tb\nc");
    }

    /// A lone trailing ESC (no following sequence) is removed, not left behind
    /// or allowed to swallow a following character.
    #[test]
    fn test_strips_lone_trailing_escape() {
        assert_eq!(strip_terminal_control_sequences("tail\x1b"), "tail");
    }

    /// Multibyte UTF-8 between escapes survives stripping.
    #[test]
    fn test_preserves_unicode_between_escapes() {
        assert_eq!(
            strip_terminal_control_sequences("\x1b[32m✔\x1b[0m done"),
            "✔ done"
        );
    }

    /// Display length capping respects UTF-8 boundaries.
    #[test]
    fn test_truncate_display_text_respects_utf8_boundaries() {
        assert_eq!(truncate_display_text("hello", 10), "hello");
        assert_eq!(
            truncate_display_text("hello world this is long", 10),
            "hello worl... (truncated)"
        );
        assert_eq!(
            truncate_display_text("cafe\u{301}", 4),
            "cafe... (truncated)"
        );
    }

    /// Empty strings must return empty without panicking.
    #[test]
    fn test_capitalize_first_empty() {
        assert_eq!(capitalize_first(""), "");
    }

    /// Lowercase first character must be uppercased while preserving the rest.
    #[test]
    fn test_capitalize_first_lowercase() {
        assert_eq!(capitalize_first("hello"), "Hello");
    }

    // ── read_line_from: shared stdin reader ──

    /// A normal line with a trailing newline trims correctly.
    #[test]
    fn test_read_line_from_trims_trailing_newline() {
        use std::io::Cursor;
        let mut reader = Cursor::new("secret-value\n");
        let result = read_line_from(&mut reader).expect("should succeed");
        assert_eq!(result, "secret-value");
    }

    /// Leading and trailing whitespace is trimmed.
    #[test]
    fn test_read_line_from_trims_whitespace() {
        use std::io::Cursor;
        let mut reader = Cursor::new("  spaced  \n");
        let result = read_line_from(&mut reader).expect("should succeed");
        assert_eq!(result, "spaced");
    }

    /// ANSI control sequences embedded in the value are stripped.
    #[test]
    fn test_read_line_from_strips_control_sequences() {
        use std::io::Cursor;
        let mut reader = Cursor::new("\x1b[31mred-value\x1b[0m\n");
        let result = read_line_from(&mut reader).expect("should succeed");
        assert_eq!(result, "red-value");
    }

    /// A line that is empty after trimming returns `StdinLineError::Empty`.
    #[test]
    fn test_read_line_from_empty_input_returns_error() {
        use std::io::Cursor;
        let mut reader = Cursor::new("\n");
        let err = read_line_from(&mut reader).expect_err("empty input should fail");
        assert!(matches!(err, StdinLineError::Empty));
    }

    /// A line that is only whitespace returns `StdinLineError::Empty`.
    #[test]
    fn test_read_line_from_whitespace_only_returns_error() {
        use std::io::Cursor;
        let mut reader = Cursor::new("   \n");
        let err = read_line_from(&mut reader).expect_err("whitespace-only should fail");
        assert!(matches!(err, StdinLineError::Empty));
    }

    /// EOF with no content returns `StdinLineError::Empty`.
    #[test]
    fn test_read_line_from_eof_returns_error() {
        use std::io::Cursor;
        let mut reader = Cursor::new("");
        let err = read_line_from(&mut reader).expect_err("EOF should fail");
        assert!(matches!(err, StdinLineError::Empty));
    }

    /// A line without a trailing newline (EOF-terminated) still returns the value.
    #[test]
    fn test_read_line_from_no_trailing_newline() {
        use std::io::Cursor;
        let mut reader = Cursor::new("no-newline");
        let result = read_line_from(&mut reader).expect("should succeed");
        assert_eq!(result, "no-newline");
    }
}
