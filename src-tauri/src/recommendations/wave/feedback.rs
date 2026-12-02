//! Real feedback bridge updating Listening Intelligence, Fatigue, and Discovery.

use crate::recommendations::discovery::{DiscoveryEngine, FamiliarityCategory};
use crate::recommendations::fatigue::{ExposureKind, FatigueEngine};
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{
    EventAcceptResult, ListeningEventKind, RichListeningEvent,
};

pub fn process_wave_feedback(
    intelligence: &mut ListeningIntelligenceEngine,
    fatigue: &mut FatigueEngine,
    discovery: &mut DiscoveryEngine,
    mut event: RichListeningEvent,
    familiarity_hint: Option<FamiliarityCategory>,
    now: i64,
) -> EventAcceptResult {
    let kind = event.kind;
    let res = intelligence.ingest_event(event.clone(), now);
    if !matches!(res, EventAcceptResult::Accepted { .. }) {
        return res;
    }

    // Ensure session_id matches the assigned one
    if let EventAcceptResult::Accepted { ref session_id, .. } = res {
        event.session_id = Some(session_id.clone());
    }

    fatigue.record_listening_event(&event);

    if matches!(
        kind,
        ListeningEventKind::PlaybackEnd
            | ListeningEventKind::Skip
            | ListeningEventKind::Like
            | ListeningEventKind::Dislike
    ) {
        fatigue.record_exposure(&event.track.canonical_key, ExposureKind::Listened, now);
    }

    let is_discovery = matches!(
        familiarity_hint,
        Some(
            FamiliarityCategory::RelatedArtist
                | FamiliarityCategory::NewArtist
                | FamiliarityCategory::AdjacentGenre
                | FamiliarityCategory::UnexploredTerritory
        )
    );
    if let Some(aid) = event.track.primary_artist_id() {
        let positive = matches!(
            kind,
            ListeningEventKind::Like
                | ListeningEventKind::AddToPlaylist
                | ListeningEventKind::Replay
        );
        let negative = matches!(kind, ListeningEventKind::Dislike | ListeningEventKind::Skip);
        let auto_only = matches!(kind, ListeningEventKind::PlaybackEnd)
            && !matches!(
                event.origin,
                crate::recommendations::listening::PlaybackOrigin::ManualSearch
            );
        discovery.record_reaction(&aid.0, is_discovery, positive, negative, auto_only, false);
    }

    res
}
