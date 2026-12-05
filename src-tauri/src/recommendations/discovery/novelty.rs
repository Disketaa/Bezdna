/*! User novelty scoring (independent of track release year). */

use crate::recommendations::discovery::familiarity::FamiliarityCategory;

/** Computes user-centric novelty in `[0.0, 1.0]`. Never penalizes older
release years when a track/artist is genuinely new to the user. */
pub fn user_novelty_score(category: FamiliarityCategory) -> f64 {
    match category {
        FamiliarityCategory::FamiliarTrack => 0.05,
        FamiliarityCategory::NewTrackFamiliarArtist => 0.40,
        FamiliarityCategory::RelatedArtist => 0.70,
        FamiliarityCategory::NewArtist => 0.80,
        FamiliarityCategory::AdjacentGenre => 0.90,
        FamiliarityCategory::UnexploredTerritory => 1.00,
    }
}
