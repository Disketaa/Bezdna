//! Offline experiment. A prior is not a language observation or a gate decision.
use std::collections::{BTreeMap, HashMap};

use super::language::LanguageHint;
use super::types::normalize_title;

#[derive(Debug, Clone, Default, PartialEq)]
struct LanguagePrior {
    language: Option<String>,
    confidence: f32,
    evidence_count: usize,
}

struct CatalogTrack<'a> {
    provider: &'a str,
    artist_id: &'a str,
    track_id: &'a str,
    title: &'a str,
    hint: &'a LanguageHint,
}

// Short names, mixed alphabets and transliterations are deliberately neutral.
// Script alone is never mapped to a language, and detector confidence is not
// interpreted as the probability of the recording's vocal language.
fn text_prior(text: &str) -> LanguagePrior {
    let letters: Vec<_> = text.chars().filter(|c| c.is_alphabetic()).collect();
    let latin = letters.iter().any(|c| c.is_ascii_alphabetic());
    let cyrillic = letters
        .iter()
        .any(|c| ('\u{0400}'..='\u{052f}').contains(c));
    if letters.len() < 20 || text.split_whitespace().count() < 4 || (latin && cyrillic) {
        return LanguagePrior::default();
    }
    match whatlang::detect(text) {
        Some(info) if info.confidence() >= 0.8 => LanguagePrior {
            language: Some(info.lang().code().to_owned()),
            confidence: 0.25,
            evidence_count: 1,
        },
        _ => LanguagePrior::default(),
    }
}

// A conservative title-family key excludes known alternate versions, including
// those for which the shared normalizer intentionally retains the version tag.
fn family(title: &str) -> String {
    let lower = title.to_lowercase();
    let mut end = lower.len();
    for marker in [" (", " [", " - "] {
        if let Some(i) = lower.find(marker) {
            end = end.min(i);
        }
    }
    normalize_title(&lower[..end])
}

fn catalog_prior(
    provider: &str,
    artist_id: &str,
    track_id: &str,
    title: &str,
    rows: &[CatalogTrack<'_>],
) -> LanguagePrior {
    if provider.is_empty()
        || artist_id.is_empty()
        || track_id.is_empty()
        || family(title).is_empty()
    {
        return LanguagePrior::default();
    }
    // One vote per title family. Conflicting versions do not become extra votes.
    let mut families: HashMap<String, Option<&str>> = HashMap::new();
    let target = family(title);
    for row in rows {
        if row.provider != provider || row.artist_id != artist_id || row.track_id == track_id {
            continue;
        }
        let name = family(row.title);
        if name.is_empty()
            || name == target
            || name
                .strip_prefix(&target)
                .is_some_and(|suffix| suffix.starts_with(' '))
            || target
                .strip_prefix(&name)
                .is_some_and(|suffix| suffix.starts_with(' '))
        {
            continue;
        }
        let Some(lang) = row.hint.known_language() else {
            continue;
        };
        families
            .entry(name)
            .and_modify(|existing| {
                if *existing != Some(lang) {
                    *existing = None;
                }
            })
            .or_insert(Some(lang));
    }
    let mut counts = BTreeMap::new();
    for lang in families.values().flatten() {
        *counts.entry(*lang).or_insert(0usize) += 1;
    }
    let total: usize = counts.values().sum();
    let Some((language, count)) = counts.iter().max_by_key(|(_, count)| *count) else {
        return LanguagePrior::default();
    };
    if total < 2 || *count * 4 < total * 3 {
        return LanguagePrior {
            evidence_count: total,
            ..LanguagePrior::default()
        };
    }
    LanguagePrior {
        language: Some((*language).to_owned()),
        confidence: 0.75 * (*count as f32 / total as f32),
        evidence_count: total,
    }
}

fn combined(signals: &[LanguagePrior]) -> LanguagePrior {
    let mut weights = BTreeMap::<&str, f32>::new();
    let mut count = 0;
    for signal in signals {
        if let Some(language) = signal.language.as_deref() {
            *weights.entry(language).or_default() += signal.confidence;
            count += signal.evidence_count;
        }
    }
    let mut ordered: Vec<_> = weights.into_iter().collect();
    ordered.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    let Some(&(language, weight)) = ordered.first() else {
        return LanguagePrior::default();
    };
    if ordered.get(1).is_some_and(|second| second.1 >= weight) {
        return LanguagePrior {
            evidence_count: count,
            ..LanguagePrior::default()
        };
    }
    LanguagePrior {
        language: Some(language.to_owned()),
        confidence: weight.min(1.0),
        evidence_count: count,
    }
}

#[cfg(test)]
mod evaluation;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_transliterated_and_mixed_names_are_neutral() {
        for value in [
            "Привет",
            "Hello",
            "Privet kak dela",
            "Hello привет mixed название song",
        ] {
            assert_eq!(text_prior(value).language, None, "{value}");
        }
    }

    #[test]
    fn alphabets_are_not_language_labels() {
        let ukrainian = text_prior("І знову ми побачимо наше прекрасне українське небо над землею");
        let russian = text_prior("Когда наступит утро мы увидим снова наше яркое солнце");
        let spanish =
            text_prior("Cuando llega la mañana podemos ver el cielo sobre nuestras casas");
        assert_ne!(ukrainian.language.as_deref(), Some("rus"));
        assert!(russian.language.is_none() || russian.language.as_deref() == Some("rus"));
        assert_ne!(spanish.language.as_deref(), Some("eng"));
    }

    #[test]
    fn catalog_excludes_target_versions_unknown_and_other_artists() {
        let en = LanguageHint::known("eng", 1.0);
        let ru = LanguageHint::known("rus", 1.0);
        let unknown = LanguageHint::unknown();
        let rows = [
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "1",
                title: "Song",
                hint: &en,
            },
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "2",
                title: "Song (Remix)",
                hint: &en,
            },
            CatalogTrack {
                provider: "y",
                artist_id: "b",
                track_id: "3",
                title: "Other",
                hint: &en,
            },
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "4",
                title: "Other",
                hint: &ru,
            },
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "5",
                title: "Next",
                hint: &unknown,
            },
        ];
        let p = catalog_prior("y", "a", "1", "Song", &rows);
        assert_eq!(p.evidence_count, 1);
        assert_eq!(p.language, None);
    }

    #[test]
    fn multilingual_catalog_remains_neutral() {
        let en = LanguageHint::known("eng", 1.0);
        let ru = LanguageHint::known("rus", 1.0);
        let rows = [
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "2",
                title: "First",
                hint: &en,
            },
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "3",
                title: "Second",
                hint: &ru,
            },
        ];
        assert_eq!(catalog_prior("y", "a", "1", "Target", &rows).language, None);
    }

    #[test]
    fn catalog_has_more_weight_and_requires_provider_identity() {
        let en = LanguageHint::known("eng", 1.0);
        let rows = [
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "2",
                title: "First",
                hint: &en,
            },
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "3",
                title: "Second",
                hint: &en,
            },
            CatalogTrack {
                provider: "y",
                artist_id: "a",
                track_id: "4",
                title: "Target remix",
                hint: &en,
            },
        ];
        let catalog = catalog_prior("y", "a", "1", "Target", &rows);
        assert_eq!(catalog.evidence_count, 2);
        assert_eq!(catalog.language.as_deref(), Some("eng"));
        assert_eq!(catalog_prior("y", "", "1", "Target", &rows).language, None);
        let opposing = LanguagePrior {
            language: Some("rus".into()),
            confidence: 0.25,
            evidence_count: 1,
        };
        assert_eq!(
            combined(&[opposing.clone(), opposing, catalog])
                .language
                .as_deref(),
            Some("eng")
        );
    }
}
