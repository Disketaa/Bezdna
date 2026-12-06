/*! Genre Intelligence: broad vs microgenre hierarchy, alias normalization,
multi-genre & artist-genre support, and missing-genre tolerance. */

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::genre::normalize_genre;
use crate::recommendations::intelligence::timescale::MultiTimescaleProfile;
use crate::recommendations::models::TrackIdentity;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenreLevel {
    Broad,
    Micro,
    Thematic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifiedGenre {
    pub name: String,
    pub level: GenreLevel,
    pub parent_broad: Option<String>,
}

/** Maps known microgenres to their broad parent genre without inventing
microgenres when only broad metadata is present. */
pub fn parent_broad_genre(canonical_genre: &str) -> Option<&'static str> {
    match canonical_genre.to_lowercase().as_str() {
        "breakcore" | "idm" | "drum and bass" | "drum & bass" | "jungle" | "glitch" | "house"
        | "techno" | "trance" | "dubstep" | "riddim" | "hardcore" | "gabber" | "speedcore"
        | "terrorcore" | "frenchcore" | "hardstyle" | "synthwave" | "vaporwave" | "trip hop"
        | "downtempo" | "chillout" | "electronica" | "electro" | "acid house" | "deep house"
        | "tech house" | "progressive house" | "garage" | "uk garage" | "2-step" | "footwork"
        | "juke" | "ghetto house" | "ambient house" | "ambient techno" | "breakbeat"
        | "big beat" | "nu skool breaks" | "hard trance" | "goa trance" | "psytrance"
        | "illbient" | "edm" => Some("Electronic"),
        "hyperpop" | "electropop" | "russian pop" => Some("Pop"),
        "russian rock" => Some("Rock"),
        "local indie" => Some("Indie"),
        "russian rap" => Some("Rap"),
        "dark ambient" | "industrial ambient" | "drone" => Some("Ambient"),
        "power electronics" | "martial industrial" | "noise" => Some("Industrial"),
        "dark jazz" | "doom jazz" => Some("Jazz"),
        "phonk" | "drill" => Some("Hip-Hop"),
        "industrial metal" | "black metal" => Some("Metal"),
        _ => None,
    }
}

pub fn is_broad_genre(canonical_genre: &str) -> bool {
    matches!(
        canonical_genre.to_lowercase().as_str(),
        "electronic"
            | "dance"
            | "ambient"
            | "rock"
            | "metal"
            | "hip-hop"
            | "hip hop"
            | "rap"
            | "pop"
            | "jazz"
            | "classical"
            | "folk"
            | "indie"
            | "alternative"
            | "r&b"
            | "soul"
            | "blues"
            | "punk"
            | "industrial"
            | "experimental"
            | "world"
    )
}

/** Classifies taxonomy evidence. Unverified labels stay in raw metadata. */
pub fn classify_genre(raw: &str) -> Option<ClassifiedGenre> {
    let normalized = normalize_genre(raw)?;
    if let Some(parent) = parent_broad_genre(&normalized) {
        Some(ClassifiedGenre {
            name: normalized,
            level: GenreLevel::Micro,
            parent_broad: Some(parent.to_string()),
        })
    } else if is_broad_genre(&normalized) {
        Some(ClassifiedGenre {
            name: normalized,
            level: GenreLevel::Broad,
            parent_broad: None,
        })
    } else if matches!(
        normalized.to_ascii_lowercase().as_str(),
        "video game"
            | "game soundtrack"
            | "soundtrack"
            | "film score"
            | "movie soundtrack"
            | "television soundtrack"
            | "anime soundtrack"
    ) {
        Some(ClassifiedGenre {
            name: normalized,
            level: GenreLevel::Thematic,
            parent_broad: None,
        })
    } else {
        None
    }
}

pub fn verified_genre_labels(raw: &[String]) -> Vec<String> {
    crate::genre::normalize_genres(
        raw.iter()
            .filter_map(|tag| classify_genre(tag).map(|genre| genre.name)),
    )
}

/** Extracts normalized genre keys for a track (plus optional artist genres).
Returns `(micro_or_direct_genres, broad_genres)`. */
pub fn extract_track_genres(
    track: &TrackIdentity,
    artist_genres: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut direct = Vec::new();
    let mut broad = Vec::new();

    for raw in track.genres.iter().chain(artist_genres.iter()) {
        if let Some(c) = classify_genre(raw) {
            if !direct.contains(&c.name) {
                direct.push(c.name.clone());
            }
            if c.level == GenreLevel::Thematic {
                continue;
            }
            let broad_name = c.parent_broad.unwrap_or(c.name);
            if !broad.contains(&broad_name) {
                broad.push(broad_name);
            }
        }
    }
    (direct, broad)
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct GenreProfileSnapshot {
    pub broad_affinities: HashMap<String, f64>,
    pub micro_affinities: HashMap<String, f64>,
    pub untagged_events: u64,
}

impl GenreProfileSnapshot {
    pub fn from_timescale(
        timescales: &MultiTimescaleProfile,
        untagged_events: u64,
        now: i64,
    ) -> Self {
        let mut broad_affinities = HashMap::new();
        let mut micro_affinities = HashMap::new();
        let hl = timescales.long_term_half_life_secs();
        let win = Some(timescales.long_term_window_secs());

        for (name, score) in &timescales.long_term.genres {
            let val = score.value_at(now, hl, win);
            if let Some(classified) = classify_genre(name) {
                match classified.level {
                    GenreLevel::Broad => {
                        *broad_affinities.entry(classified.name).or_insert(0.0) += val;
                    }
                    GenreLevel::Micro => {
                        *micro_affinities.entry(classified.name).or_insert(0.0) += val;
                        if let Some(parent) = classified.parent_broad {
                            *broad_affinities.entry(parent).or_insert(0.0) += val * 0.5;
                        }
                    }
                    GenreLevel::Thematic => {}
                }
            }
        }

        Self {
            broad_affinities,
            micro_affinities,
            untagged_events,
        }
    }
}

/** Extension point for future external metadata enrichment (disabled in ). */
pub trait GenreEnrichmentHook: Send + Sync {
    fn enrich_offline(&self, _track: &TrackIdentity) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Debug, Default)]
pub struct NoopGenreEnrichmentHook;
impl GenreEnrichmentHook for NoopGenreEnrichmentHook {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_broad_and_microgenres_without_inventing_microgenres() {
        let bc = classify_genre("breakcore").unwrap();
        assert_eq!(bc.level, GenreLevel::Micro);
        assert_eq!(bc.parent_broad.as_deref(), Some("Electronic"));

        let rock = classify_genre("rock").unwrap();
        assert_eq!(rock.level, GenreLevel::Broad);
        assert!(rock.parent_broad.is_none());
    }

    #[test]
    fn formatting_does_not_verify_genres() {
        let raw = ["Obscure Microgenre", "late bus commute", "rnb", "videogame"].map(str::to_owned);
        assert_eq!(
            normalize_genre(&raw[0]).as_deref(),
            Some("Obscure Microgenre")
        );
        assert!(classify_genre(&raw[0]).is_none());
        assert!(classify_genre(&raw[1]).is_none());
        assert_eq!(verified_genre_labels(&raw), ["R&B", "Video Game"]);
        assert_eq!(classify_genre(&raw[3]).unwrap().level, GenreLevel::Thematic);
    }

    #[test]
    fn yandex_genre_ids_use_the_existing_hierarchy() {
        for (raw, expected_name, expected_parent) in [
            ("electronics", "Electronic", None),
            ("edmgenre", "EDM", Some("Electronic")),
            ("hyperpopgenre", "Hyperpop", Some("Pop")),
            ("ambientgenre", "Ambient", None),
            ("ukgaragegenre", "UK Garage", Some("Electronic")),
            ("dnb", "Drum & Bass", Some("Electronic")),
            ("rusrap", "Russian Rap", Some("Rap")),
            ("foreignrap", "Rap", None),
        ] {
            let genre = classify_genre(raw).unwrap();
            assert_eq!(genre.name, expected_name, "{raw}");
            assert_eq!(genre.parent_broad.as_deref(), expected_parent, "{raw}");
        }
    }
}
