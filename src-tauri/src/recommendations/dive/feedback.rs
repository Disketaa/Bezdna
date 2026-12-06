/*! Dive feedback bridge updating Listening Intelligence and Fatigue. */

use crate::recommendations::discovery::FamiliarityCategory;
use crate::recommendations::fatigue::FatigueEngine;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::listening::{EventAcceptResult, RichListeningEvent};

pub fn process_dive_feedback(
    intelligence: &mut ListeningIntelligenceEngine,
    fatigue: &mut FatigueEngine,
    mut event: RichListeningEvent,
    _familiarity_hint: Option<FamiliarityCategory>,
    now: i64,
) -> EventAcceptResult {
    let res = intelligence.ingest_event(event.clone(), now);
    if !matches!(res, EventAcceptResult::Accepted { .. }) {
        return res;
    }

    // Ensure session_id matches the assigned one
    if let EventAcceptResult::Accepted { ref session_id, .. } = res {
        event.session_id = Some(session_id.clone());
    }

    fatigue.record_listening_event(&event);
    res
}
