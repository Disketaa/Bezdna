//! Genre normalization and classification.
//!
//! Raw genre/tag strings arrive from SoundCloud (`genre`, `tag_list`),
//! ListenBrainz and MusicBrainz. They mix real genres with moods, descriptive
//! words and arbitrary uploader tags. This module normalizes aliases and
//! capitalization, filters out non-genre noise, and preserves specific
//! subgenres (Breakcore, Dark Ambient, Industrial Ambient, IDM, Jungle, Glitch).

/** Canonical display names for common aliases (key is lowercase). */
fn alias_map() -> &'static [(&'static str, &'static str)] {
    &[
        ("dnb", "Drum & Bass"),
        ("d&b", "Drum & Bass"),
        ("drum & bass", "Drum & Bass"),
        ("drum n bass", "Drum & Bass"),
        ("drum and bass", "Drum & Bass"),
        ("atmospheric drum and bass", "Atmospheric Drum and Bass"),
        ("electronics", "Electronic"),
        ("rnb", "R&B"),
        ("r&b", "R&B"),
        ("r'n'b", "R&B"),
        ("rhythm and blues", "R&B"),
        ("edm", "EDM"),
        ("edmgenre", "EDM"),
        ("hyperpopgenre", "Hyperpop"),
        ("jungle", "Jungle"),
        ("atmospheric jungle", "Atmospheric Jungle"),
        ("ambientgenre", "Ambient"),
        ("ukgaragegenre", "UK Garage"),
        ("rusrap", "Russian Rap"),
        ("ruspop", "Russian Pop"),
        ("rusrock", "Russian Rock"),
        ("local-indie", "Local Indie"),
        ("breakbeatgenre", "Breakbeat"),
        ("russian rap", "Russian Rap"),
        ("foreignrap", "Rap"),
        ("foreign rap", "Rap"),
        /* Thematic categories. These contain the noise word "video"/"game",
        so they must be resolved as whole compound tags before token
        filtering (see `normalize_genre`). */
        ("video game", "Video Game"),
        ("videogame", "Video Game"),
        ("video game music", "Video Game"),
        ("video game soundtrack", "Video Game"),
        ("game soundtrack", "Game Soundtrack"),
        ("original soundtrack", "Soundtrack"),
        ("soundtrack", "Soundtrack"),
        ("idm", "IDM"),
        ("ambient", "Ambient"),
        ("dark ambient", "Dark Ambient"),
        ("industrial ambient", "Industrial Ambient"),
        ("breakcore", "Breakcore"),
        ("glitch", "Glitch"),
        ("house", "House"),
        ("techno", "Techno"),
        ("trance", "Trance"),
        ("dubstep", "Dubstep"),
        ("riddim", "Riddim"),
        ("hardcore", "Hardcore"),
        ("uk hardcore", "UK Hardcore"),
        ("gabber", "Gabber"),
        ("speedcore", "Speedcore"),
        ("terrorcore", "Terrorcore"),
        ("frenchcore", "Frenchcore"),
        ("hardstyle", "Hardstyle"),
        ("drill", "Drill"),
        ("phonk", "Phonk"),
        ("synthwave", "Synthwave"),
        ("vaporwave", "Vaporwave"),
        ("lo-fi", "Lo-Fi"),
        ("lofi", "Lo-Fi"),
        ("chillout", "Chillout"),
        ("downtempo", "Downtempo"),
        ("trip hop", "Trip Hop"),
        ("trip-hop", "Trip Hop"),
        ("industrial", "Industrial"),
        ("noise", "Noise"),
        ("power electronics", "Power Electronics"),
        ("neofolk", "Neofolk"),
        ("martial industrial", "Martial Industrial"),
        ("dark jazz", "Dark Jazz"),
        ("doom jazz", "Doom Jazz"),
        ("illbient", "Illbient"),
        ("ambient techno", "Ambient Techno"),
        ("electronica", "Electronica"),
        ("experimental", "Experimental"),
        ("avant-garde", "Avant-Garde"),
        ("free improvisation", "Free Improvisation"),
        ("field recording", "Field Recording"),
        ("drone", "Drone"),
        ("psychedelic", "Psychedelic"),
        ("hard trance", "Hard Trance"),
        ("goa trance", "Goa Trance"),
        ("psytrance", "Psytrance"),
        ("breakbeat", "Breakbeat"),
        ("big beat", "Big Beat"),
        ("nu skool breaks", "Nu Skool Breaks"),
        ("electro", "Electro"),
        ("acid house", "Acid House"),
        ("deep house", "Deep House"),
        ("tech house", "Tech House"),
        ("progressive house", "Progressive House"),
        ("garage", "Garage"),
        ("uk garage", "UK Garage"),
        ("2-step", "2-Step"),
        ("footwork", "Footwork"),
        ("juke", "Juke"),
        ("ghetto house", "Ghetto House"),
        ("ambient house", "Ambient House"),
        ("world", "World"),
        ("new age", "New Age"),
        ("spoken word", "Spoken Word"),
    ]
}

/** Words that describe moods, uploads or generic descriptors rather than a
musical genre. Matched as whole tokens (lowercased) or as substrings for a
few multi-word phrases. */
fn noise_tokens() -> &'static [&'static str] {
    &[
        "official",
        "audio",
        "video",
        "lyrics",
        "lyric",
        "hd",
        "hq",
        "4k",
        "1080p",
        "320k",
        "remaster",
        "remastered",
        "explicit",
        "clean",
        "radio edit",
        "album version",
        "original mix",
        "extended mix",
        "extended",
        "feat",
        "ft",
        "featuring",
        "free download",
        "download",
        "out now",
        "premiere",
        "premier",
        "unreleased",
        "demo",
        "snippet",
        "teaser",
        "preview",
        "mashup",
        "bootleg",
        "flip",
        "vip",
        "remix",
        "mix",
        "megamix",
        "dj set",
        "dj mix",
        "continuous mix",
        "full album",
        "compilation",
        "playlist",
        "live",
        "live session",
        "set",
        "producer",
        "type beat",
        "beat",
        "beats",
        "instrumental",
        "cover",
        "tribute",
        "sped up",
        "speed up",
        "slowed",
        "reverb",
        "8d",
        "nightcore",
        "daycore",
        "follow",
        "support",
        "subscribe",
        "comment",
        "share",
        "like",
        "vibes",
        "vibe",
        "chill",
        "good",
        "bad",
        "hot",
        "fire",
        "love",
        "summer",
        "winter",
        "spring",
        "autumn",
        "fall",
        "night",
        "day",
        "morning",
        "feel",
        "feeling",
        "mood",
        "style",
        "sound",
        "sounds",
        "music",
        "song",
        "track",
        "tune",
        "jam",
        "banger",
        "new",
        "old",
        "classic",
        "best",
        "top",
        "hits",
        "hit",
    ]
}

fn find_alias(lower: &str) -> Option<&'static str> {
    alias_map()
        .iter()
        .find(|(k, _)| *k == lower)
        .map(|(_, v)| *v)
}

/** Collapse all whitespace runs into single spaces. */
fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/** Returns true when the lowercased tag contains a noise word or phrase. */
fn is_noise_lower(lower: &str) -> bool {
    // Reject anything containing a noise phrase (e.g. "free download").
    for noise in noise_tokens() {
        if noise.contains(' ') && lower.contains(noise) {
            return true;
        }
    }
    /* Reject when any whitespace-separated token is a noise word. Known aliases
    are resolved before this check, so real genres like "Big Beat" survive. */
    lower.split_whitespace().any(|token| {
        noise_tokens()
            .iter()
            .any(|n| !n.contains(' ') && *n == token)
    })
}

fn is_genre_like_lower(lower: &str) -> bool {
    if lower.is_empty() || lower.len() > 32 {
        return false;
    }
    if find_alias(lower).is_some() {
        return true;
    }
    if is_noise_lower(lower) || is_catalog_descriptor(lower) {
        return false;
    }
    // Reject strings that are purely digits/punctuation.
    if !lower.chars().any(|c| c.is_alphabetic()) {
        return false;
    }
    // Reject very long descriptive phrases (likely uploader prose).
    if lower.split_whitespace().count() > 3 {
        return false;
    }
    true
}

fn is_catalog_descriptor(tag: &str) -> bool {
    let number = tag
        .strip_suffix("bpm")
        .or_else(|| tag.strip_prefix("bpm"))
        .map(|value| value.trim_matches(|c: char| c.is_whitespace() || c == ':' || c == '='));
    number.is_some_and(|value| value.parse::<f64>().is_ok())
        || tag.starts_with("time signature ")
        || tag.starts_with("time signature:")
        || tag.starts_with("meter:")
        || tag.starts_with("metre:")
        || tag.starts_with("language:")
        || tag.ends_with(" language")
        || matches!(
            tag,
            "bpm"
                | "meter"
                | "metre"
                | "time signature"
                | "english"
                | "russian"
                | "french"
                | "german"
                | "spanish"
                | "japanese"
                | "korean"
                | "chinese"
                | "portuguese"
                | "italian"
                | "single"
                | "album"
                | "ep"
                | "lp"
                | "mixtape"
        )
}

/** Returns true when `tag` looks like a musical genre rather than a mood,
descriptive word or arbitrary uploader tag. */
pub fn is_genre_like(tag: &str) -> bool {
    let lower = collapse_whitespace(&tag.to_lowercase());
    is_genre_like_lower(&lower)
}

/// Normalize a single raw genre/tag string to a canonical display name, or
/// `None` when it is not genre-like.
/// A formatted label can still be unverified; use the recommendation taxonomy
/// to decide whether it can contribute genre evidence.
///
/// Order matters: known compound tags and aliases are resolved before
/// individual words are checked against [`noise_tokens`]. This keeps tags like
/// "video game" (which contains the noise word "video") while still rejecting
/// "official music video".
pub fn normalize_genre(raw: &str) -> Option<String> {
    // 1. Lowercase. 2. Collapse whitespace.
    let lower = collapse_whitespace(&raw.to_lowercase());
    if lower.is_empty() {
        return None;
    }
    // 3. Known compound tags and aliases.
    if let Some(canonical) = find_alias(&lower) {
        return Some(canonical.to_string());
    }
    // 4. Known genres. 5. Noise-token filtering.
    if !is_genre_like_lower(&lower) {
        return None;
    }
    Some(title_case(&lower))
}

/** Normalize an iterator of raw genre/tag strings into a de-duplicated,
case-insensitively unique list of canonical genre names, preserving order. */
pub fn normalize_genres<I>(raw: I) -> Vec<String>
where
    I: IntoIterator<Item = String>,
{
    let mut out: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for item in raw {
        if let Some(genre) = normalize_genre(&item) {
            let key = genre.to_lowercase();
            if seen.insert(key) {
                out.push(genre);
            }
        }
    }
    out
}

pub(crate) fn merge_raw_tags(tags: &mut Vec<String>, incoming: &[String]) {
    for tag in incoming {
        if !tags.contains(tag) {
            tags.push(tag.clone());
        }
    }
}

/** Split a SoundCloud `tag_list` (space-, comma-, or double-quote-delimited) into raw tags. */
pub fn split_tag_list(tag_list: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut in_quotes = false;

    for ch in tag_list.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            if !in_quotes {
                let trimmed = buf.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
                buf.clear();
            }
        } else if !in_quotes && (ch == ',' || ch.is_whitespace()) {
            let trimmed = buf.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
            buf.clear();
        } else {
            buf.push(ch);
        }
    }
    let trimmed = buf.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    out
}

fn title_case(lower: &str) -> String {
    let mut out = String::with_capacity(lower.len());
    let mut capitalize_next = true;
    for ch in lower.chars() {
        if capitalize_next && ch.is_alphabetic() {
            out.extend(ch.to_uppercase());
            capitalize_next = false;
        } else {
            out.push(ch);
        }
        if ch == ' ' || ch == '-' {
            capitalize_next = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_aliases_and_capitalization() {
        assert_eq!(normalize_genre("dnb").as_deref(), Some("Drum & Bass"));
        assert_eq!(normalize_genre("  IDM ").as_deref(), Some("IDM"));
        assert_eq!(
            normalize_genre("industrial ambient").as_deref(),
            Some("Industrial Ambient")
        );
        assert_eq!(normalize_genre("breakcore").as_deref(), Some("Breakcore"));
    }

    #[test]
    fn normalizes_yandex_genre_ids() {
        for (raw, expected) in [
            ("electronics", "Electronic"),
            ("Rnb", "R&B"),
            ("rnb", "R&B"),
            ("R&B", "R&B"),
            ("Rhythm and Blues", "R&B"),
            ("edmgenre", "EDM"),
            ("hyperpopgenre", "Hyperpop"),
            ("ambientgenre", "Ambient"),
            ("ukgaragegenre", "UK Garage"),
            ("dnb", "Drum & Bass"),
            ("rusrap", "Russian Rap"),
            ("rusrock", "Russian Rock"),
            ("ruspop", "Russian Pop"),
            ("local-indie", "Local Indie"),
            ("videogame", "Video Game"),
            ("breakbeatgenre", "Breakbeat"),
            ("foreignrap", "Rap"),
        ] {
            assert_eq!(normalize_genre(raw).as_deref(), Some(expected), "{raw}");
        }
    }

    /** Test A — compound thematic tags survive noise filtering, while
    uploader noise such as "official music video" is still rejected. */
    #[test]
    fn recognizes_compound_tags_before_noise_filtering() {
        assert_eq!(normalize_genre("video game").as_deref(), Some("Video Game"));
        assert_eq!(
            normalize_genre("video game music").as_deref(),
            Some("Video Game")
        );
        assert_eq!(
            normalize_genre("video game soundtrack").as_deref(),
            Some("Video Game")
        );
        assert_eq!(
            normalize_genre("  Video   Game  ").as_deref(),
            Some("Video Game")
        );
        assert_eq!(
            normalize_genre("game soundtrack").as_deref(),
            Some("Game Soundtrack")
        );
        assert_eq!(
            normalize_genre("original soundtrack").as_deref(),
            Some("Soundtrack")
        );
        assert_eq!(
            normalize_genre("dark ambient").as_deref(),
            Some("Dark Ambient")
        );
        assert_eq!(
            normalize_genre("atmospheric jungle").as_deref(),
            Some("Atmospheric Jungle")
        );
        assert_eq!(normalize_genre("official music video"), None);
    }

    #[test]
    fn rejects_moods_and_uploader_noise() {
        assert_eq!(normalize_genre("chill vibes"), None);
        assert_eq!(normalize_genre("official audio"), None);
        assert_eq!(normalize_genre("free download"), None);
        assert_eq!(normalize_genre("summer mix 2024"), None);
        assert_eq!(normalize_genre(""), None);
    }

    #[test]
    fn rejects_catalog_descriptors_in_genre_metadata() {
        for descriptor in [
            "128 BPM",
            "bpm: 120.5",
            "4/4",
            "time signature: 6/8",
            "meter: 3/4",
            "English",
            "language: Russian",
            "EP",
            "single",
            "album",
        ] {
            assert_eq!(normalize_genre(descriptor), None, "{descriptor}");
        }
    }

    #[test]
    fn preserves_specific_subgenres() {
        for g in [
            "Breakcore",
            "Dark Ambient",
            "Industrial Ambient",
            "IDM",
            "Jungle",
            "Glitch",
        ] {
            assert!(is_genre_like(g), "{g} should be genre-like");
            assert_eq!(normalize_genre(g).as_deref(), Some(g));
        }
    }

    #[test]
    fn normalizes_enriched_microgenres_without_filtering_unknown_genres() {
        let cases = [
            ("atmospheric drum and bass", "Atmospheric Drum and Bass"),
            ("breakcore", "Breakcore"),
            ("jungle", "Jungle"),
            ("happy hardcore", "Happy Hardcore"),
            ("uk hardcore", "UK Hardcore"),
            ("digital hardcore", "Digital Hardcore"),
            ("footwork", "Footwork"),
            ("juke", "Juke"),
            ("acidcore", "Acidcore"),
            ("digicore", "Digicore"),
            ("deconstructed club", "Deconstructed Club"),
            ("emo rap", "Emo Rap"),
            ("obscure microgenre", "Obscure Microgenre"),
        ];
        for (raw, expected) in cases {
            assert!(is_genre_like(raw), "{raw} should be genre-like");
            assert_eq!(normalize_genre(raw).as_deref(), Some(expected));
        }

        let tags = ["official audio", "chill vibes", "free download", "2024"];
        for tag in tags {
            assert!(!is_genre_like(tag), "{tag} should be rejected");
            assert_eq!(normalize_genre(tag), None);
        }
        assert_eq!(
            normalize_genres(
                [
                    "atmospheric drum and bass",
                    "  ATMOSPHERIC   DRUM AND BASS  ",
                    "official audio",
                    "uk hardcore"
                ]
                .into_iter()
                .map(str::to_string)
            ),
            vec!["Atmospheric Drum and Bass", "UK Hardcore"]
        );
    }

    #[test]
    fn deduplicates_case_insensitively() {
        let genres = normalize_genres(vec![
            "idm".to_string(),
            "IDM".to_string(),
            "breakcore".to_string(),
        ]);
        assert_eq!(genres, vec!["IDM".to_string(), "Breakcore".to_string()]);
    }

    #[test]
    fn splits_tag_lists() {
        let tags = split_tag_list("breakcore idm, dark ambient");
        assert_eq!(tags.len(), 4);
        assert!(tags.contains(&"breakcore".to_string()));

        let quoted = split_tag_list(r#"breakcore "dark ambient" "drum and bass""#);
        assert_eq!(
            quoted,
            vec![
                "breakcore".to_string(),
                "dark ambient".to_string(),
                "drum and bass".to_string()
            ]
        );
    }
}
