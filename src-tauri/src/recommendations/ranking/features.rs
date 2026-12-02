//! Feature extraction from `PooledCandidate` + `UserTasteSnapshot` (zero network I/O).

use std::collections::HashSet;

use crate::recommendations::candidates::pool::PooledCandidate;
use crate::recommendations::intelligence::genre::extract_track_genres;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind};

#[derive(Debug, Clone)]
pub struct CandidateFeatures {
    pub track_key: String,
    pub artist_ids: Vec<String>,
    pub similar_artist_source_ids: Vec<String>,
    pub origins: Vec<CandidateOrigin>,
    pub direct_genres: Vec<String>,
    pub broad_genres: Vec<String>,
    pub session_artist_raw: f64,
    pub session_track_raw: f64,
    pub short_term_artist_raw: f64,
    pub short_term_track_raw: f64,
    pub long_term_artist_raw: f64,
    pub long_term_track_raw: f64,
    pub artist_confidence: f64,
    pub is_known_artist: bool,
    pub similar_artist_proof_affinity: f64,
    pub source_rank: usize,
    pub source_kind: CandidateSourceKind,
    pub missing_features: Vec<String>,
}

impl CandidateFeatures {
    pub fn extract(cand: &PooledCandidate, snap: &UserTasteSnapshot) -> Self {
        let track_key = cand.track.canonical_key.clone();
        let mut seen_artist_ids = HashSet::new();
        let artist_ids: Vec<String> = cand
            .track
            .artists
            .iter()
            .map(|artist| artist.id.0.clone())
            .filter(|id| seen_artist_ids.insert(id.clone()))
            .collect();
        let (direct_genres, broad_genres) = context_genres(&cand.track);
        let mut seen_origins = HashSet::new();
        let origins: Vec<CandidateOrigin> = std::iter::once(&cand.primary_origin)
            .chain(cand.all_origins.iter())
            .filter(|origin| {
                seen_origins.insert((
                    origin.provider.clone(),
                    origin.source_kind,
                    origin.seed_ref.clone(),
                ))
            })
            .cloned()
            .collect();
        let has_similar_artist_origin = origins
            .iter()
            .any(|origin| origin.source_kind == CandidateSourceKind::SimilarArtists);
        let similar_artist_source_ids = if has_similar_artist_origin {
            cand.profile_link
                .as_ref()
                .and_then(|link| link.matched_via.strip_prefix("similar_artists:"))
                .filter(|id| !id.is_empty())
                .map(|id| vec![id.to_string()])
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let mut session_artist_raw = 0.0;
        let mut short_term_artist_raw = 0.0;
        let mut long_term_artist_raw = 0.0;
        let mut artist_confidence = 0.0;
        let mut is_known_artist = false;

        for aid in &artist_ids {
            if let Some(a) = snap.artists.artists.get(aid) {
                is_known_artist = true;
                session_artist_raw += a.session_affinity;
                short_term_artist_raw += a.short_term_affinity;
                long_term_artist_raw += a.long_term_affinity;
                if a.confidence_score > artist_confidence {
                    artist_confidence = a.confidence_score;
                }
            }
        }
        if !artist_ids.is_empty() {
            let n = artist_ids.len() as f64;
            session_artist_raw /= n;
            short_term_artist_raw /= n;
            long_term_artist_raw /= n;
        }

        let session_track_raw = snap
            .timescales
            .session
            .tracks
            .get(&track_key)
            .copied()
            .unwrap_or(0.0);
        let short_term_track_raw = snap
            .timescales
            .short_term
            .tracks
            .get(&track_key)
            .map(|s| s.value)
            .unwrap_or(0.0);
        let long_term_track_raw = snap
            .timescales
            .long_term
            .tracks
            .get(&track_key)
            .map(|s| s.value)
            .unwrap_or(0.0);

        let similar_artist_proof_affinity = cand
            .profile_link
            .as_ref()
            .filter(|l| l.matched_via.starts_with("similar_artists"))
            .map(|l| l.long_term_affinity)
            .unwrap_or(0.0);

        let mut missing_features = Vec::new();
        if direct_genres.is_empty() {
            missing_features.push("track_genres".to_string());
        }
        if !is_known_artist {
            missing_features.push("artist_history".to_string());
        }
        if !snap.timescales.long_term.tracks.contains_key(&track_key) {
            missing_features.push("track_history".to_string());
        }

        Self {
            track_key,
            artist_ids,
            similar_artist_source_ids,
            origins,
            direct_genres,
            broad_genres,
            session_artist_raw,
            session_track_raw,
            short_term_artist_raw,
            short_term_track_raw,
            long_term_artist_raw,
            long_term_track_raw,
            artist_confidence,
            is_known_artist,
            similar_artist_proof_affinity,
            source_rank: cand.source_rank,
            source_kind: cand.primary_origin.source_kind,
            missing_features,
        }
    }
}

fn context_genres(
    track: &crate::recommendations::models::TrackIdentity,
) -> (Vec<String>, Vec<String>) {
    let weaker_level = matches!(
        track.genre_source_level,
        Some(crate::sources::GenreSourceLevel::Album | crate::sources::GenreSourceLevel::Artist)
    ) || matches!(
        track.genre_source.as_deref(),
        Some("listenbrainz_artist" | "listenbrainz_release_group" | "musicbrainz_artist")
    );
    if weaker_level {
        (Vec::new(), Vec::new())
    } else {
        extract_track_genres(track, &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::GenreSourceLevel;

    #[test]
    fn weaker_genres_cannot_supply_context_evidence() {
        let mut track =
            crate::recommendations::evaluation::fixtures::offline_catalog_tracks().remove(0);
        assert!(!context_genres(&track).0.is_empty());
        for level in [GenreSourceLevel::Album, GenreSourceLevel::Artist] {
            track.genre_source_level = Some(level);
            assert!(context_genres(&track).0.is_empty());
        }
        track.genre_source_level = None;
        for source in [
            "listenbrainz_artist",
            "listenbrainz_release_group",
            "musicbrainz_artist",
        ] {
            track.genre_source = Some(source.into());
            assert!(context_genres(&track).0.is_empty());
        }
        track.genre_source_level = Some(GenreSourceLevel::Track);
        track.genre_source = Some("listenbrainz".into());
        assert!(!context_genres(&track).0.is_empty());
    }
}
