//! Familiarity classification for Discovery Engine.
//!
//! Distinguishes user familiarity from track release year: an old track can
//! still be a brand-new discovery for the user.

use serde::{Deserialize, Serialize};

use crate::recommendations::discovery::artist_graph::DiscoveryArtistGraph;
use crate::recommendations::intelligence::genre::classify_genre;
use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
use crate::recommendations::models::TrackIdentity;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FamiliarityCategory {
    FamiliarTrack,
    NewTrackFamiliarArtist,
    RelatedArtist,
    NewArtist,
    AdjacentGenre,
    UnexploredTerritory,
}

pub fn classify_familiarity(
    track: &TrackIdentity,
    snap: &UserTasteSnapshot,
    graph: &DiscoveryArtistGraph,
    adopted_artists: &std::collections::HashSet<String>,
) -> FamiliarityCategory {
    let track_known = snap
        .timescales
        .long_term
        .tracks
        .contains_key(&track.canonical_key)
        || snap
            .timescales
            .short_term
            .tracks
            .contains_key(&track.canonical_key);

    if track_known {
        return FamiliarityCategory::FamiliarTrack;
    }

    let artist_familiar = track.artists.iter().any(|a| {
        adopted_artists.contains(&a.id.0)
            || snap
                .artists
                .artists
                .get(&a.id.0)
                .is_some_and(|st| st.play_count > 0 || st.like_count > 0)
    });

    if artist_familiar {
        return FamiliarityCategory::NewTrackFamiliarArtist;
    }

    let has_graph_link = track
        .artists
        .iter()
        .any(|a| graph.best_edge_to(&a.id.0).is_some());
    if has_graph_link {
        return FamiliarityCategory::RelatedArtist;
    }

    let matches_known_genre = track.genres.iter().any(|g| {
        if let Some(c) = classify_genre(g) {
            snap.timescales.long_term.genres.contains_key(&c.name)
                || snap.timescales.short_term.genres.contains_key(&c.name)
                || c.parent_broad
                    .as_ref()
                    .is_some_and(|b| snap.timescales.long_term.genres.contains_key(b))
        } else {
            false
        }
    });

    if matches_known_genre {
        FamiliarityCategory::NewArtist
    } else if track.genres.iter().any(|tag| classify_genre(tag).is_some())
        && snap
            .timescales
            .long_term
            .genres
            .keys()
            .any(|tag| classify_genre(tag).is_some())
    {
        FamiliarityCategory::AdjacentGenre
    } else {
        FamiliarityCategory::UnexploredTerritory
    }
}
