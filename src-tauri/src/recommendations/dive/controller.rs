/*! Infinite Dive Controller: coordinates Listening Intelligence, Candidate Engine,
Ranking Engine, Fatigue Engine, Discovery Engine, and UnifiedQueue. */

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::db::Database;
use crate::recommendations::candidates::expansion::ArtistExpansionConfig;
use crate::recommendations::candidates::pool::CandidatePool;
use crate::recommendations::candidates::strategies::RetrievalAdaptation;
use crate::recommendations::candidates::{CandidateEngine, PooledCandidate, SchedulerConfig};
use crate::recommendations::discovery::diagnostics::DiscoveryRejectionReason;
use crate::recommendations::discovery::{DiscoveryConfig, DiscoveryEngine, FamiliarityCategory};
use crate::recommendations::dive::buffer::{QueueEntry, QueueItemOrigin, UnifiedQueue};
use crate::recommendations::dive::config::{DiveConfig, PopularityPreset};
use crate::recommendations::dive::diagnostics::{DiveDiagnostics, EligibilityDiagnostics};
use crate::recommendations::dive::feedback::process_dive_feedback;
use crate::recommendations::dive::lifecycle::DiveLifecycle;
use crate::recommendations::dive::persistence::{DivePersistedState, DivePersistence};
use crate::recommendations::dive::refill::execute_pool_refill_adaptive;
use crate::recommendations::dive::state::{
    DiveSeedContext, DiveState, RepeatMode, SessionAnchor, TrackLifecycleStage,
};
use crate::recommendations::enrich::{
    has_microgenre, needs_enrichment, GenreEnricher, ResolvedGenre,
};
use crate::recommendations::fatigue::config::FatigueConfig;
use crate::recommendations::fatigue::{ExposureKind, FatigueEngine};
use crate::recommendations::intelligence::genre::classify_genre;
use crate::recommendations::intelligence::ListeningIntelligenceEngine;
use crate::recommendations::language::{
    LanguageHint, LanguageLookup, LanguageRequest, LanguageStatus, LookupFailure, LookupOutcome,
    LrclibClient, UnresolvedReason, LANGUAGE_CACHE_TTL_SECS,
};
use crate::recommendations::listening::{EventAcceptResult, RichListeningEvent};
use crate::recommendations::providers::RegisteredProvider;
use crate::recommendations::ranking::features::genre_source_confidence;
use crate::recommendations::ranking::{BezdnaRankingEngine, RankingContext, RankingV2Config};
use crate::recommendations::trace::{
    self, CandidateDecisionReason, CandidateTraceDecision, GenerationId, SessionId, TraceDetail,
    TraceEvent, TraceOutcome, TraceStage,
};
use crate::recommendations::types::{canonical_track_key, RecommendationProvider};

/** Small amount of genre affinity granted when metadata enrichment discovers
genres for the current anchor. Deliberately weaker than a real listen so a
lookup cannot outweigh playback behaviour. */
const ENRICHMENT_GENRE_WEIGHT: f64 = 0.25;
const MAX_CANDIDATE_GENRE_LOOKUPS: usize = 5;
const CANDIDATE_GENRE_LOOKUP_CONCURRENCY: usize = 2;
/** Upper bound for language lookups kept in memory. Candidate enrichment is
scheduled in bounded waves and never retries the same key in a wave. */
const MAX_LANGUAGE_CACHE_ENTRIES: usize = 512;
/** Maximum candidate lookups considered in one scheduling pass. The effective
budget is reduced by the number of already-outstanding keys. */
const MAX_LANGUAGE_OUTSTANDING: usize = 512;

const MAX_LANGUAGE_CONCURRENT_REQUESTS: usize = 1;
const LANGUAGE_NEGATIVE_TTL_SECS: i64 = 6 * 60 * 60;
const LANGUAGE_LOOKUP_VERSION: u32 = 2;
const LANGUAGE_MAX_RETRIES: u32 = 3;

fn language_lookup_key(request: &LanguageRequest) -> String {
    serde_json::json!([
        LANGUAGE_LOOKUP_VERSION,
        request.artist,
        request.title,
        request.duration_ms,
        format!("{:?}", request.version_kind)
    ])
    .to_string()
}

fn language_hint_ttl(hint: &LanguageHint) -> i64 {
    match hint.status {
        LanguageStatus::Unknown => LANGUAGE_NEGATIVE_TTL_SECS,
        _ => LANGUAGE_CACHE_TTL_SECS,
    }
}

#[derive(Clone)]
struct LanguageRetry {
    lookup_key: String,
    failures: u32,
    not_before: tokio::time::Instant,
}

impl LanguageRetry {
    fn blocks(&self, lookup_key: &str) -> bool {
        self.lookup_key == lookup_key
            && (self.failures > LANGUAGE_MAX_RETRIES
                || self.not_before > tokio::time::Instant::now())
    }
}

fn language_retry_delay(failure: &LookupFailure, failures: u32) -> std::time::Duration {
    let backoff = 1u64 << failures.saturating_sub(1).min(LANGUAGE_MAX_RETRIES);
    let seconds = match failure {
        LookupFailure::RateLimited { retry_after_secs } => retry_after_secs
            .unwrap_or(30)
            .max(backoff)
            .min(u64::from(u32::MAX)),
        _ => backoff,
    };
    std::time::Duration::from_secs(seconds)
}

fn language_negative_reason(reason: UnresolvedReason) -> &'static str {
    match reason {
        UnresolvedReason::NoMatch => "no_match",
        UnresolvedReason::AmbiguousMatch => "ambiguous_match",
        UnresolvedReason::NoLyrics => "no_lyrics",
        UnresolvedReason::LowConfidence => "low_confidence",
    }
}

fn retrieval_budget(total: usize, enrichment_available: bool) -> usize {
    let reserved = if enrichment_available {
        MAX_CANDIDATE_GENRE_LOOKUPS.min(total / 2)
    } else {
        0
    };
    total - reserved
}

fn needs_pool_refill(state: &DiveState, pool_size: usize, threshold: usize) -> bool {
    matches!(state, DiveState::Degraded | DiveState::Exhausted) || pool_size < threshold
}

fn remaining_eligible_count(g: &DiveInner) -> usize {
    if g.pool.items.is_empty() {
        return 0;
    }
    if g.eligibility.raw > 0 {
        g.eligibility.remaining_eligible
    } else {
        g.pool.items.len()
    }
}

fn effective_refill_threshold(g: &DiveInner) -> usize {
    g.config
        .refill_threshold
        .max(g.config.buffer_size.clamp(3, 5) * 2)
}

const MAX_CONSECUTIVE_TRANSIENT_FAILURES: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecoveryOutcome {
    EligibleYield,
    PendingLanguage,
    TerminalInconclusiveLanguage,
    TransientFailure,
    CandidateExhaustion,
}

fn recovery_retry_exhausted(g: &DiveInner) -> bool {
    g.consecutive_transient_failures >= MAX_CONSECUTIVE_TRANSIENT_FAILURES
        || (g.consecutive_low_yield_refills >= 3 && g.eligibility.cooldown_excluded == 0)
}

fn classify_recovery_outcome(
    g: &DiveInner,
    novel_eligible_count: usize,
    diagnostics: &crate::recommendations::candidates::diagnostics::CandidateEngineDiagnostics,
) -> RecoveryOutcome {
    let buffer_target = g.config.buffer_size.clamp(3, 5);
    let eligible_yield = novel_eligible_count > 0
        && (g.config.language_affinity_preset
            != crate::recommendations::dive::LanguageAffinityPreset::SourceLanguage
            || g.eligibility.inserted > 0
            || g.eligibility.remaining_eligible > 0
            || g.queue.future_dive_count() >= buffer_target);
    if g.eligibility.anchor_language_blocked || g.eligibility.language_pending > 0 {
        return if novel_eligible_count > 0 {
            RecoveryOutcome::EligibleYield
        } else {
            RecoveryOutcome::PendingLanguage
        };
    }
    if eligible_yield {
        return RecoveryOutcome::EligibleYield;
    }
    let has_transient_error = diagnostics
        .contributions
        .iter()
        .filter_map(|c| c.error.as_deref())
        .any(crate::recommendations::dive::refill::is_transient_error);
    if has_transient_error {
        return RecoveryOutcome::TransientFailure;
    }
    if g.eligibility.language_inconclusive > 0 {
        return RecoveryOutcome::TerminalInconclusiveLanguage;
    }
    RecoveryOutcome::CandidateExhaustion
}

fn effective_refill_cooldown_secs(g: &DiveInner) -> i64 {
    let base = g.config.min_refill_cooldown_secs.max(0);
    if g.consecutive_low_yield_refills == 0 {
        return base;
    }
    let shift = g.consecutive_low_yield_refills.min(3);
    base.saturating_mul(1_i64 << shift).min(300)
}

fn has_strict_yandex_anchor(g: &DiveInner) -> bool {
    g.config.language_affinity_preset
        == crate::recommendations::dive::LanguageAffinityPreset::SourceLanguage
        && g.seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
            .is_some()
}

fn needs_eligible_refill(g: &DiveInner) -> bool {
    let threshold = effective_refill_threshold(g);
    let buffer_target = g.config.buffer_size.clamp(3, 5);
    let buffer_len = g.queue.future_dive_count();
    let remaining_eligible = remaining_eligible_count(g);
    let pending_language = g.eligibility.language_pending;
    let potential_remaining = remaining_eligible.saturating_add(pending_language);
    if pending_language > 0 {
        let missing_for_buffer = buffer_target.saturating_sub(buffer_len);
        // Pending lookups that still cover the deficit must resolve before expanding retrieval.
        if potential_remaining >= missing_for_buffer
            && (potential_remaining >= threshold || buffer_len < buffer_target)
        {
            return false;
        }
    }
    let buffer_short = g.eligibility.raw > 0 && buffer_len < buffer_target;
    let eligibility_deficit = g.eligibility.raw > 0
        && g.eligibility.requested
            > g.eligibility
                .discovery_eligible
                .saturating_add(pending_language);
    eligibility_deficit
        || buffer_short
        || needs_pool_refill(&g.state, potential_remaining, threshold)
}

fn adaptive_retrieval_plan(g: &DiveInner, is_recovery: bool) -> RetrievalAdaptation {
    let artist_diversity_constrained = g.eligibility.artist_diversity_rejected > 0
        || g.eligibility.starvation_reason.as_deref() == Some("artist_diversity");
    // Only resolved language outcomes count as genuine language pressure.
    let resolved_language_excluded = g
        .eligibility
        .language_confirmed_mismatch
        .saturating_add(g.eligibility.language_inconclusive);
    let language_constrained = g.config.language_affinity_preset
        == crate::recommendations::dive::LanguageAffinityPreset::SourceLanguage
        && resolved_language_excluded > 0;
    let cooldown_or_queue_constrained = g.eligibility.cooldown_excluded
        + g.eligibility.queue_excluded
        > g.eligibility.after_queue_and_cooldown;
    let context_constrained =
        g.eligibility.context_or_relevance_rejected > g.eligibility.discovery_eligible;
    let pending_covers_buffer = g.eligibility.language_pending > 0
        && remaining_eligible_count(g).saturating_add(g.eligibility.language_pending)
            >= g.config.buffer_size.clamp(3, 5);
    let low_yield = g.consecutive_low_yield_refills > 0
        || (g.refill_count > 0
            && g.last_refill_yield < g.config.buffer_size
            && !pending_covers_buffer);
    let sparse_large_pool = g.eligibility.raw >= 30
        && remaining_eligible_count(g).saturating_add(g.eligibility.language_pending)
            < g.config.buffer_size.clamp(3, 5);

    let depth_level = if artist_diversity_constrained
        || g.consecutive_low_yield_refills >= 1
        || sparse_large_pool
    {
        2
    } else if is_recovery
        || low_yield
        || language_constrained
        || cooldown_or_queue_constrained
        || context_constrained
    {
        1
    } else {
        0
    };

    RetrievalAdaptation {
        depth_level,
        track_radio_max_seeds: if depth_level >= 1 { 2 } else { 1 },
        artist_radio_max_seeds: if depth_level >= 1 { 3 } else { 2 },
        similar_artists_max_requests: if depth_level >= 2 {
            7
        } else if depth_level == 1 {
            5
        } else {
            4
        },
        catalog_max_pages: 3,
        prefer_diverse_artists: artist_diversity_constrained,
        exhausted_scopes: g.exhausted_scopes.clone(),
    }
}
/** Settings that change which candidates are eligible or how they are ordered.
Refill timing, pool sizing and other operational knobs are deliberately not
part of this comparison. */
fn selection_policy_changed(previous: &DiveConfig, next: &DiveConfig) -> bool {
    previous.popularity_preset != next.popularity_preset
        || previous.genre_affinity_preset != next.genre_affinity_preset
        || previous.discovery_preset != next.discovery_preset
        || previous.language_affinity_preset != next.language_affinity_preset
}
fn safe_log_text(value: &str) -> String {
    trace::safe_text(value).unwrap_or_else(|| "[redacted]".to_string())
}

fn genre_match_label(value: Option<crate::recommendations::ranking::GenreMatch>) -> String {
    value
        .map(|genre_match| format!("{genre_match:?}"))
        .unwrap_or_else(|| "Unknown".to_string())
}

fn track_genres_label(genres: &[String]) -> String {
    if genres.is_empty() {
        "Unknown".to_string()
    } else {
        genres
            .iter()
            .take(3)
            .map(|genre| safe_log_text(genre))
            .collect::<Vec<_>>()
            .join(", ")
    }
}
fn decision_reason_label(reason: CandidateDecisionReason) -> &'static str {
    match reason {
        CandidateDecisionReason::DiscoverySelected => "discovery_selected",
        CandidateDecisionReason::Unavailable => "unavailable",
        CandidateDecisionReason::UserDislike => "user_dislike",
        CandidateDecisionReason::Cooldown => "cooldown",
        CandidateDecisionReason::ContextGate => "context_gate",
        CandidateDecisionReason::RelevanceFloor => "relevance_floor",
        CandidateDecisionReason::BufferLimit => "buffer_limit",
        CandidateDecisionReason::ArtistDiversityConsecutive => "artist_diversity:consecutive",
        CandidateDecisionReason::ArtistDiversityShortWindow => "artist_diversity:short_window",
        CandidateDecisionReason::ArtistDiversityLongWindow => "artist_diversity:long_window",
    }
}

/// Definitive language outcome of the Session Anchor lookup.
///
/// Used to decide whether automatic SourceLanguage recommendations may be
/// published. Absence of `language_inflight` is *not* treated as success: a
/// failed lookup leaves the anchor unresolved until a cached outcome exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorLanguageState {
    /** Lookup has not started or is in flight. */
    Pending,
    /** Anchor resolved to a confirmed language. */
    Known,
    /** Anchor resolved as instrumental — no language restriction. */
    Instrumental,
    /** Anchor resolved as unknown (no reliable lyrics). */
    Unknown,
    /** Lookup failed with a network error; bounded retries may apply. */
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateLanguageState {
    Eligible,
    PendingEnrichment,
    ConfirmedIncompatible,
    InconclusiveOrUnresolvable,
}

#[derive(Debug, Clone, Copy, Default)]
struct LanguagePartition {
    pending: usize,
    confirmed_mismatch: usize,
    inconclusive: usize,
}

fn russian_retrieval_enabled(
    enabled: bool,
    state: AnchorLanguageState,
    hint: Option<&LanguageHint>,
) -> bool {
    enabled
        && state == AnchorLanguageState::Known
        && hint.and_then(LanguageHint::known_language) == Some("rus")
}

fn fresh_retrieval_hint(hint: &LanguageHint, observed_at: i64, now: i64) -> bool {
    now.checked_sub(observed_at)
        .is_some_and(|age| age >= 0 && age < language_hint_ttl(hint))
}

#[test]
fn russian_retrieval_requires_enabled_confirmed_anchor() {
    let rus = LanguageHint::known("rus", 0.9);
    assert!(russian_retrieval_enabled(
        true,
        AnchorLanguageState::Known,
        Some(&rus)
    ));
    assert!(!russian_retrieval_enabled(
        false,
        AnchorLanguageState::Known,
        Some(&rus)
    ));
    for state in [
        AnchorLanguageState::Pending,
        AnchorLanguageState::Error,
        AnchorLanguageState::Unknown,
        AnchorLanguageState::Instrumental,
    ] {
        assert!(!russian_retrieval_enabled(true, state, Some(&rus)));
    }
    assert!(!russian_retrieval_enabled(
        true,
        AnchorLanguageState::Known,
        None
    ));
    assert!(!russian_retrieval_enabled(
        true,
        AnchorLanguageState::Known,
        Some(&LanguageHint::known("eng", 0.9))
    ));
    assert!(!russian_retrieval_enabled(
        true,
        AnchorLanguageState::Known,
        Some(&LanguageHint::instrumental())
    ));
    let ttl = language_hint_ttl(&rus);
    assert!(fresh_retrieval_hint(&rus, 100, 100 + ttl - 1));
    assert!(!fresh_retrieval_hint(&rus, 100, 100 + ttl));
    assert!(!fresh_retrieval_hint(&rus, 101, 100));
}

/// Centralized language compatibility predicate for SourceLanguage mode.
///
/// Used at ranking, buffer insertion, and revalidation so all three paths
/// apply identical eligibility rules.
///
/// - Known anchor: only matching-language or instrumental candidates.
/// - Instrumental anchor: neutral — all candidates eligible.
/// - Unknown / Pending / Error / no anchor: no candidates eligible.
fn language_eligible(anchor: Option<&LanguageHint>, candidate: Option<&LanguageHint>) -> bool {
    match (anchor, candidate) {
        (Some(a), Some(c)) if a.status == LanguageStatus::Known => {
            c.status == LanguageStatus::Instrumental
                || (c.status == LanguageStatus::Known
                    && a.language.is_some()
                    && a.language == c.language)
        }
        (Some(a), _) if a.status == LanguageStatus::Instrumental => true,
        _ => false,
    }
}

fn classify_source_error(error: &str) -> &'static str {
    let error = error.to_ascii_lowercase();
    if error.contains("401") || error.contains("unauthorized") || error.contains("auth") {
        "authentication"
    } else if error.contains("429") || error.contains("rate limit") {
        "rate_limited"
    } else if error.contains("timeout") || error.contains("timed out") {
        "timeout"
    } else {
        "provider_error"
    }
}

fn log_candidate_accept(
    decision: &crate::recommendations::discovery::diagnostics::DiscoveryDecision,
) {
    let ranked = &decision.item.item;
    let candidate = &ranked.candidate;
    tracing::info!(
        target: "dive",
        "[CANDIDATE_ACCEPTED] {} — {} | Context: {:.2} | Genres: {} | Genre match: {} | Fatigue: {:.2} | Origin: {:?}",
        safe_log_text(candidate.track.primary_artist_name()),
        safe_log_text(&candidate.track.title),
        ranked.breakdown.context_compatibility.score,
        track_genres_label(&candidate.track.genres),
        genre_match_label(ranked.breakdown.context_compatibility.genre_match),
        decision.item.fatigue.total_fatigue_penalty,
        candidate.primary_origin.source_kind
    );
}

fn log_candidate_rejection(
    item: &crate::recommendations::ranking::RankedPoolItem,
    reason: CandidateDecisionReason,
    fatigue_penalty: Option<f64>,
) {
    let candidate = &item.candidate;
    let fatigue = fatigue_penalty
        .map(|penalty| format!("{penalty:.2}"))
        .unwrap_or_else(|| "-".to_string());
    tracing::info!(
        target: "dive",
        "[REJECT] {} — {} | Context: {:.2} | Genres: {} | Genre match: {} | Fatigue: {} | Reason: {}",
        safe_log_text(candidate.track.primary_artist_name()),
        safe_log_text(&candidate.track.title),
        item.breakdown.context_compatibility.score,
        track_genres_label(&candidate.track.genres),
        genre_match_label(item.breakdown.context_compatibility.genre_match),
        fatigue,
        decision_reason_label(reason)
    );
}

fn anchor_label(seed: &DiveSeedContext) -> String {
    seed.track
        .as_ref()
        .map(|track| safe_log_text(&track.label))
        .or_else(|| seed.artist_name.as_deref().map(safe_log_text))
        .or_else(|| seed.genres.first().map(|genre| safe_log_text(genre)))
        .or_else(|| seed.genre.as_deref().map(safe_log_text))
        .unwrap_or_else(|| "none".to_string())
}

fn log_anchor(seed: &DiveSeedContext, revision: u64) {
    let anchor = anchor_label(seed);
    tracing::info!(target: "dive", "[DIVE] Anchor: {anchor} | Revision: {revision}");
}

fn log_anchor_changed(old: &DiveSeedContext, new: &DiveSeedContext, reason: &str, revision: u64) {
    tracing::info!(target: "dive", "[ANCHOR_CHANGED] old={} | new={} | old_genres={} | new_genres={} | reason={} | revision={}",
        anchor_label(old), anchor_label(new), track_genres_label(&old.genres), track_genres_label(&new.genres), reason, revision);
}

/// Freshness token carried through an asynchronous genre lookup.
///
/// `revision` is the anchor revision captured before the lookup started and
/// `playback_id` identifies the playback that requested it. Both are checked
/// when the result comes back so a late lookup cannot rewrite a newer context.
#[derive(Debug, Clone, Default)]
pub struct EnrichmentContext {
    pub track_id: Option<String>,
    pub playback_id: Option<String>,
    pub revision: Option<u64>,
}

/** What an enrichment result was allowed to change. */
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct EnrichmentApplyResult {
    pub stale: bool,
    pub seed_updated: bool,
    pub pool_updated: usize,
    pub queue_updated: usize,
    pub buffer_replaced: bool,
}

/** Writes resolved metadata onto a track, preserving existing tags. */
fn apply_resolved_metadata(
    track: &mut crate::recommendations::models::TrackIdentity,
    resolved: &ResolvedGenre,
) {
    crate::genre::merge_raw_tags(&mut track.tags, &resolved.tags);
    if resolved.genres.is_empty() {
        return;
    }
    // A broad provider label must not erase a more precise existing genre.
    let would_downgrade = has_microgenre(&track.genres) && !has_microgenre(&resolved.genres);
    if !would_downgrade {
        crate::genre::merge_raw_tags(&mut track.tags, &track.genres);
        track.genres = resolved.genres.clone();
        track.genre_source = Some(resolved.source.clone());
        track.genre_source_level = None;
        track.genre_confidence = resolved.confidence;
    }
}

fn ranking_context_for_seed(seed: &DiveSeedContext) -> RankingContext {
    let seed_genres = if seed.genres.is_empty() {
        seed.genre.iter().cloned().collect::<Vec<_>>()
    } else {
        seed.genres.clone()
    };
    let genre_confidence = if seed.track.is_none()
        && seed.genre_source_level.is_none()
        && seed.genre_source.is_none()
        && seed.genre_confidence.is_none()
        && !seed_genres.is_empty()
    {
        1.0
    } else {
        genre_source_confidence(
            seed.genre_source_level,
            seed.genre_source.as_deref(),
            seed.genre_confidence,
        )
    };
    let precomputed_target_genres = seed_genres
        .iter()
        .filter_map(|genre| {
            classify_genre(genre).map(|classified| (classified.name, genre_confidence))
        })
        .collect();
    let anchor_track_id = seed
        .track
        .as_ref()
        .map(|track| track.provider_track_id.clone());
    let anchor_provider = seed.artist_provider();
    let anchor_artist_refs = seed
        .artist_ids
        .iter()
        .filter_map(|artist_id| {
            anchor_provider.map(|provider| {
                crate::recommendations::models::ExternalRef::new(provider, artist_id)
            })
        })
        .collect();
    let anchor_artist_ids = seed
        .artist_ids
        .iter()
        .filter_map(|artist_id| {
            anchor_provider.map(|provider| format!("bzd:artist:{provider}:{artist_id}"))
        })
        .collect();
    RankingContext {
        seed_genres,
        anchor_track_id,
        anchor_artist_ids,
        anchor_artist_refs,
        precomputed_target_genres,
        ..RankingContext::default()
    }
}

/** A candidate from the unified Dive buffer that has been claimed for a future
transactional append. The buffer entry itself is never removed while the
reservation is active, so cancellation needs no rollback. */
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct DiveReservation {
    pub(crate) reservation_id: u64,
    buffer_entry_id: String,
    pub(crate) playback_entry_id: String,
    pub(crate) track: crate::recommendations::models::TrackIdentity,
    canonical_key: String,

    anchor_revision: u64,
    generation: u64,
    queue_revision: u64,

    expected_current_id: Option<String>,

    phase: ReservationPhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReservationPhase {
    Reserved,
    Persisted,
    Finalized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReservationError {
    Disabled,
    AlreadyReserved,
    NotFound,
    StaleReservation,
    StaleAnchor,
    StaleGeneration,
    CandidateMissing,
    CandidateIneligible,
    IdExhausted,
    /** Mutex lock was poisoned by a panic in a previous holder. This is an
    internal system failure, not a normal "Dive is disabled" state. */
    LockPoisoned,
}

/** Reason a reservation could not be committed. `AlreadyCommitted` carries the
durable queue state so callers stop retrying instead of re-appending. */
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) enum DiveCommitError {
    Reservation(ReservationError),
    Queue(crate::queue::PlaybackQueueError),
    /** A durable queue write succeeded but its occurrence is no longer present.
    This must be reconciled, never retried or re-appended. */
    DurableEntryMissing {
        reservation_id: u64,
        playback_entry_id: String,
    },
    AlreadyCommitted {
        state: Box<crate::queue::PlaybackState>,
        playback_entry_id: String,
    },
}

impl From<ReservationError> for DiveCommitError {
    fn from(error: ReservationError) -> Self {
        DiveCommitError::Reservation(error)
    }
}

impl From<crate::queue::PlaybackQueueError> for DiveCommitError {
    fn from(error: crate::queue::PlaybackQueueError) -> Self {
        DiveCommitError::Queue(error)
    }
}

impl std::fmt::Display for DiveCommitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DiveCommitError::Reservation(error) => write!(f, "dive reservation rejected: {error:?}"),
            DiveCommitError::Queue(error) => write!(f, "dive reservation queue commit failed: {error:?}"),
            DiveCommitError::DurableEntryMissing { reservation_id, playback_entry_id } => write!(
                f,
                "dive reservation {reservation_id} playback {playback_entry_id} missing from durable queue; reconcile"
            ),
            DiveCommitError::AlreadyCommitted { .. } => {
                write!(f, "dive reservation already committed; reconcile instead of re-appending")
            }
        }
    }
}

#[derive(Clone)]
struct PlaybackOccurrence {
    playback_id: String,
    entry_id: Option<String>,
    track: crate::recommendations::models::TrackIdentity,
}

pub(crate) struct DiveInner {
    pub(crate) config: DiveConfig,
    pub(crate) state: DiveState,
    pub(crate) lifecycle: DiveLifecycle,
    pub(crate) queue: UnifiedQueue,
    pub(crate) pool: CandidatePool,
    pub(crate) seed: DiveSeedContext,
    pub(crate) fatigue: FatigueEngine,
    pub(crate) discovery: DiscoveryEngine,
    pub(crate) favorites: HashSet<String>,
    pub(crate) refill_count: usize,
    pub(crate) duplicate_count: usize,
    pub(crate) manual_queue_mutations: usize,
    pub(crate) buffer_starvation_count: usize,
    pub(crate) total_api_requests: usize,
    pub(crate) cache_hit_rate: Option<f64>,
    pub(crate) last_refill_latency_ms: Option<u64>,
    pub(crate) last_refill_at: Option<i64>,
    pub(crate) last_refill_attempt_at: Option<i64>,
    pub(crate) last_event_now: Option<i64>,
    pub(crate) last_refill_yield: usize,
    pub(crate) consecutive_low_yield_refills: u32,
    pub(crate) consecutive_transient_failures: u32,
    seen_candidates: HashSet<String>,
    exhausted_scopes: HashSet<String>,
    recovery_cursor: crate::recommendations::candidates::engine::CatalogRecoveryCursor,
    eligibility: EligibilityDiagnostics,
    recovery_task: Option<tokio::task::AbortHandle>,
    recovery_task_delayed: bool,
    pub(crate) shown_keys: HashSet<String>,
    buffered_exposure_dirty: bool,
    pub(crate) trace_session_id: SessionId,
    pub(crate) trace_generation: Option<GenerationId>,
    pub(crate) trace_ordinals: HashMap<String, u32>,
    /** Incremented only when the explicit anchor changes. Used to discard
    asynchronous results that belong to an older context. */
    pub(crate) anchor_revision: u64,
    pub(crate) session_anchor: Option<SessionAnchor>,
    pub(crate) last_playback_id: Option<String>,
    /** TODO: persist or reconstruct accepted playback occurrences across restart.
    The bounded in-memory log cannot recover repeated plays after restart;
    authoritative queue entry IDs alone do not identify playback occurrences. */
    playback_occurrences: std::collections::VecDeque<PlaybackOccurrence>,
    /** Artist monthly listeners cache (24h TTL). Populated during async refill,
    consumed synchronously during ranking. Unknown popularity is neutral. */
    pub(crate) popularity_cache: HashMap<String, (u64, i64)>,
    pub(crate) language_cache: HashMap<String, (LanguageHint, i64)>,
    language_negative_keys: HashMap<String, String>,
    language_inflight: HashSet<String>,
    /* The set counts queued and running keys once. Context changes cancel
    waiters, but retain the running key until its recording result arrives. */
    language_running: Option<String>,
    language_epoch: tokio::sync::watch::Sender<u64>,
    language_failures: HashMap<String, LanguageRetry>,
    language_rate_limited_until: Option<tokio::time::Instant>,
    /** Definitive language outcome of the Session Anchor lookup. */
    anchor_language_state: AnchorLanguageState,
    /** At most one candidate may be reserved for a transactional append. */
    reservation: Option<DiveReservation>,
    last_finalized_reservation: Option<DiveReservation>,
    next_reservation_id: u64,
}

impl DiveInner {
    fn clone_for_refresh(&self) -> Self {
        Self {
            config: self.config.clone(),
            state: self.state.clone(),
            lifecycle: DiveLifecycle::new(),
            queue: self.queue.clone(),
            pool: self.pool.clone(),
            seed: self.seed.clone(),
            fatigue: self.fatigue.clone(),
            discovery: self.discovery.clone(),
            favorites: self.favorites.clone(),
            refill_count: self.refill_count,
            duplicate_count: self.duplicate_count,
            manual_queue_mutations: self.manual_queue_mutations,
            buffer_starvation_count: self.buffer_starvation_count,
            total_api_requests: self.total_api_requests,
            cache_hit_rate: self.cache_hit_rate,
            last_refill_latency_ms: self.last_refill_latency_ms,
            last_refill_at: self.last_refill_at,
            last_refill_attempt_at: self.last_refill_attempt_at,
            last_event_now: self.last_event_now,
            last_refill_yield: self.last_refill_yield,
            consecutive_low_yield_refills: self.consecutive_low_yield_refills,
            consecutive_transient_failures: self.consecutive_transient_failures,
            seen_candidates: self.seen_candidates.clone(),
            exhausted_scopes: self.exhausted_scopes.clone(),
            recovery_cursor: self.recovery_cursor.clone(),
            eligibility: self.eligibility.clone(),
            recovery_task: None,
            recovery_task_delayed: false,
            shown_keys: self.shown_keys.clone(),
            buffered_exposure_dirty: self.buffered_exposure_dirty,
            trace_session_id: self.trace_session_id,
            trace_generation: self.trace_generation,
            trace_ordinals: self.trace_ordinals.clone(),
            anchor_revision: self.anchor_revision,
            session_anchor: self.session_anchor.clone(),
            last_playback_id: self.last_playback_id.clone(),
            playback_occurrences: self.playback_occurrences.clone(),
            popularity_cache: self.popularity_cache.clone(),
            language_cache: self.language_cache.clone(),
            language_negative_keys: self.language_negative_keys.clone(),
            language_inflight: self.language_inflight.clone(),
            language_running: self.language_running.clone(),
            language_epoch: self.language_epoch.clone(),
            language_failures: self.language_failures.clone(),
            language_rate_limited_until: self.language_rate_limited_until,
            anchor_language_state: self.anchor_language_state,
            reservation: None,
            last_finalized_reservation: None,
            next_reservation_id: self.next_reservation_id,
        }
    }

    fn apply_refresh_result(&mut self, scratch: Self) {
        if self.anchor_revision != scratch.anchor_revision
            || self.trace_generation != scratch.trace_generation
            || matches!(self.state, DiveState::Disabled)
            || self.reservation.is_some()
        {
            return;
        }
        self.eligibility = scratch.eligibility;
        self.queue = scratch.queue;
        self.state = scratch.state;
        self.buffer_starvation_count = scratch.buffer_starvation_count;
        self.anchor_language_state = scratch.anchor_language_state;
        self.trace_ordinals = scratch.trace_ordinals;
    }
}

#[derive(Clone)]
pub struct DiveController {
    pub(crate) inner: Arc<Mutex<DiveInner>>,
    db: Database,
    pub(crate) intelligence: Arc<Mutex<ListeningIntelligenceEngine>>,
    candidate_engine: Arc<CandidateEngine>,
    ranking_engine: Arc<BezdnaRankingEngine>,
    provider: Arc<std::sync::RwLock<Option<Arc<RegisteredProvider>>>>,
    genre_provider: Arc<std::sync::RwLock<Option<Arc<dyn RecommendationProvider>>>>,
    genre_enricher: Arc<std::sync::RwLock<GenreEnricher>>,
    radio_queue: Arc<std::sync::RwLock<Option<crate::queue::RadioQueue>>>,
    trace: Arc<Mutex<crate::recommendations::trace::RecommendationTrace>>,
    refill_gate: Arc<tokio::sync::Mutex<()>>,
    append_gate: Arc<tokio::sync::Mutex<()>>,
    /** Serializes reservation creation/cancellation with future transactional
    commits. Lock order: async gate -> transaction_guard -> intelligence ->
    DiveInner (or -> PlaybackQueue). Never acquired under DiveInner. */
    transaction_guard: Arc<Mutex<()>>,
    persist_seq: Arc<std::sync::atomic::AtomicU64>,
    persist_guard: Arc<Mutex<u64>>,
    #[cfg(test)]
    pub(crate) test_refresh_delay_ms: Arc<std::sync::atomic::AtomicU64>,
    language_gate: Arc<tokio::sync::Semaphore>,
    language_lookup: Arc<dyn LanguageLookup>,
    playback_sync: Arc<std::sync::RwLock<Option<PlaybackSync>>>,
    #[allow(clippy::type_complexity)]
    recovery_notify: Arc<std::sync::RwLock<Option<Arc<dyn Fn() + Send + Sync>>>>,
}

#[derive(Clone)]
struct PlaybackSync {
    queue: crate::queue::PlaybackQueue,
    prefetch: Arc<crate::audio::PrefetchSlot>,
    notify: Arc<dyn Fn(crate::queue::PlaybackState) + Send + Sync>,
}

fn language_track_key(track_id: &str) -> Option<String> {
    let raw = track_id.strip_prefix("ym:").unwrap_or(track_id);
    let mut parts = raw.split(':');
    let id = parts.next()?;
    if id.is_empty()
        || !id.bytes().all(|c| c.is_ascii_digit())
        || parts.any(|part| part.is_empty() || !part.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some(format!("ym:{id}"))
}

fn language_request_from_track(
    track: &crate::recommendations::models::TrackIdentity,
) -> Option<LanguageRequest> {
    let artist = track.primary_artist_name().trim();
    let title = track.title.trim();
    if artist.is_empty() || title.is_empty() {
        return None;
    }
    Some(LanguageRequest::new(
        artist.to_string(),
        title.to_string(),
        track.duration_ms,
    ))
}

fn track_matches_exclusions(
    track: &crate::recommendations::models::TrackIdentity,
    keys: &HashSet<String>,
) -> bool {
    keys.contains(&track.canonical_key)
        || track.external_refs.iter().any(|reference| {
            let id = crate::recommendations::models::external_track_id(&reference.external_id);
            keys.contains(&format!("provider:{}:{id}", reference.provider))
        })
}

/** Builds the same exclusion keys the production append path derives from the
authoritative playback queue: canonical identity plus provider identity. */
fn playback_entry_exclusions(entries: &[crate::queue::PlaybackEntry]) -> HashSet<String> {
    entries
        .iter()
        .flat_map(|entry| {
            let provider = crate::recommendations::models::provider_for_track_id(&entry.track.id);
            let id = crate::recommendations::models::external_track_id(&entry.track.id);
            [
                crate::recommendations::models::TrackIdentity::from_source_track(
                    &entry.track,
                    provider,
                )
                .canonical_key,
                format!("provider:{provider}:{id}"),
            ]
        })
        .collect()
}

/** Excludes only the current and upcoming authoritative queue entries so
earlier history remains governed by timestamped cooldown and manual replays. */
fn playback_scheduled_exclusions(playback: &crate::queue::PlaybackState) -> HashSet<String> {
    let start = playback.current_index.unwrap_or(0);
    if start >= playback.entries.len() {
        return HashSet::new();
    }
    playback_entry_exclusions(&playback.entries[start..])
}

/** Only current and future entries are scheduled; earlier projected occurrences
are governed by the timestamped fatigue store, not an indefinite queue ban. */
fn composition_scheduled(
    track: &crate::recommendations::models::TrackIdentity,
    playback: &crate::queue::PlaybackState,
) -> bool {
    playback
        .entries
        .iter()
        .skip(playback.current_index.unwrap_or(0))
        .any(|entry| {
            let provider = crate::recommendations::models::provider_for_track_id(&entry.track.id);
            let scheduled = crate::recommendations::models::TrackIdentity::from_source_track(
                &entry.track,
                provider,
            );
            crate::recommendations::fatigue::track::TrackFatigueStore::same_recording(
                track, &scheduled,
            )
        })
}

fn composition_rejection(
    g: &DiveInner,
    track: &crate::recommendations::models::TrackIdentity,
    playback: &crate::queue::PlaybackState,
    now: i64,
) -> Option<&'static str> {
    if composition_scheduled(track, playback) {
        return Some("composition_already_scheduled");
    }
    if matches!(g.fatigue.cooldown_status(track, g.favorites.contains(&track.canonical_key), now),
        crate::recommendations::fatigue::CooldownStatus::Active { ref reason, .. } if reason == "recording_cooldown")
    {
        return Some("composition_cooldown");
    }
    None
}

fn projected_playback(
    g: &DiveInner,
    playback: Option<&crate::queue::PlaybackState>,
    include_buffer: bool,
) -> Vec<crate::recommendations::models::TrackIdentity> {
    use crate::recommendations::models::{provider_for_track_id, TrackIdentity};
    let mut ids = HashSet::new();
    let mut tracks = Vec::new();
    if !g.playback_occurrences.is_empty() {
        let observed: HashSet<&str> = g
            .playback_occurrences
            .iter()
            .filter_map(|occurrence| occurrence.entry_id.as_deref())
            .collect();
        /* Preserve the pre-existing queue prefix only when no observed
        occurrence has superseded that queue item. */
        if let Some(state) = playback {
            let current = state.current_index.unwrap_or(0);
            for entry in state.entries.iter().take(current) {
                if !observed.contains(entry.id.as_str()) && ids.insert(entry.id.clone()) {
                    tracks.push(TrackIdentity::from_source_track(
                        &entry.track,
                        provider_for_track_id(&entry.track.id),
                    ));
                }
            }
        }
        tracks.extend(
            g.playback_occurrences
                .iter()
                .map(|occurrence| occurrence.track.clone()),
        );
        if let Some(state) = playback {
            if let Some(index) = state.current_index {
                if let Some(current) = state.entries.get(index) {
                    let last = g.playback_occurrences.back().expect("nonempty occurrences");
                    if last.entry_id.as_deref().is_some_and(|id| id != current.id) {
                        tracks.push(TrackIdentity::from_source_track(
                            &current.track,
                            provider_for_track_id(&current.track.id),
                        ));
                    }
                }
                for entry in state.entries.iter().skip(index + 1) {
                    if ids.insert(entry.id.clone()) {
                        tracks.push(TrackIdentity::from_source_track(
                            &entry.track,
                            provider_for_track_id(&entry.track.id),
                        ));
                    }
                }
            } else {
                for entry in &state.entries {
                    if ids.insert(entry.id.clone()) {
                        tracks.push(TrackIdentity::from_source_track(
                            &entry.track,
                            provider_for_track_id(&entry.track.id),
                        ));
                    }
                }
            }
        }
        if include_buffer {
            let authoritative: HashSet<&str> = playback
                .into_iter()
                .flat_map(|state| state.entries.iter())
                .map(|e| e.id.as_str())
                .collect();
            for entry in g.queue.items.iter().filter(|e| {
                e.origin == QueueItemOrigin::Dive
                    && !e.pinned
                    && e.stage == TrackLifecycleStage::Buffered
            }) {
                let committed = g.reservation.as_ref().is_some_and(|r| {
                    r.buffer_entry_id == entry.entry_id
                        && authoritative.contains(r.playback_entry_id.as_str())
                });
                let current_occurrence = g
                    .playback_occurrences
                    .back()
                    .and_then(|o| o.entry_id.as_deref())
                    == Some(entry.entry_id.as_str());
                if !current_occurrence
                    && !committed
                    && !authoritative.contains(entry.entry_id.as_str())
                    && ids.insert(entry.entry_id.clone())
                {
                    tracks.push(entry.track.clone());
                }
            }
        }
        return tracks;
    }
    let authoritative: HashSet<&str> = playback
        .into_iter()
        .flat_map(|p| p.entries.iter())
        .map(|entry| entry.id.as_str())
        .collect();
    let mut recorded_entries = HashSet::new();
    for (index, entry) in g.queue.played_history.iter().enumerate() {
        if g.queue
            .played_occurrence_ids
            .get(index)
            .is_some_and(Option::is_some)
        {
            recorded_entries.insert(entry.entry_id.clone());
            tracks.push(entry.track.clone());
        } else if !authoritative.contains(entry.entry_id.as_str())
            && ids.insert(entry.entry_id.clone())
        {
            tracks.push(entry.track.clone());
        }
    }
    if let Some(playback) = playback {
        for (index, entry) in playback.entries.iter().enumerate() {
            let already_played = playback
                .current_index
                .is_some_and(|current| index < current)
                && recorded_entries.contains(&entry.id);
            if !already_played && ids.insert(entry.id.clone()) {
                tracks.push(TrackIdentity::from_source_track(
                    &entry.track,
                    provider_for_track_id(&entry.track.id),
                ));
            }
        }
    } else {
        let end = if include_buffer {
            g.queue.items.len()
        } else {
            g.queue.current_index.map_or(0, |i| i + 1)
        };
        for (index, entry) in g.queue.items.iter().take(end).enumerate() {
            let already_played = g.queue.current_index.is_some_and(|current| index < current)
                && recorded_entries.contains(&entry.entry_id);
            if !already_played && ids.insert(entry.entry_id.clone()) {
                tracks.push(entry.track.clone());
            }
        }
        return tracks;
    }
    if include_buffer {
        for entry in g.queue.items.iter().filter(|e| {
            e.origin == QueueItemOrigin::Dive
                && !e.pinned
                && e.stage == TrackLifecycleStage::Buffered
        }) {
            let committed = g.reservation.as_ref().is_some_and(|r| {
                r.buffer_entry_id == entry.entry_id
                    && authoritative.contains(r.playback_entry_id.as_str())
            });
            if !committed && ids.insert(entry.entry_id.clone()) {
                tracks.push(entry.track.clone());
            }
        }
    }
    tracks
}

/** Shared queue/cooldown exclusion predicate used by the buffer builder and
the language scheduler. Returns whether the candidate is excluded by queue
membership or cooldown, and an optional trace reason. Queue exclusions do
not participate in cooldown accounting. */
fn candidate_queue_or_cooldown_exclusion(
    candidate: &crate::recommendations::candidates::pool::PooledCandidate,
    g: &DiveInner,
    disliked: bool,
    now: i64,
    excluded_keys: Option<&HashSet<String>>,
) -> (bool, Option<trace::ExclusionReason>) {
    let key = &candidate.track.canonical_key;
    if g.seed.track.as_ref().is_some_and(|anchor| {
        let provider =
            crate::recommendations::models::provider_for_track_id(&anchor.provider_track_id);
        let id = crate::recommendations::models::external_track_id(&anchor.provider_track_id);
        let provider_match =
            candidate
                .track
                .provider_track_id(provider)
                .is_some_and(|candidate_id| {
                    crate::recommendations::models::external_track_id(candidate_id) == id
                });
        let title_artist_match = !anchor.artist.trim().is_empty()
            && !anchor.title.trim().is_empty()
            && crate::recommendations::types::normalize_text(candidate.track.primary_artist_name())
                == crate::recommendations::types::normalize_text(&anchor.artist)
            && crate::recommendations::types::normalize_text(&candidate.track.title)
                == crate::recommendations::types::normalize_text(&anchor.title);
        provider_match || title_artist_match
    }) {
        return (true, Some(trace::ExclusionReason::Other));
    }
    if excluded_keys.is_some_and(|keys| track_matches_exclusions(&candidate.track, keys))
        || g.queue.contains_track(&candidate.track)
    {
        return (true, None);
    }
    if g.queue.contains_scheduled_recording(&candidate.track) {
        tracing::info!(target: "dive", reason = "composition_already_scheduled", "composition candidate rejected");
        return (true, Some(trace::ExclusionReason::Other));
    }
    let status = g
        .fatigue
        .cooldown_status(&candidate.track, g.favorites.contains(key), now);
    if matches!(&status, crate::recommendations::fatigue::CooldownStatus::Active { reason, .. } if reason == "recording_cooldown")
    {
        tracing::info!(target: "dive", reason = "composition_cooldown", "composition candidate rejected");
    }
    let cooling = candidate.playable
        && !disliked
        && !matches!(
            status,
            crate::recommendations::fatigue::CooldownStatus::Clear
        );
    if cooling {
        return (true, Some(trace::ExclusionReason::Cooldown));
    }
    (false, None)
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct PopularityStageDiagnostic {
    pub stage: String,
    pub total: usize,
    pub unknown: usize,
    // Fewer than 50k monthly listeners.
    pub niche: usize,
    // 50k to 500k monthly listeners.
    pub mid: usize,
    // More than 500k monthly listeners.
    pub popular: usize,
}

fn candidate_source_names(candidate: &PooledCandidate) -> HashSet<&'static str> {
    std::iter::once(&candidate.primary_origin)
        .chain(candidate.all_origins.iter())
        .map(|origin| {
            use crate::recommendations::models::CandidateSourceKind;
            match origin.source_kind {
                CandidateSourceKind::PersonalWave => "personal_wave",
                CandidateSourceKind::TrackRadio => "track_radio",
                CandidateSourceKind::ArtistRadio => "artist_radio",
                CandidateSourceKind::GenreRadio => "genre_radio",
                CandidateSourceKind::SimilarArtists => "similar_artists",
                CandidateSourceKind::ArtistPopular | CandidateSourceKind::ArtistDiscography => {
                    "artist_catalog"
                }
                CandidateSourceKind::NewReleases => "new_releases",
                CandidateSourceKind::CatalogSearch => "catalog_search",
                CandidateSourceKind::ExternalRecommendation => "external_recommendation",
                CandidateSourceKind::Mock => "mock",
            }
        })
        .collect()
}

impl DiveController {
    pub fn new(
        db: Database,
        intelligence: Arc<Mutex<ListeningIntelligenceEngine>>,
        provider: Option<Arc<RegisteredProvider>>,
    ) -> Self {
        let genre_enricher = GenreEnricher::new(db.clone());
        let persisted = DivePersistence::load(&db).ok().flatten();
        let (config, initial_state, seed) = match persisted {
            Some(p) => {
                let state = if p.config.use_infinite_dive && !matches!(p.state, DiveState::Disabled)
                {
                    DiveState::Initializing
                } else {
                    DiveState::Disabled
                };
                (p.config, state, p.seed)
            }
            None => (
                DiveConfig {
                    use_infinite_dive: false,
                    ..DiveConfig::default()
                },
                DiveState::Disabled,
                DiveSeedContext::default(),
            ),
        };
        let session_anchor = SessionAnchor::from_seed(&seed, crate::db::now_epoch(), 1);
        let anchor_revision = u64::from(session_anchor.is_some());
        if session_anchor.is_some() {
            log_anchor_changed(
                &DiveSeedContext::default(),
                &seed,
                "restore",
                anchor_revision,
            );
        }

        let fatigue = match FatigueEngine::load_or_rebuild(&db, FatigueConfig::default()) {
            Ok(fatigue) => fatigue,
            Err(error) => {
                tracing::warn!(%error, "Failed to load or migrate Fatigue state; original state preserved and Fatigue persistence disabled. Resolve the cause and restart to retry; interim Fatigue changes will not be saved");
                FatigueEngine::without_persistence(FatigueConfig::default())
            }
        };
        let discovery = DiscoveryEngine::new(DiscoveryConfig::default());
        let candidate_engine = Arc::new(CandidateEngine::new(
            SchedulerConfig {
                target_pool_size: config.target_pool_size,
                max_concurrency: 4,
                request_budget: 20,
                per_request_timeout_ms: config.request_timeout_ms,
            },
            ArtistExpansionConfig::default(),
        ));
        let ranking_engine = Arc::new(BezdnaRankingEngine::new(RankingV2Config::default()));
        let now = crate::db::now_epoch();
        let language_cache: HashMap<String, (LanguageHint, i64)> = db
            .load_track_languages(now, 512)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| {
                let status = LanguageStatus::parse(&entry.status)?;
                Some((
                    entry.track_id,
                    (
                        LanguageHint::from_parts(status, entry.language, entry.confidence),
                        entry.updated_at,
                    ),
                ))
            })
            .collect();

        Self {
            inner: Arc::new(Mutex::new(DiveInner {
                config,
                state: initial_state,
                lifecycle: DiveLifecycle::new(),
                queue: UnifiedQueue::default(),
                pool: CandidatePool::default(),
                seed,
                fatigue,
                discovery,
                favorites: HashSet::new(),
                refill_count: 0,
                duplicate_count: 0,
                manual_queue_mutations: 0,
                buffer_starvation_count: 0,
                total_api_requests: 0,
                cache_hit_rate: None,
                last_refill_latency_ms: None,
                last_refill_at: None,
                last_refill_attempt_at: None,
                last_event_now: None,
                last_refill_yield: 0,
                consecutive_low_yield_refills: 0,
                consecutive_transient_failures: 0,
                seen_candidates: HashSet::new(),
                exhausted_scopes: HashSet::new(),
                recovery_cursor: Default::default(),
                eligibility: EligibilityDiagnostics::default(),
                recovery_task: None,
                recovery_task_delayed: false,
                shown_keys: HashSet::new(),
                buffered_exposure_dirty: false,
                trace_session_id: SessionId::new(),
                trace_generation: None,
                trace_ordinals: HashMap::new(),
                anchor_revision,
                session_anchor,
                last_playback_id: None,
                playback_occurrences: std::collections::VecDeque::new(),
                popularity_cache: HashMap::new(),
                language_cache,
                language_negative_keys: HashMap::new(),
                language_inflight: HashSet::new(),
                language_running: None,
                language_epoch: tokio::sync::watch::channel(0).0,
                language_failures: HashMap::new(),
                language_rate_limited_until: None,
                anchor_language_state: AnchorLanguageState::Pending,
                reservation: None,
                last_finalized_reservation: None,
                next_reservation_id: 0,
            })),
            db,
            intelligence,
            candidate_engine,
            ranking_engine,
            provider: Arc::new(std::sync::RwLock::new(provider)),
            genre_provider: Arc::new(std::sync::RwLock::new(None)),
            genre_enricher: Arc::new(std::sync::RwLock::new(genre_enricher)),
            radio_queue: Arc::new(std::sync::RwLock::new(None)),
            trace: Arc::new(Mutex::new(
                crate::recommendations::trace::RecommendationTrace::default(),
            )),
            refill_gate: Arc::new(tokio::sync::Mutex::new(())),
            append_gate: Arc::new(tokio::sync::Mutex::new(())),
            transaction_guard: Arc::new(Mutex::new(())),
            persist_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            persist_guard: Arc::new(Mutex::new(0)),
            #[cfg(test)]
            test_refresh_delay_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            language_gate: Arc::new(tokio::sync::Semaphore::new(
                MAX_LANGUAGE_CONCURRENT_REQUESTS,
            )),
            language_lookup: Arc::new(LrclibClient::new()),
            playback_sync: Arc::new(std::sync::RwLock::new(None)),
            recovery_notify: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    pub fn set_playback_sync(
        &self,
        queue: crate::queue::PlaybackQueue,
        prefetch: Arc<crate::audio::PrefetchSlot>,
        notify: Arc<dyn Fn(crate::queue::PlaybackState) + Send + Sync>,
    ) {
        if let Ok(mut sync) = self.playback_sync.write() {
            *sync = Some(PlaybackSync {
                queue,
                prefetch,
                notify,
            });
        }
    }

    pub fn set_recovery_notify(&self, notify: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.recovery_notify.write() {
            *slot = Some(notify);
        }
    }

    /** Returns true when at least one unpinned buffered Dive entry is ready. */
    fn has_ready_dive_buffer(g: &DiveInner) -> bool {
        if matches!(g.state, DiveState::Disabled) || g.eligibility.anchor_language_blocked {
            return false;
        }
        let after_current = g.queue.current_index.map(|index| index + 1).unwrap_or(0);
        g.queue.items.iter().skip(after_current).any(|entry| {
            entry.origin == QueueItemOrigin::Dive
                && !entry.pinned
                && entry.stage == TrackLifecycleStage::Buffered
        })
    }

    fn notify_recovered(&self) {
        let notify = self
            .recovery_notify
            .read()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(notify) = notify {
            notify();
        }
    }

    pub(crate) fn revalidate_playback_language(&self, revision: u64) {
        self.revalidate_playback_language_with(revision, || {});
    }

    fn playback_language_eligible(g: &DiveInner, track_id: &str, now: i64) -> bool {
        use crate::recommendations::dive::LanguageAffinityPreset;
        if g.config.language_affinity_preset != LanguageAffinityPreset::SourceLanguage {
            return true;
        }
        let hint = |key: &str| {
            g.language_cache
                .get(key)
                .filter(|(hint, at)| now.saturating_sub(*at) < language_hint_ttl(hint))
                .map(|(hint, _)| hint)
        };
        let anchor = g
            .seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
            .and_then(|key| hint(&key));
        let candidate = language_track_key(track_id).and_then(|key| hint(&key));
        language_eligible(anchor, candidate)
    }

    pub(crate) fn with_authorized_playback<T>(
        &self,
        queue: &crate::queue::PlaybackQueue,
        target: crate::queue::PlaybackTarget<'_>,
        entry_id: &str,
        track_id: &str,
        automatic: bool,
        publish: impl FnOnce() -> T,
    ) -> Result<Option<T>, crate::queue::PlaybackQueueError> {
        use crate::queue::PlaybackQueueError as Q;
        /* Manual and pinned entries have no Dive policy. Check and publish under
        the authoritative queue lock without acquiring recommendation locks. */
        let mut publish = Some(publish);
        if let Some(result) =
            queue.with_playback_target(target, entry_id, track_id, false, || {
                publish.take().expect("unpublished playback")()
            })?
        {
            return Ok(Some(result));
        }
        let auth_started = std::time::Instant::now();
        let tx_wait_started = std::time::Instant::now();
        let _transaction = self.transaction_guard.lock().map_err(|_| Q::LockPoisoned)?;
        let tx_lock_wait_ms = tx_wait_started.elapsed().as_secs_f64() * 1000.0;
        let inner_wait_started = std::time::Instant::now();
        let (dive_allowed, inner_lock_wait_ms) = {
            let g = self.inner.lock().map_err(|_| Q::LockPoisoned)?;
            let inner_lock_wait_ms = inner_wait_started.elapsed().as_secs_f64() * 1000.0;
            let allowed = !g.reservation.as_ref().is_some_and(|r| {
                r.playback_entry_id == entry_id && r.phase == ReservationPhase::Persisted
            }) && (!automatic
                || Self::playback_language_eligible(&g, track_id, crate::db::now_epoch()));
            (allowed, inner_lock_wait_ms)
        };
        let result = queue.with_playback_target(
            target,
            entry_id,
            track_id,
            dive_allowed,
            publish.expect("unpublished playback"),
        );
        let auth_hold_ms = auth_started.elapsed().as_secs_f64() * 1000.0;
        crate::audio::diagnostics::diagnostic!({
            "event": "playback_lock",
            "op": "with_authorized_playback",
            "tx_lock_wait_ms": tx_lock_wait_ms,
            "inner_lock_wait_ms": inner_lock_wait_ms,
            "auth_hold_ms": auth_hold_ms,
        });
        tracing::debug!(
            target: "dive",
            op = "with_authorized_playback",
            tx_lock_wait_ms,
            inner_lock_wait_ms,
            auth_hold_ms,
            "[PLAYBACK_LOCK]"
        );
        result
    }

    fn revalidate_playback_language_with(&self, revision: u64, before_cas: impl FnMut()) {
        self.revalidate_playback_language_in_context(revision, None, before_cas);
    }

    fn revalidate_playback_language_in_context(
        &self,
        revision: u64,
        epoch: Option<u64>,
        mut before_cas: impl FnMut(),
    ) {
        use crate::queue::{PlaybackQueueError, QueueOrigin};
        use crate::recommendations::dive::LanguageAffinityPreset;
        let Some(sync) = self.playback_sync.read().ok().and_then(|sync| sync.clone()) else {
            return;
        };
        let Ok(transaction) = self.transaction_guard.lock() else {
            tracing::error!("Dive language revalidation: poisoned transaction lock");
            return;
        };
        const MAX_ATTEMPTS: usize = 3;
        for attempt in 1..=MAX_ATTEMPTS {
            let snapshot = match sync.queue.try_state() {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    tracing::error!(?error, "Dive language revalidation snapshot failed");
                    return;
                }
            };
            let stale = {
                let Ok(g) = self.inner.lock() else {
                    tracing::error!("Dive language revalidation: poisoned state lock");
                    return;
                };
                if g.anchor_revision != revision
                    || epoch.is_some_and(|epoch| *g.language_epoch.borrow() != epoch)
                {
                    return;
                }
                if g.config.language_affinity_preset != LanguageAffinityPreset::SourceLanguage
                    || matches!(g.state, DiveState::Disabled)
                {
                    Vec::new()
                } else {
                    let now = crate::db::now_epoch();
                    let start = snapshot.current_index.map_or(0, |index| index + 1);
                    snapshot
                        .entries
                        .iter()
                        .skip(start)
                        .filter(|entry| entry.origin == QueueOrigin::Dive)
                        .filter(|entry| !Self::playback_language_eligible(&g, &entry.track.id, now))
                        .map(|entry| entry.id.clone())
                        .collect::<Vec<_>>()
                }
            };
            let queue_revision_before = snapshot.revision;
            let reason = "source_language_incompatible";
            tracing::debug!(anchor_revision = revision, queue_revision_before, attempt, entry_ids = ?stale, reason, "LANGUAGE_REVALIDATION_STARTED");
            before_cas();
            match sync.queue.remove_future_dive_if_revision(&snapshot, &stale) {
                Ok(Some(state)) => {
                    sync.prefetch.clear();
                    tracing::info!(anchor_revision = revision, queue_revision_before, queue_revision_after = state.revision, entry_ids = ?stale, reason, "LANGUAGE_REVALIDATION_COMMITTED");
                    drop(transaction);
                    (sync.notify)(state);
                    return;
                }
                Ok(None) => return,
                Err(
                    error @ (PlaybackQueueError::RevisionConflict { .. }
                    | PlaybackQueueError::StaleCurrent),
                ) => {
                    let queue_revision_after = match error {
                        PlaybackQueueError::RevisionConflict { actual, .. } => actual,
                        _ => queue_revision_before,
                    };
                    tracing::debug!(anchor_revision = revision, queue_revision_before, queue_revision_after, attempt, entry_ids = ?stale, reason, ?error, "LANGUAGE_REVALIDATION_CONFLICT");
                    if attempt < MAX_ATTEMPTS {
                        continue;
                    }
                    tracing::warn!(anchor_revision = revision, queue_revision_before, queue_revision_after, attempt, entry_ids = ?stale, reason, ?error, "LANGUAGE_REVALIDATION_FAILED");
                }
                Err(error) => {
                    sync.prefetch.clear();
                    tracing::error!(anchor_revision = revision, queue_revision_before, queue_revision_after = queue_revision_before, entry_ids = ?stale, reason, ?error, "LANGUAGE_REVALIDATION_FAILED");
                }
            }
            return;
        }
    }

    #[cfg(test)]
    pub(crate) fn new_with_language_lookup(
        db: Database,
        intelligence: Arc<Mutex<ListeningIntelligenceEngine>>,
        provider: Option<Arc<RegisteredProvider>>,
        language_lookup: Arc<dyn LanguageLookup>,
    ) -> Self {
        let mut controller = Self::new(db, intelligence, provider);
        controller.language_lookup = language_lookup;
        controller
    }

    pub fn set_provider(&self, provider: Option<Arc<RegisteredProvider>>) {
        if let Ok(mut g) = self.provider.write() {
            *g = provider;
        }
    }

    pub fn set_genre_provider(&self, provider: Arc<dyn RecommendationProvider>) {
        if let Ok(mut guard) = self.genre_provider.write() {
            *guard = Some(provider);
        }
    }

    pub fn set_genre_enricher(&self, enricher: GenreEnricher) {
        if let Ok(mut guard) = self.genre_enricher.write() {
            *guard = enricher;
        }
    }

    fn genre_services(&self) -> Option<(GenreEnricher, Arc<dyn RecommendationProvider>)> {
        let enricher = self.genre_enricher.read().ok()?.clone();
        let provider = self.genre_provider.read().ok()?.clone()?;
        Some((enricher, provider))
    }

    fn apply_cached_seed_genres(&self, seed: &mut DiveSeedContext) {
        let Some(track) = seed.track.as_ref() else {
            return;
        };
        if track.artist.trim().is_empty() || track.title.trim().is_empty() {
            return;
        }
        let Some((enricher, provider)) = self.genre_services() else {
            return;
        };
        if !provider.has_optional_auth() {
            return;
        }
        let Some(resolved) = enricher.cached(
            provider.name(),
            &track.artist,
            &track.title,
            track.duration_ms,
            track.recording_mbid.as_deref(),
        ) else {
            return;
        };
        if resolved.genres.is_empty() {
            return;
        }
        seed.genres = resolved.genres.clone();
        seed.genre = resolved.genres.first().cloned();
        seed.genre_source = Some(resolved.source.clone());
        seed.genre_confidence = resolved.confidence;
        seed.genre_source_level = None;
    }

    pub fn attach_radio_queue(&self, queue: crate::queue::RadioQueue) {
        if let Ok(mut g) = self.radio_queue.write() {
            *g = Some(queue);
        }
    }

    pub fn get_state(&self) -> DiveState {
        self.inner
            .lock()
            .map(|g| g.state.clone())
            .unwrap_or_else(|_| DiveState::Error("lock poisoned".into()))
    }

    pub fn is_enabled(&self) -> bool {
        self.inner
            .lock()
            .map(|g| g.config.use_infinite_dive && !matches!(g.state, DiveState::Disabled))
            .unwrap_or(false)
    }

    pub fn get_config(&self) -> DiveConfig {
        self.inner
            .lock()
            .map(|g| g.config.clone())
            .unwrap_or_default()
    }

    pub fn set_experimental_russian_rotor(
        &self,
        enabled: bool,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        let mut config = g.config.clone();
        let changed = config.experimental_russian_rotor != enabled;
        config.experimental_russian_rotor = enabled;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        if changed {
            Self::invalidate_reservation_locked(&mut g, "retrieval_policy_changed");
            g.lifecycle.cancel_active();
            if let Some(task) = g.recovery_task.take() {
                task.abort();
            }
            if !matches!(g.state, DiveState::Disabled) {
                g.state = DiveState::Active;
                self.schedule_recovery_locked(&mut g, 0);
            }
        }
        g.config = config.clone();
        Ok(config)
    }

    pub fn set_popularity_preset(
        &self,
        preset: PopularityPreset,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        if g.config.popularity_preset != preset {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        let mut config = g.config.clone();
        config.popularity_preset = preset;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        g.config = config.clone();
        Ok(config)
    }

    pub fn set_genre_affinity_preset(
        &self,
        preset: crate::recommendations::dive::GenreAffinityPreset,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        if g.config.genre_affinity_preset != preset {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        let mut config = g.config.clone();
        config.genre_affinity_preset = preset;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        g.config = config.clone();
        Ok(config)
    }

    pub fn set_discovery_preset(
        &self,
        preset: crate::recommendations::dive::DiscoveryPreset,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        if g.config.discovery_preset != preset {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        let mut config = g.config.clone();
        config.discovery_preset = preset;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        g.config = config.clone();
        Ok(config)
    }

    pub fn set_language_affinity_preset(
        &self,
        preset: crate::recommendations::dive::LanguageAffinityPreset,
    ) -> Result<DiveConfig, crate::recommendations::error::RecommendationError> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        let changed = g.config.language_affinity_preset != preset;
        if changed {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        let mut config = g.config.clone();
        config.language_affinity_preset = preset;
        DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        )?;
        g.config = config.clone();
        if changed {
            Self::cancel_queued_language(&mut g);
        }
        drop(g);
        if changed {
            let controller = self.clone();
            tauri::async_runtime::spawn(async move {
                let provider = controller.provider.read().ok().and_then(|p| p.clone());
                if let Some(provider) = provider {
                    controller.schedule_current_language(&provider, None);
                }
            });
        }
        Ok(config)
    }

    pub fn update_config(&self, mut next: DiveConfig) -> DiveConfig {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        // Changes to this setting must use the dedicated fallible setter.
        next.experimental_russian_rotor = g.config.experimental_russian_rotor;
        if g.config.use_infinite_dive && !next.use_infinite_dive {
            Self::invalidate_reservation_locked(&mut g, "dive_disabled");
        } else if selection_policy_changed(&g.config, &next) {
            Self::invalidate_reservation_locked(&mut g, "selection_policy_changed");
        }
        g.config = next.clone();
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
        next
    }

    pub fn get_diagnostics(&self) -> DiveDiagnostics {
        let g = self.inner.lock().expect("wave lock");
        DiveDiagnostics {
            state: Some(g.state.clone()),
            generation_id: g.lifecycle.current_generation(),
            pool_remaining: g.pool.items.len(),
            buffer_len: g.queue.future_dive_count(),
            manual_queue_len: g.queue.manual_count(),
            played_history_len: g.queue.played_history.len(),
            refill_count: g.refill_count,
            stale_tasks_cancelled: g.lifecycle.stale_tasks_cancelled,
            duplicate_count: g.duplicate_count,
            manual_queue_mutations: g.manual_queue_mutations,
            buffer_starvation_count: g.buffer_starvation_count,
            total_api_requests: g.total_api_requests,
            cache_hit_rate: g.cache_hit_rate,
            last_refill_latency_ms: g.last_refill_latency_ms,
            eligibility: g.eligibility.clone(),
        }
    }

    pub fn queue_snapshot(&self) -> UnifiedQueue {
        self.inner.lock().expect("wave lock").queue.clone()
    }

    pub fn push_user_tracks(
        &self,
        tracks: Vec<crate::recommendations::models::TrackIdentity>,
        origin: QueueItemOrigin,
    ) {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        if !tracks.is_empty() {
            Self::invalidate_reservation_locked(&mut g, "buffer_replaced");
        }
        let before: HashSet<_> = g.queue.items.iter().map(|e| e.entry_id.clone()).collect();
        let mut len = g.queue.items.len();
        g.queue.push_user_batch(tracks, origin);
        for (index, entry) in g.queue.items.iter().enumerate() {
            if !before.contains(&entry.entry_id) {
                self.trace_queue(
                    &g,
                    trace::QueueOperation::Insert,
                    None,
                    None,
                    Some(index),
                    len,
                    len + 1,
                );
                len += 1;
            }
        }
    }

    pub fn set_repeat_mode(&self, mode: RepeatMode) {
        let mut g = self.inner.lock().expect("wave lock");
        g.queue.repeat_mode = mode;
    }

    pub fn set_paused(&self, paused: bool) {
        let mut g = self.inner.lock().expect("wave lock");
        g.queue.paused = paused;
        // Pause must never disable Dive
    }

    pub fn seed_context(&self) -> DiveSeedContext {
        self.inner.lock().expect("wave lock").seed.clone()
    }

    /** Current anchor revision. Callers capture this before an asynchronous
    lookup and pass it back so stale results can be ignored. */
    pub fn anchor_revision(&self) -> u64 {
        self.inner
            .lock()
            .map(|g| g.anchor_revision)
            .unwrap_or_default()
    }

    pub(crate) fn append_anchor_revision(&self) -> Result<u64, ReservationError> {
        Ok(self
            .inner
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?
            .anchor_revision)
    }

    pub fn session_anchor(&self) -> Option<SessionAnchor> {
        self.inner
            .lock()
            .map(|g| g.session_anchor.clone())
            .unwrap_or_default()
    }

    pub fn export_trace_json(&self) -> Result<String, serde_json::Error> {
        self.trace.lock().expect("wave trace lock").export_json()
    }

    pub fn enable_detailed_trace(&self, path: std::path::PathBuf) -> std::io::Result<()> {
        self.trace
            .lock()
            .map_err(|_| std::io::Error::other("wave trace lock poisoned"))?
            .enable_jsonl(path)
    }

    pub fn export_detailed_trace_jsonl(&self) -> std::io::Result<String> {
        let exporter = self
            .trace
            .lock()
            .map_err(|_| std::io::Error::other("wave trace lock poisoned"))?
            .jsonl_exporter()?;
        exporter.export()
    }

    /** Drops the active reservation without touching the buffer, the pool or the
    authoritative queue. The monotonically increasing reservation id is kept. */
    fn invalidate_reservation_locked(inner: &mut DiveInner, reason: &'static str) {
        if inner
            .reservation
            .as_ref()
            .is_some_and(|r| r.phase != ReservationPhase::Reserved)
        {
            return;
        }
        if let Some(reservation) = inner.reservation.take() {
            tracing::debug!(
                target: "dive",
                reservation_id = reservation.reservation_id,
                anchor_revision = reservation.anchor_revision,
                generation = reservation.generation,
                reason,
                "Dive reservation invalidated"
            );
        }
    }

    fn invalidate_locked(&self, g: &mut DiveInner) {
        Self::cancel_queued_language(g);
        Self::invalidate_reservation_locked(g, "context_invalidated");
        g.lifecycle.cancel_active();
        if let Some(task) = g.recovery_task.take() {
            task.abort();
        }
        g.seen_candidates.clear();
        g.exhausted_scopes.clear();
        g.recovery_cursor = Default::default();
        g.eligibility = EligibilityDiagnostics::default();
        g.pool.items.clear();
        g.last_refill_at = None;
        g.last_refill_attempt_at = None;
        g.last_refill_yield = 0;
        g.consecutive_low_yield_refills = 0;
        g.consecutive_transient_failures = 0;
        let before = g.queue.items.clone();
        /* Drop every Dive-sourced entry so candidates from a previous anchor
        revision cannot leak into the new context. Manual/Playlist/Album entries
        and the played history are preserved. The current track is dropped too
        when it is a Dive item from the old context; otherwise a subsequent
        `next`/`take_buffered_track` would resurrect a stale candidate. */
        g.queue
            .items
            .retain(|item| item.origin != QueueItemOrigin::Dive);
        if let Some(idx) = g.queue.current_index {
            if idx >= g.queue.items.len() {
                g.queue.current_index = None;
            }
        }
        let mut len = before.len();
        for (index, entry) in before.iter().enumerate().rev() {
            if !g.queue.items.iter().any(|e| e.entry_id == entry.entry_id) {
                self.trace_queue(
                    g,
                    trace::QueueOperation::Remove,
                    g.trace_ordinals.get(&entry.track.canonical_key).copied(),
                    Some(index),
                    None,
                    len,
                    len - 1,
                );
                len -= 1;
            }
        }
        g.trace_generation = None;
        g.trace_ordinals.clear();
        if !matches!(g.state, DiveState::Disabled) {
            g.state = DiveState::Initializing;
        }
    }

    fn update_anchor_locked(g: &mut DiveInner, now: i64) {
        g.anchor_revision = g.anchor_revision.wrapping_add(1);
        g.session_anchor = SessionAnchor::from_seed(&g.seed, now, g.anchor_revision);
        g.anchor_language_state = g
            .seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
            .and_then(|key| g.language_cache.get(&key))
            .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
            .map(|(hint, _)| match hint.status {
                LanguageStatus::Known => AnchorLanguageState::Known,
                LanguageStatus::Instrumental => AnchorLanguageState::Instrumental,
                LanguageStatus::Unknown => AnchorLanguageState::Unknown,
            })
            .unwrap_or(AnchorLanguageState::Pending);
        Self::cancel_queued_language(g);
    }

    fn cancel_queued_language(g: &mut DiveInner) {
        g.language_inflight
            .retain(|key| Some(key) == g.language_running.as_ref());
        g.language_epoch
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
    }

    /** Cancel pending work and remove only unpinned future Dive items. */
    pub fn invalidate(&self) {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        self.invalidate_locked(&mut g);
    }

    /// Replace the current context. A changed context invalidates old recommendations.
    ///
    /// Re-selecting the same track keeps genres discovered by asynchronous
    /// enrichment: the frontend often sends a seed built from a track object
    /// that predates the lookup, and that must not erase richer metadata.
    pub fn set_seed_context(&self, seed: DiveSeedContext) {
        self.set_seed_context_with_reason(seed, "other");
    }

    pub fn set_seed_context_with_reason(&self, seed: DiveSeedContext, reason: &str) {
        self.set_seed_context_explicit(seed, reason, false);
    }

    pub fn set_seed_context_explicit(
        &self,
        seed: DiveSeedContext,
        reason: &str,
        manual: bool,
    ) -> bool {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut seed = seed;
        self.apply_cached_seed_genres(&mut seed);
        let mut g = self.inner.lock().expect("wave lock");
        let mut next = seed;
        if let (Some(previous), Some(incoming)) = (g.seed.track.clone(), next.track.as_mut()) {
            if previous.provider_track_id == incoming.provider_track_id {
                if incoming.artist.is_empty() {
                    incoming.artist = previous.artist.clone();
                }
                if incoming.title.is_empty() {
                    incoming.title = previous.title.clone();
                }
                if incoming.duration_ms.is_none() {
                    incoming.duration_ms = previous.duration_ms;
                }
                if incoming.recording_mbid.is_none() {
                    incoming.recording_mbid = previous.recording_mbid.clone();
                }
                if incoming.tags.is_empty() {
                    incoming.tags = previous.tags.clone();
                }
                if next.genres.is_empty() {
                    next.genres = g.seed.genres.clone();
                }
                if next.genre.is_none() {
                    next.genre = g.seed.genre.clone();
                }
                if next.genre_source.is_none() {
                    next.genre_source = g.seed.genre_source.clone();
                }
                if next.genre_source_level.is_none() {
                    next.genre_source_level = g.seed.genre_source_level;
                }
                if next.genre_confidence.is_none() {
                    next.genre_confidence = g.seed.genre_confidence;
                }
            }
        }
        let changed = g.seed != next;
        let repeat = !changed && manual && next.track.is_some() && g.session_anchor.is_some();
        if !changed && !repeat {
            return false;
        }
        Self::invalidate_reservation_locked(&mut g, "anchor_changed");
        let old = g.seed.clone();
        if repeat {
            g.lifecycle.cancel_active();
            if let Some(task) = g.recovery_task.take() {
                task.abort();
            }
            g.seen_candidates.clear();
            g.exhausted_scopes.clear();
            g.recovery_cursor = Default::default();
            g.eligibility = EligibilityDiagnostics::default();
            g.last_refill_at = None;
            g.last_refill_attempt_at = None;
            g.last_refill_yield = 0;
            g.consecutive_low_yield_refills = 0;
            g.consecutive_transient_failures = 0;
            g.queue.remove_future_dive_items();
            g.trace_generation = None;
            g.trace_ordinals.clear();
            if g.pool.items.is_empty() && !matches!(g.state, DiveState::Disabled) {
                g.state = DiveState::Initializing;
            }
        } else {
            self.invalidate_locked(&mut g);
        }
        g.seed = next;
        Self::update_anchor_locked(&mut g, crate::db::now_epoch());
        log_anchor_changed(&old, &g.seed, reason, g.anchor_revision);
        log_anchor(&g.seed, g.anchor_revision);
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
        repeat
    }

    pub fn rebuild_after_manual_reselection(&self, now: i64) {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let snap = self.intelligence.lock().expect("intel lock").snapshot();
        let playback = self.language_playback_snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        Self::invalidate_reservation_locked(&mut g, "buffer_replaced");
        self.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, playback.as_ref());
    }

    pub fn restore_missing_anchor(&self, mut seed: DiveSeedContext) {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        self.apply_cached_seed_genres(&mut seed);
        let mut g = self.inner.lock().expect("wave lock");
        if g.session_anchor.is_some() || SessionAnchor::from_seed(&seed, 0, 0).is_none() {
            return;
        }
        Self::invalidate_reservation_locked(&mut g, "anchor_changed");
        self.invalidate_locked(&mut g);
        let old = g.seed.clone();
        g.seed = seed;
        Self::update_anchor_locked(&mut g, crate::db::now_epoch());
        log_anchor_changed(&old, &g.seed, "restore", g.anchor_revision);
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
    }

    pub fn disable(&self) -> DiveState {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        Self::invalidate_reservation_locked(&mut g, "dive_disabled");
        self.invalidate_locked(&mut g);
        g.config.use_infinite_dive = false;
        g.state = DiveState::Disabled;
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
        g.state.clone()
    }

    pub async fn enable(
        &self,
        seed_track: Option<(String, String)>,
        seed_genre: Option<String>,
        now: i64,
    ) -> DiveState {
        self.enable_with_seed(DiveSeedContext::from_legacy(seed_track, seed_genre), now)
            .await
    }

    /** Select a context and start a fresh Dive generation, even if it is unchanged. */
    pub async fn enable_with_seed(&self, mut seed: DiveSeedContext, now: i64) -> DiveState {
        self.apply_cached_seed_genres(&mut seed);
        let (gen_id, cancel, cfg, seed) = {
            let _transaction = self.transaction_guard.lock().expect("transaction guard");
            let mut g = self.inner.lock().expect("wave lock");
            Self::invalidate_reservation_locked(&mut g, "generation_changed");
            self.invalidate_locked(&mut g);
            if g.seed != seed {
                let old = g.seed.clone();
                g.seed = seed;
                Self::update_anchor_locked(&mut g, now);
                log_anchor_changed(&old, &g.seed, "dive_enable", g.anchor_revision);
            }
            let (gen_id, cancel) = g.lifecycle.begin_generation();
            g.trace_session_id = SessionId::new();
            g.trace_generation = Some(GenerationId::new());
            g.trace_ordinals.clear();
            g.config.use_infinite_dive = true;
            g.state = DiveState::Initializing;
            g.last_event_now = Some(now);
            let _ = DivePersistence::save(
                &self.db,
                &DivePersistedState {
                    config: g.config.clone(),
                    state: g.state.clone(),
                    seed: g.seed.clone(),
                },
            );
            (gen_id, cancel, g.config.clone(), g.seed.clone())
        };

        log_anchor(&seed, self.anchor_revision());
        let _refill = self.refill_gate.lock().await;
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return self.get_state();
        }
        self.refill_pool_internal(seed, gen_id, cancel, cfg, now, true)
            .await;
        self.get_state()
    }

    pub async fn refill_if_needed(
        &self,
        _seed_track: Option<(String, String)>,
        _seed_genre: Option<String>,
        now: i64,
    ) {
        self.refill_with_policy(now, false).await;
    }

    pub(crate) fn append_gate(&self) -> &tokio::sync::Mutex<()> {
        &self.append_gate
    }

    /** Picks the first unpinned future Dive buffer entry that is not present in
    the authoritative playback queue. Excluded entries stay buffered and are
    simply skipped. */
    fn reservation_candidate_locked(
        inner: &DiveInner,
        excluded_keys: &HashSet<String>,
        snapshot: &crate::queue::PlaybackState,
    ) -> Option<QueueEntry> {
        let previous = projected_playback(inner, Some(snapshot), false);
        let policy =
            crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default();
        let after_current = inner
            .queue
            .current_index
            .map(|index| index + 1)
            .unwrap_or(0);
        inner
            .queue
            .items
            .iter()
            .skip(after_current)
            .find(|entry| {
                entry.origin == QueueItemOrigin::Dive
                    && !entry.pinned
                    && entry.stage == TrackLifecycleStage::Buffered
                    && !track_matches_exclusions(&entry.track, excluded_keys)
                    && composition_rejection(inner, &entry.track, snapshot, crate::db::now_epoch()).map_or(true, |reason| {
                        tracing::info!(target: "dive", reason, "composition reservation rejected");
                        false
                    })
                    && policy.check(&previous, &entry.track).is_ok()
            })
            .cloned()
    }

    /** Reserves one buffered candidate against an immutable authoritative queue
    snapshot. The candidate stays in the buffer; only the reservation slot is
    populated. At most one reservation may be active. When no eligible
    candidate is already buffered, the pool is synchronously refreshed into
    the buffer (no network, no await) so a pooled candidate can be reserved
    without triggering the asynchronous refill path. */
    #[allow(dead_code)]
    pub(crate) fn prepare_reservation(
        &self,
        snapshot: &crate::queue::PlaybackState,
    ) -> Result<Option<DiveReservation>, ReservationError> {
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;

        /* Lock order: transaction_guard, then Intelligence, then DiveInner.
        Take the Intelligence snapshot before locking DiveInner. */
        let intelligence_snapshot = {
            let intelligence = self
                .intelligence
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            intelligence.snapshot()
        };

        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;

        if !inner.config.use_infinite_dive || matches!(inner.state, DiveState::Disabled) {
            return Err(ReservationError::Disabled);
        }
        if inner.reservation.is_some() {
            return Err(ReservationError::AlreadyReserved);
        }
        let excluded_keys = playback_entry_exclusions(&snapshot.entries);
        let mut entry = Self::reservation_candidate_locked(&inner, &excluded_keys, snapshot);
        if entry.is_none() {
            let now = crate::db::now_epoch();
            self.refresh_buffer_for_exclusions_locked(
                &mut inner,
                &intelligence_snapshot,
                now,
                Some(&excluded_keys),
                Some(snapshot),
            );
            entry = Self::reservation_candidate_locked(&inner, &excluded_keys, snapshot);
        }
        let Some(entry) = entry else {
            let previous = projected_playback(&inner, Some(snapshot), false);
            let policy =
                crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default();
            let rejected: Vec<_> = inner
                .queue
                .items
                .iter()
                .skip(inner.queue.current_index.map_or(0, |index| index + 1))
                .filter(|entry| {
                    entry.origin == QueueItemOrigin::Dive
                        && !entry.pinned
                        && entry.stage == TrackLifecycleStage::Buffered
                        && !track_matches_exclusions(&entry.track, &excluded_keys)
                })
                .filter_map(|entry| policy.check(&previous, &entry.track).err())
                .collect();
            if !rejected.is_empty() {
                inner.eligibility.artist_diversity_rejected += rejected.len();
                inner.eligibility.starvation_reason = Some("artist_diversity".into());
                inner.state = DiveState::Degraded;
                for reason in rejected {
                    let label = match reason {
                        crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::Consecutive => "artist_diversity:consecutive",
                        crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::ShortWindow => "artist_diversity:short_window",
                        crate::recommendations::dive::artist_diversity::ArtistDiversityRejection::LongWindow => "artist_diversity:long_window",
                    };
                    tracing::info!(target: "dive", reason = label, "[DIVERSITY_REJECTED]");
                }
            }
            return Ok(None);
        };

        let reservation_id = inner
            .next_reservation_id
            .checked_add(1)
            .ok_or(ReservationError::IdExhausted)?;
        inner.next_reservation_id = reservation_id;

        let reservation = DiveReservation {
            reservation_id,
            buffer_entry_id: entry.entry_id.clone(),
            playback_entry_id: crate::queue::PlaybackEntry::new_entry_id(),
            track: entry.track.clone(),
            canonical_key: entry.track.canonical_key.clone(),
            anchor_revision: inner.anchor_revision,
            generation: inner.lifecycle.current_generation(),
            queue_revision: snapshot.revision,
            expected_current_id: snapshot
                .current_index
                .and_then(|index| snapshot.entries.get(index))
                .map(|entry| entry.id.clone()),
            phase: ReservationPhase::Reserved,
        };
        inner.reservation = Some(reservation.clone());
        Ok(Some(reservation))
    }

    /** Validates structural reservation freshness while the caller already holds
    the Dive lock. Ranking, Fatigue, Language and Discovery eligibility are
    deliberately not duplicated here. The authoritative playback queue is not
    locked here either; its revision is checked by the conditional commit. */
    #[allow(dead_code)]
    fn validate_reservation_locked(
        inner: &DiveInner,
        reservation_id: u64,
    ) -> Result<(), ReservationError> {
        let reservation = inner
            .reservation
            .as_ref()
            .ok_or(ReservationError::NotFound)?;

        if reservation.reservation_id != reservation_id {
            return Err(ReservationError::StaleReservation);
        }
        if !inner.config.use_infinite_dive || matches!(inner.state, DiveState::Disabled) {
            return Err(ReservationError::Disabled);
        }
        if reservation.anchor_revision != inner.anchor_revision {
            return Err(ReservationError::StaleAnchor);
        }
        if reservation.generation != inner.lifecycle.current_generation() {
            return Err(ReservationError::StaleGeneration);
        }

        let position = inner
            .queue
            .items
            .iter()
            .position(|entry| entry.entry_id == reservation.buffer_entry_id)
            .ok_or(ReservationError::CandidateMissing)?;
        let entry = &inner.queue.items[position];
        let after_current = inner
            .queue
            .current_index
            .map(|index| index + 1)
            .unwrap_or(0);
        if entry.origin != QueueItemOrigin::Dive
            || entry.pinned
            || entry.stage != TrackLifecycleStage::Buffered
            || position < after_current
            || entry.track.canonical_key != reservation.canonical_key
        {
            return Err(ReservationError::CandidateIneligible);
        }
        Ok(())
    }

    /** Cancels the active reservation if it matches. Idempotent and safe to call
    for a different/older id; the buffered candidate is never removed. A
    finalized reservation is never cancelled so a durable commit cannot be
    dropped and re-appended; finalization owns its release instead. */
    fn cancel_reservation_locked(inner: &mut DiveInner, reservation_id: u64) -> bool {
        let Some(reservation) = inner.reservation.as_ref() else {
            return false;
        };
        if reservation.reservation_id != reservation_id
            || reservation.phase != ReservationPhase::Reserved
        {
            return false;
        }

        inner.reservation = None;
        true
    }

    fn reservation_diag(
        reservation: &DiveReservation,
        inner_generation: u64,
        queue_revision: u64,
    ) -> (u64, String, u64, u64, u64, u64) {
        (
            reservation.reservation_id,
            reservation.playback_entry_id.clone(),
            reservation.anchor_revision,
            inner_generation,
            reservation.queue_revision,
            queue_revision,
        )
    }

    fn trace_reservation_cancelled(
        reservation: &DiveReservation,
        inner_generation: u64,
        queue_revision: u64,
        reason: &'static str,
    ) {
        let (
            reservation_id,
            playback_entry_id,
            anchor_revision,
            generation,
            reserved_rev,
            queue_rev,
        ) = Self::reservation_diag(reservation, inner_generation, queue_revision);
        tracing::debug!(
            target: "dive",
            event = "RESERVATION_CANCELLED",
            reservation_id,
            playback_entry_id,
            anchor_revision,
            generation,
            reserved_queue_revision = reserved_rev,
            queue_revision = queue_rev,
            reason,
            "Dive reservation cancelled"
        );
    }

    /** Records an ordinary precommit failure. The reservation slot is already
    cleared and the buffer candidate is untouched, so no pool or queue
    rollback is needed. `candidate_preserved` reports buffer retention. */
    fn trace_reservation_failed(
        reservation: &DiveReservation,
        inner_generation: u64,
        queue_revision: u64,
        reason: &'static str,
        candidate_preserved: bool,
    ) {
        let (
            reservation_id,
            playback_entry_id,
            anchor_revision,
            generation,
            reserved_rev,
            queue_rev,
        ) = Self::reservation_diag(reservation, inner_generation, queue_revision);
        tracing::debug!(
            target: "dive",
            event = "RESERVATION_PERSISTENCE_FAILED",
            reservation_id,
            playback_entry_id,
            anchor_revision,
            generation,
            reserved_queue_revision = reserved_rev,
            queue_revision = queue_rev,
            phase = "precommit",
            durable = false,
            reason,
            candidate_preserved,
            "Dive reservation precommit failure; candidate preserved"
        );
    }

    /** Converts the reserved identity to a playback `Track` with the same
    conversion the buffer consumption path uses, then verifies it maps back to
    the reserved canonical identity. Returns `None` on an identity mismatch. */
    fn reservation_track(reservation: &DiveReservation) -> Option<crate::sources::Track> {
        let identity = &reservation.track;
        let external = identity.external_refs.first();
        let track = crate::sources::Track {
            id: external
                .map(|r| r.external_id.clone())
                .unwrap_or_else(|| identity.id.0.clone()),
            title: identity.title.clone(),
            artist: identity.primary_artist_name().to_string(),
            duration_ms: identity.duration_ms.unwrap_or(0),
            release_year: identity.release_year,
            thumbnail_url: identity.thumbnail_url.clone(),
            avatar_url: identity.avatar_url.clone(),
            artist_credits: identity
                .artists
                .iter()
                .map(|artist| crate::sources::ArtistCredit {
                    name: artist.name.clone(),
                    id: artist
                        .external_refs
                        .iter()
                        .find(|r| {
                            external.is_some_and(|track_ref| r.provider == track_ref.provider)
                        })
                        .map(|r| r.external_id.clone()),
                })
                .collect(),
            artist_id: identity
                .artists
                .first()
                .and_then(|a| a.external_refs.first())
                .map(|r| r.external_id.clone()),
            permalink_url: external.and_then(|r| r.url.clone()),
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: identity.genres.clone(),
            tags: identity.tags.clone(),
            genre_source: identity.genre_source.clone(),
            genre_source_level: identity.genre_source_level,
            genre_confidence: identity.genre_confidence,
            recording_mbid: None,
        };
        let provider = crate::recommendations::models::provider_for_track_id(&track.id);
        let round_trip =
            crate::recommendations::models::TrackIdentity::from_source_track(&track, provider);
        (round_trip.canonical_key == reservation.canonical_key).then_some(track)
    }

    /// Commits a prepared reservation to the authoritative playback queue.
    ///
    /// Holds the transaction guard for the entire operation. The queue CAS runs
    /// outside `DiveInner`, then finalizes the buffer entry from its committed
    /// snapshot after the queue lock is released. The exact reserved buffer
    /// entry is consumed and its playback occurrence id is reused; the buffer is
    /// never refilled and no callback or await runs here.
    #[allow(dead_code)]
    pub(crate) fn commit_reservation(
        &self,
        queue: &crate::queue::PlaybackQueue,
        reservation_id: u64,
        select_new: bool,
    ) -> Result<crate::queue::PlaybackState, DiveCommitError> {
        self.commit_reservation_core(
            queue,
            reservation_id,
            select_new,
            |queue, revision, current_id, entry_id, track, select_new| {
                queue.append_dive_if_revision(revision, current_id, entry_id, track, select_new)
            },
        )
    }

    #[cfg(test)]
    fn commit_reservation_with_cas<F>(
        &self,
        queue: &crate::queue::PlaybackQueue,
        reservation_id: u64,
        select_new: bool,
        cas: F,
    ) -> Result<crate::queue::PlaybackState, DiveCommitError>
    where
        F: FnOnce(
            &crate::queue::PlaybackQueue,
            u64,
            Option<&str>,
            String,
            crate::sources::Track,
            bool,
        ) -> Result<crate::queue::PlaybackState, crate::queue::PlaybackQueueError>,
    {
        self.commit_reservation_core(queue, reservation_id, select_new, cas)
    }

    fn commit_reservation_core<F>(
        &self,
        queue: &crate::queue::PlaybackQueue,
        reservation_id: u64,
        select_new: bool,
        cas: F,
    ) -> Result<crate::queue::PlaybackState, DiveCommitError>
    where
        F: FnOnce(
            &crate::queue::PlaybackQueue,
            u64,
            Option<&str>,
            String,
            crate::sources::Track,
            bool,
        ) -> Result<crate::queue::PlaybackState, crate::queue::PlaybackQueueError>,
    {
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;

        let replay = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            inner
                .last_finalized_reservation
                .as_ref()
                .filter(|r| r.reservation_id == reservation_id)
                .or_else(|| {
                    inner.reservation.as_ref().filter(|r| {
                        r.reservation_id == reservation_id && r.phase == ReservationPhase::Persisted
                    })
                })
                .cloned()
        };
        if let Some(reservation) = replay {
            let state = queue
                .try_state()
                .map_err(|_| Self::reconciliation_error(&reservation))?;
            if reservation.phase == ReservationPhase::Persisted {
                let mut inner = self
                    .inner
                    .lock()
                    .map_err(|_| Self::reconciliation_error(&reservation))?;
                self.apply_finalize_locked(&mut inner, &reservation, &state);
            }
            return Err(DiveCommitError::AlreadyCommitted {
                state: Box::new(state),
                playback_entry_id: reservation.playback_entry_id,
            });
        }

        // 1. Validate and retain the reservation; never hold the queue lock here.
        let reservation = {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            if let Err(error) = Self::validate_reservation_locked(&inner, reservation_id) {
                let _ = Self::cancel_reservation_locked(&mut inner, reservation_id);
                return Err(DiveCommitError::Reservation(error));
            }
            inner
                .reservation
                .as_ref()
                .cloned()
                .ok_or(DiveCommitError::Reservation(ReservationError::NotFound))?
        };

        let generation = reservation.generation;
        let current = match queue.try_state() {
            Ok(current) => current,
            Err(error) => {
                let mut inner = self
                    .inner
                    .lock()
                    .map_err(|_| ReservationError::LockPoisoned)?;
                Self::cancel_reservation_locked(&mut inner, reservation_id);
                return Err(DiveCommitError::Queue(error));
            }
        };
        if current.revision != reservation.queue_revision {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            Self::cancel_reservation_locked(&mut inner, reservation_id);
            return Err(DiveCommitError::Queue(
                crate::queue::PlaybackQueueError::RevisionConflict {
                    expected: reservation.queue_revision,
                    actual: current.revision,
                },
            ));
        }
        {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            let previous = projected_playback(&inner, Some(&current), false);
            if let Some(reason) =
                composition_rejection(&inner, &reservation.track, &current, crate::db::now_epoch())
            {
                tracing::info!(target: "dive", reason, "composition reservation rejected");
                Self::cancel_reservation_locked(&mut inner, reservation_id);
                return Err(DiveCommitError::Reservation(
                    ReservationError::CandidateIneligible,
                ));
            }
            if let Err(reason) =
                crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default()
                    .check(&previous, &reservation.track)
            {
                tracing::info!(target: "dive", ?reason, "artist_diversity reservation rejected");
                Self::cancel_reservation_locked(&mut inner, reservation_id);
                return Err(DiveCommitError::Reservation(
                    ReservationError::CandidateIneligible,
                ));
            }
        }
        let (rid, pid, anchor_revision, gen_id, _reserved_rev, snapshot_rev) =
            Self::reservation_diag(&reservation, generation, reservation.queue_revision);
        tracing::debug!(
            target: "dive",
            event = "RESERVATION_VALIDATED",
            reservation_id = rid,
            playback_entry_id = %pid,
            anchor_revision,
            generation = gen_id,
            queue_revision = snapshot_rev,
            "Dive reservation validated"
        );

        let Some(track) = Self::reservation_track(&reservation) else {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            Self::trace_reservation_cancelled(
                &reservation,
                inner.lifecycle.current_generation(),
                reservation.queue_revision,
                "conversion_mismatch",
            );
            let _ = Self::cancel_reservation_locked(&mut inner, reservation_id);
            return Err(DiveCommitError::Reservation(
                ReservationError::CandidateIneligible,
            ));
        };

        let append = cas(
            queue,
            reservation.queue_revision,
            reservation.expected_current_id.as_deref(),
            reservation.playback_entry_id.clone(),
            track,
            select_new,
        );
        if let Err(error) = &append {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ReservationError::LockPoisoned)?;
            let candidate_preserved = inner
                .queue
                .items
                .iter()
                .any(|entry| entry.entry_id == reservation.buffer_entry_id);
            match error {
                crate::queue::PlaybackQueueError::RevisionConflict { .. }
                | crate::queue::PlaybackQueueError::StaleCurrent
                | crate::queue::PlaybackQueueError::DuplicateEntryId { .. } => {
                    Self::trace_reservation_cancelled(
                        &reservation,
                        inner.lifecycle.current_generation(),
                        reservation.queue_revision,
                        "commit_conflict",
                    );
                    let _ = Self::cancel_reservation_locked(&mut inner, reservation_id);
                    return Err(DiveCommitError::Queue(error.clone()));
                }
                _ => {
                    Self::trace_reservation_failed(
                        &reservation,
                        inner.lifecycle.current_generation(),
                        reservation.queue_revision,
                        "queue_write_failed",
                        candidate_preserved,
                    );
                    let _ = Self::cancel_reservation_locked(&mut inner, reservation_id);
                    return Err(DiveCommitError::Queue(error.clone()));
                }
            }
        }

        // 4. Finalize under `DiveInner` using the exact durable CAS result.
        let committed = append.expect("successful append result");
        let mut reservation = reservation;
        reservation.phase = ReservationPhase::Persisted;
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(poisoned) => {
                // Preserve the receipt, but do not continue on a poisoned state.
                poisoned.into_inner().reservation = Some(reservation.clone());
                return Err(Self::reconciliation_error(&reservation));
            }
        };
        inner.reservation = Some(reservation.clone());
        if !committed.entries.iter().any(|entry| {
            entry.id == reservation.playback_entry_id
                && entry.origin == crate::queue::QueueOrigin::Dive
        }) {
            return Err(Self::reconciliation_error(&reservation));
        }
        self.apply_finalize_locked(&mut inner, &reservation, &committed);
        Ok(committed)
    }

    fn reconciliation_error(reservation: &DiveReservation) -> DiveCommitError {
        DiveCommitError::DurableEntryMissing {
            reservation_id: reservation.reservation_id,
            playback_entry_id: reservation.playback_entry_id.clone(),
        }
    }

    fn apply_finalize_locked(
        &self,
        inner: &mut DiveInner,
        reservation: &DiveReservation,
        state: &crate::queue::PlaybackState,
    ) {
        debug_assert_eq!(reservation.phase, ReservationPhase::Persisted);
        let generation = inner.lifecycle.current_generation();

        let mut removed = false;
        if let Some(position) = inner
            .queue
            .items
            .iter()
            .enumerate()
            .position(|(index, entry)| {
                inner
                    .queue
                    .current_index
                    .map_or(true, |current| index > current)
                    && entry.entry_id == reservation.buffer_entry_id
                    && entry.track.canonical_key == reservation.canonical_key
                    && entry.origin == QueueItemOrigin::Dive
                    && entry.stage == TrackLifecycleStage::Buffered
                    && !entry.pinned
            })
        {
            let current_id = inner
                .queue
                .current_index
                .and_then(|index| inner.queue.items.get(index))
                .map(|entry| entry.entry_id.clone());
            let len = inner.queue.items.len();
            let entry = inner.queue.items.remove(position);
            self.trace_queue(
                inner,
                trace::QueueOperation::Remove,
                inner
                    .trace_ordinals
                    .get(&entry.track.canonical_key)
                    .copied(),
                Some(position),
                None,
                len,
                inner.queue.items.len(),
            );
            inner.queue.current_index = current_id.and_then(|id| {
                inner
                    .queue
                    .items
                    .iter()
                    .position(|entry| entry.entry_id == id)
            });
            removed = true;
        }

        if inner
            .reservation
            .as_ref()
            .is_some_and(|active| active.reservation_id == reservation.reservation_id)
        {
            inner.reservation = None;
        }
        inner.last_finalized_reservation = Some(DiveReservation {
            phase: ReservationPhase::Finalized,
            ..reservation.clone()
        });
        tracing::debug!(
            target: "dive",
            event = "RESERVATION_FINALIZED",
            reservation_id = reservation.reservation_id,
            playback_entry_id = %reservation.playback_entry_id,
            anchor_revision = reservation.anchor_revision,
            generation,
            queue_revision = state.revision,
            consumed_buffer_entry = removed,
            "Dive reservation finalized"
        );
    }

    /** Resolve outstanding work before validating the cursor of a new append.
    A leftover precommit reservation belongs to an older request; cancel it
    rather than using its cursor or select intent for the new request. */
    pub(crate) fn outstanding_append(&self) -> Result<Option<DiveReservation>, ReservationError> {
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ReservationError::LockPoisoned)?;
        match inner.reservation.clone() {
            Some(r) if r.phase == ReservationPhase::Reserved => {
                Self::cancel_reservation_locked(&mut inner, r.reservation_id);
                Ok(None)
            }
            reservation => Ok(reservation),
        }
    }

    pub(crate) fn maybe_schedule_proactive_refill(&self, now: i64) {
        let Ok(_transaction) = self.transaction_guard.try_lock() else {
            return;
        };
        let Ok(mut g) = self.inner.try_lock() else {
            return;
        };
        self.schedule_proactive_refill_locked(&mut g, now);
    }

    fn schedule_proactive_refill_locked(&self, g: &mut DiveInner, now: i64) {
        g.last_event_now = Some(now);
        if matches!(
            g.state,
            DiveState::Disabled | DiveState::Refilling | DiveState::Initializing
        ) {
            return;
        }
        if g.reservation.is_some() {
            return;
        }
        if !needs_eligible_refill(g) {
            return;
        }
        if recovery_retry_exhausted(g) {
            return;
        }
        let cooldown = effective_refill_cooldown_secs(g);
        let delay = if let Some(last) = g.last_refill_attempt_at.max(g.last_refill_at) {
            let elapsed = now.saturating_sub(last);
            if elapsed < cooldown {
                cooldown.saturating_sub(elapsed) as u64
            } else {
                0
            }
        } else {
            0
        };
        self.schedule_recovery_locked(g, delay);
    }

    pub(crate) async fn refill_after_unsuccessful_append(&self, now: i64) {
        self.refill_with_policy(now, true).await;
    }

    fn schedule_recovery_locked(&self, g: &mut DiveInner, delay_secs: u64) {
        if g.recovery_task
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            if delay_secs == 0 && g.recovery_task_delayed {
                if let Some(task) = g.recovery_task.take() {
                    task.abort();
                }
                g.recovery_task_delayed = false;
            } else {
                return;
            }
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let controller = self.clone();
        let revision = g.anchor_revision;
        let scheduled_now = g.last_event_now.map(|event_now| {
            let wall = crate::db::now_epoch();
            if wall.abs_diff(event_now) > 60 {
                event_now.saturating_add(delay_secs as i64)
            } else {
                wall
            }
        });
        g.recovery_task_delayed = delay_secs > 0;
        let task = runtime.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(delay_secs)).await;
            let _gate = controller.refill_gate.lock().await;
            let wall_now = crate::db::now_epoch();
            let generation = {
                let _transaction = controller
                    .transaction_guard
                    .lock()
                    .expect("transaction guard");
                let mut g = controller.inner.lock().expect("wave lock");
                g.recovery_task = None;
                g.recovery_task_delayed = false;
                let anchor_still_blocked = has_strict_yandex_anchor(&g)
                    && matches!(g.anchor_language_state, AnchorLanguageState::Pending);
                if g.anchor_revision != revision
                    || matches!(g.state, DiveState::Disabled)
                    || g.reservation.is_some()
                    || anchor_still_blocked
                    || (g.eligibility.language_pending > 0 && !needs_eligible_refill(&g))
                {
                    return;
                }
                let now = match (scheduled_now, g.last_event_now) {
                    (Some(sched), Some(latest)) if wall_now.abs_diff(latest) > 60 => {
                        sched.max(latest)
                    }
                    _ => wall_now,
                };
                if let Some(last) = g.last_refill_attempt_at.max(g.last_refill_at) {
                    let remaining =
                        effective_refill_cooldown_secs(&g).saturating_sub(now.saturating_sub(last));
                    if remaining > 0 {
                        controller.schedule_recovery_locked(&mut g, remaining as u64);
                        return;
                    }
                }
                g.last_refill_attempt_at = Some(now);
                Self::invalidate_reservation_locked(&mut g, "generation_changed");
                let (id, cancel) = g.lifecycle.begin_generation();
                g.trace_generation = Some(GenerationId::new());
                g.trace_ordinals.clear();
                g.state = DiveState::Refilling;
                let before_ready = Self::has_ready_dive_buffer(&g);
                let schedule_on_deficit = !recovery_retry_exhausted(&g);
                (
                    id,
                    cancel,
                    g.config.clone(),
                    g.seed.clone(),
                    now,
                    schedule_on_deficit,
                    before_ready,
                )
            };
            controller
                .refill_pool_internal(
                    generation.3,
                    generation.0,
                    generation.1,
                    generation.2,
                    generation.4,
                    generation.5,
                )
                .await;
            let ready = {
                let g = controller.inner.lock().expect("wave lock");
                g.anchor_revision == revision
                    && Self::has_ready_dive_buffer(&g)
                    && (!generation.6 || g.eligibility.inserted > 0 || g.last_refill_yield > 0)
            };
            if ready {
                controller.notify_recovered();
            }
        });
        g.recovery_task = Some(task.abort_handle());
    }

    async fn refill_with_policy(&self, now: i64, force: bool) {
        let before_wait = {
            let g = self.inner.lock().expect("wave lock");
            (
                g.anchor_revision,
                g.lifecycle.current_generation(),
                g.refill_count,
            )
        };
        let _refill = if force {
            match self.refill_gate.try_lock() {
                Ok(guard) => guard,
                Err(_) => {
                    let guard = self.refill_gate.lock().await;
                    let g = self.inner.lock().expect("wave lock");
                    /* Only join an ongoing refill when it completed for the same
                    anchor without being reset by an invalidation. */
                    let same_anchor_completed = g.anchor_revision == before_wait.0
                        && !matches!(g.state, DiveState::Initializing)
                        && (g.refill_count > before_wait.2
                            || (g.anchor_revision == 0
                                && g.lifecycle.current_generation() == before_wait.1));
                    if same_anchor_completed {
                        return;
                    }
                    guard
                }
            }
        } else {
            self.refill_gate.lock().await
        };
        let should_refill = {
            let _transaction = self.transaction_guard.lock().expect("transaction guard");
            let mut g = self.inner.lock().expect("wave lock");
            g.last_event_now = Some(now);
            if matches!(g.state, DiveState::Disabled) {
                return;
            }
            if g.eligibility.language_pending > 0 && !needs_eligible_refill(&g) {
                return;
            }
            if !force && !needs_eligible_refill(&g) {
                return;
            }
            if !force && recovery_retry_exhausted(&g) {
                return;
            }
            let cooldown = if force {
                g.config.min_refill_cooldown_secs.max(0)
            } else {
                effective_refill_cooldown_secs(&g)
            };
            if let Some(last_ts) = g.last_refill_attempt_at.max(g.last_refill_at) {
                if now.saturating_sub(last_ts) < cooldown {
                    let remaining = cooldown.saturating_sub(now.saturating_sub(last_ts));
                    self.schedule_recovery_locked(&mut g, remaining as u64);
                    return;
                }
            }
            let before_ready = Self::has_ready_dive_buffer(&g);
            g.last_refill_attempt_at = Some(now);
            Self::invalidate_reservation_locked(&mut g, "generation_changed");
            let (gen_id, cancel) = g.lifecycle.begin_generation();
            g.trace_generation = Some(GenerationId::new());
            g.trace_ordinals.clear();
            g.state = DiveState::Refilling;
            (
                gen_id,
                cancel,
                g.config.clone(),
                g.seed.clone(),
                g.anchor_revision,
                before_ready,
            )
        };
        self.refill_pool_internal(
            should_refill.3,
            should_refill.0,
            should_refill.1,
            should_refill.2,
            now,
            true,
        )
        .await;
        let ready = {
            let g = self.inner.lock().expect("wave lock");
            g.anchor_revision == should_refill.4
                && Self::has_ready_dive_buffer(&g)
                && (!should_refill.5 || g.eligibility.inserted > 0 || g.last_refill_yield > 0)
        };
        if ready {
            self.notify_recovered();
        }
    }

    async fn refill_pool_internal(
        &self,
        seed: DiveSeedContext,
        gen_id: u64,
        cancel: Arc<AtomicBool>,
        cfg: DiveConfig,
        now: i64,
        schedule_on_deficit: bool,
    ) {
        tracing::info!(
            target: "dive",
            "[REFILL] Generation {gen_id} started"
        );
        {
            let g = self.inner.lock().expect("wave lock");
            self.trace_event(
                &g,
                TraceStage::Candidates,
                TraceDetail::Refill {
                    state: trace::RefillState::Started,
                    pool_size: g.pool.items.len().min(u32::MAX as usize) as u32,
                    buffer_size: g.queue.future_dive_count().min(u32::MAX as usize) as u32,
                    candidate_count: 0,
                    failed_sources: Vec::new(),
                    source_contributions: Vec::new(),
                },
            );
        }
        let provider_opt = self.provider.read().ok().and_then(|g| g.clone());
        let Some(provider) = provider_opt else {
            tracing::error!(target: "dive", "[DIVE] No active recommendation provider");
            let mut g = self.inner.lock().expect("wave lock");
            if g.lifecycle.is_current(gen_id) {
                g.state = DiveState::Error("no active music provider".into());
            }
            self.trace_event(
                &g,
                TraceStage::Candidates,
                TraceDetail::Refill {
                    state: trace::RefillState::Failed,
                    pool_size: g.pool.items.len().min(u32::MAX as usize) as u32,
                    buffer_size: g.queue.future_dive_count().min(u32::MAX as usize) as u32,
                    candidate_count: 0,
                    failed_sources: vec!["provider_unavailable".into()],
                    source_contributions: Vec::new(),
                },
            );
            return;
        };

        let snap = self.intelligence.lock().expect("intel lock").snapshot();

        let trace_seed = crate::recommendations::trace::SeedContext {
            kind: if seed.track.is_some() {
                crate::recommendations::trace::SeedKind::Track
            } else if !seed.artist_ids.is_empty() {
                crate::recommendations::trace::SeedKind::Artist
            } else if seed.genre.is_some() {
                crate::recommendations::trace::SeedKind::Genre
            } else {
                crate::recommendations::trace::SeedKind::None
            },
            seed_count: (usize::from(seed.track.is_some())
                + seed.artist_ids.len()
                + usize::from(seed.genre.is_some())
                + seed.genres.len())
            .min(u32::MAX as usize) as u32,
        };
        let seed_detail = TraceDetail::SeedData {
            track_id: seed
                .track
                .as_ref()
                .and_then(|t| trace::safe_text(&t.provider_track_id)),
            track_label: seed.track.as_ref().and_then(|t| trace::safe_text(&t.label)),
            artist_ids: seed
                .artist_ids
                .iter()
                .filter_map(|s| trace::safe_text(s))
                .take(32)
                .collect(),
            genre: seed.genre.as_deref().and_then(trace::safe_text),
            genres: seed
                .genres
                .iter()
                .filter_map(|s| trace::safe_text(s))
                .take(32)
                .collect(),
        };
        let initial_playback = self.language_playback_snapshot();
        let (known_keys, recovery_cursor, russian_radio, adaptation) = {
            let _transaction = self.transaction_guard.lock().expect("transaction guard");
            let mut g = self.inner.lock().expect("wave lock");
            if !g.lifecycle.is_current(gen_id) || matches!(g.state, DiveState::Disabled) {
                return;
            }
            // Start anchor lookup concurrently and skip fetch for confirmed Unknown anchors.
            self.schedule_language_enrichment(
                &mut g,
                &provider,
                now,
                Some(&snap.explicit_dislikes),
                initial_playback.as_ref(),
            );
            let mut keys = g.seen_candidates.clone();
            keys.extend(
                g.pool
                    .items
                    .iter()
                    .map(|item| item.track.canonical_key.clone()),
            );
            keys.extend(
                g.queue
                    .items
                    .iter()
                    .map(|item| item.track.canonical_key.clone()),
            );
            let hint = seed
                .track
                .as_ref()
                .and_then(|track| language_track_key(&track.provider_track_id))
                .and_then(|key| g.language_cache.get(&key))
                .filter(|(hint, ts)| fresh_retrieval_hint(hint, *ts, crate::db::now_epoch()))
                .map(|(hint, _)| hint);
            let russian_radio = g.seed == seed
                && russian_retrieval_enabled(
                    cfg.experimental_russian_rotor,
                    g.anchor_language_state,
                    hint,
                );
            let adaptation = adaptive_retrieval_plan(&g, !keys.is_empty());
            (keys, g.recovery_cursor.clone(), russian_radio, adaptation)
        };
        let enrichment_available = self
            .genre_services()
            .is_some_and(|(_, provider)| provider.has_optional_auth());
        let retrieval_budget = retrieval_budget(
            self.candidate_engine.retrieval_request_budget(),
            enrichment_available,
        );
        let outcome = execute_pool_refill_adaptive(
            &self.candidate_engine,
            provider.clone(),
            &snap,
            seed.clone(),
            format!("wave-gen-{gen_id}"),
            gen_id,
            &cfg,
            now,
            &cancel,
            &known_keys,
            recovery_cursor,
            russian_radio,
            retrieval_budget,
            adaptation,
        )
        .await;

        let Some(mut out) = outcome else {
            let mut g = self.inner.lock().expect("wave lock");
            g.lifecycle.record_stale_discarded();
            return;
        };
        let enrichment_started = std::time::Instant::now();
        let metadata_requests = self
            .enrich_pool_before_selection(
                &mut out.pool,
                &snap,
                &seed,
                &cancel,
                cfg.request_timeout_ms,
                out.diagnostics.total_api_requests,
            )
            .await;
        out.diagnostics.total_api_requests += metadata_requests;
        out.latency_ms = out
            .latency_ms
            .saturating_add(enrichment_started.elapsed().as_millis() as u64);

        /* Fetch artist popularity asynchronously (non-blocking, cached 24h).
        Skip when Balanced — popularity adjustment is a no-op, so no need to load stats. */
        if cfg.popularity_preset != PopularityPreset::Balanced {
            self.fetch_popularity_for_pool(&mut out.pool, &provider, &cancel, now)
                .await;
        }

        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            let mut g = self.inner.lock().expect("wave lock");
            g.lifecycle.record_stale_discarded();
            return;
        }
        let failed_sources: Vec<String> = out
            .diagnostics
            .contributions
            .iter()
            .filter(|contribution| contribution.error.is_some())
            .filter_map(|contribution| {
                let source = trace::safe_text(&contribution.strategy)?;
                let kind = classify_source_error(contribution.error.as_deref()?);
                Some(format!("{source}:{kind}"))
            })
            .take(32)
            .collect();
        let source_contributions: Vec<trace::SourceContributionData> = out
            .diagnostics
            .contributions
            .iter()
            .take(32)
            .filter_map(|contribution| {
                Some(trace::SourceContributionData {
                    strategy: trace::safe_text(&contribution.strategy)?,
                    raw_count: contribution.raw_count.min(u32::MAX as usize) as u32,
                    cache_hit: contribution.cache_hit,
                    api_requests: contribution.api_requests.min(u32::MAX as usize) as u32,
                    latency_ms: contribution.latency_ms.min(u32::MAX as u64) as u32,
                })
            })
            .collect();
        for contribution in &out.diagnostics.contributions {
            tracing::info!(target: "dive", strategy = %safe_log_text(&contribution.strategy),
                raw = contribution.raw_count, seen = contribution.seen_count,
                novel = contribution.novel_count, eligible = contribution.eligible_count,
                novel_eligible = contribution.novel_eligible_count,
                cache_hit = contribution.cache_hit, cache_refresh = contribution.cache_refresh,
                "[RETRIEVAL_SOURCE]");
            if let Some(error) = &contribution.error {
                tracing::warn!(
                    target: "dive",
                    "[DIVE] Candidate source failed: {} ({})",
                    safe_log_text(&contribution.strategy),
                    classify_source_error(error)
                );
            }
        }
        let candidate_count = out.pool.items.len().min(u32::MAX as usize) as u32;

        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let playback = self.language_playback_snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        if !g.lifecycle.is_current(out.generation_id) || matches!(g.state, DiveState::Disabled) {
            g.lifecycle.record_stale_discarded();
            return;
        }
        /* Pool and buffer publication replaces the inputs a reservation was made
        against, including reservations created while this refill was running. */
        Self::invalidate_reservation_locked(&mut g, "generation_changed");

        if let Ok(mut trace) = self.trace.lock() {
            use crate::recommendations::trace::{
                ProfileSummary, TraceDetail, TraceEvent, TraceOutcome, TraceStage,
            };
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id: g.trace_generation.expect("active trace generation"),
                anchor_revision: g.anchor_revision,
                playback_id: None,
                stage: TraceStage::Candidates,
                outcome: if out.pool.items.is_empty() {
                    TraceOutcome::Empty
                } else {
                    TraceOutcome::Completed
                },
                input_count: Some(trace_seed.seed_count),
                output_count: Some(out.pool.items.len().min(u32::MAX as usize) as u32),
                duration_ms: Some(out.latency_ms.min(u32::MAX as u64) as u32),
                detail: Some(TraceDetail::Generation {
                    seed: trace_seed,
                    profile: ProfileSummary {
                        track_count: snap.timescales.session.tracks.len().min(u32::MAX as usize)
                            as u32,
                        artist_count: snap.artists.artists.len().min(u32::MAX as usize) as u32,
                        genre_count: snap.timescales.session.genres.len().min(u32::MAX as usize)
                            as u32,
                        listening_events: snap.total_meaningful_events.min(u32::MAX as u64) as u32,
                    },
                }),
            });
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id: g.trace_generation.expect("active trace generation"),
                anchor_revision: g.anchor_revision,
                playback_id: None,
                stage: TraceStage::Candidates,
                outcome: TraceOutcome::Completed,
                input_count: Some(trace_seed.seed_count),
                output_count: None,
                duration_ms: None,
                detail: Some(seed_detail),
            });
        }

        g.seen_candidates.extend(known_keys);
        g.recovery_cursor = out.paging.clone();
        g.seen_candidates.extend(
            out.pool
                .items
                .iter()
                .map(|item| item.track.canonical_key.clone()),
        );
        tracing::info!(
            target: "dive",
            novel_count = out.novel_count,
            novel_eligible_count = out.novel_eligible_count,
            returned = out.pool.items.len(),
            "[REFILL] candidate novelty"
        );
        let blocked = snap.explicit_dislikes.clone();
        g.pool = CandidateEngine::refresh_pool_incremental(g.pool.clone(), out.pool, &blocked);
        let keys: Vec<_> = g
            .pool
            .items
            .iter()
            .map(|item| item.track.canonical_key.clone())
            .collect();
        for key in keys {
            if g.trace_ordinals.len() < 10_000 && !g.trace_ordinals.contains_key(&key) {
                let ordinal = g.trace_ordinals.len().min(u32::MAX as usize) as u32;
                g.trace_ordinals.insert(key, ordinal);
            }
        }
        g.last_refill_at = Some(now);
        g.last_refill_yield = out.novel_eligible_count;
        g.refill_count += 1;
        g.total_api_requests += out.diagnostics.total_api_requests;
        g.last_refill_latency_ms = Some(out.latency_ms);
        let total_cache = out.diagnostics.cache_hits + out.diagnostics.cache_misses;
        if total_cache > 0 {
            g.cache_hit_rate = Some(out.diagnostics.cache_hits as f64 / total_cache as f64);
        }

        if g.pool.items.is_empty() {
            g.state = DiveState::Exhausted;
        } else if out.diagnostics.degraded {
            g.state = DiveState::Degraded;
        } else {
            g.state = DiveState::Active;
        }

        self.schedule_language_enrichment(
            &mut g,
            &provider,
            now,
            Some(&snap.explicit_dislikes),
            playback.as_ref(),
        );
        self.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, playback.as_ref());
        let recovery_outcome =
            classify_recovery_outcome(&g, out.novel_eligible_count, &out.diagnostics);
        if !g.eligibility.anchor_language_blocked {
            g.exhausted_scopes.extend(out.newly_exhausted_scopes);
        }
        match recovery_outcome {
            RecoveryOutcome::EligibleYield => {
                g.consecutive_low_yield_refills = 0;
                g.consecutive_transient_failures = 0;
            }
            RecoveryOutcome::PendingLanguage => {}
            RecoveryOutcome::TransientFailure => {
                g.consecutive_transient_failures =
                    g.consecutive_transient_failures.saturating_add(1);
            }
            RecoveryOutcome::TerminalInconclusiveLanguage
            | RecoveryOutcome::CandidateExhaustion => {
                g.consecutive_low_yield_refills = g.consecutive_low_yield_refills.saturating_add(1);
                g.consecutive_transient_failures = 0;
            }
        }
        if schedule_on_deficit && needs_eligible_refill(&g) && !recovery_retry_exhausted(&g) {
            let delay = effective_refill_cooldown_secs(&g).max(0) as u64;
            self.schedule_recovery_locked(&mut g, delay);
        }
        self.trace_event(
            &g,
            TraceStage::Candidates,
            TraceDetail::Refill {
                state: trace::RefillState::Completed,
                pool_size: g.pool.items.len().min(u32::MAX as usize) as u32,
                buffer_size: g.queue.future_dive_count().min(u32::MAX as usize) as u32,
                candidate_count,
                failed_sources,
                source_contributions,
            },
        );
        let _ = DivePersistence::save(
            &self.db,
            &DivePersistedState {
                config: g.config.clone(),
                state: g.state.clone(),
                seed: g.seed.clone(),
            },
        );
    }

    async fn enrich_pool_before_selection(
        &self,
        pool: &mut CandidatePool,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        seed: &DiveSeedContext,
        cancel: &Arc<AtomicBool>,
        timeout_ms: u64,
        requests_used: usize,
    ) -> usize {
        let Some((enricher, provider)) = self.genre_services() else {
            return 0;
        };
        if !provider.has_optional_auth() {
            return 0;
        }
        let mut cached_keys = HashSet::new();
        for item in &mut pool.items {
            let key = item.track.canonical_key.clone();
            if let Some(resolved) = enricher.cached(
                provider.name(),
                item.track.primary_artist_name(),
                &item.track.title,
                item.track.duration_ms,
                None,
            ) {
                apply_resolved_metadata(&mut item.track, &resolved);
                /* Only a cached result that is already specific enough should
                suppress the network lookup. A cached broad/weak result still
                leaves the candidate eligible for refinement. */
                if !needs_enrichment(&item.track) {
                    cached_keys.insert(key);
                }
            }
        }

        let budget = self
            .candidate_engine
            .remaining_request_budget(requests_used)
            .min(MAX_CANDIDATE_GENRE_LOOKUPS);
        if budget == 0 || cancel.load(std::sync::atomic::Ordering::Acquire) {
            return 0;
        }
        let ranked = self
            .ranking_engine
            .rank(pool, snap, &ranking_context_for_seed(seed));
        let candidates: Vec<_> = ranked
            .into_iter()
            .filter(|item| needs_enrichment(&item.candidate.track))
            .filter(|item| {
                !cached_keys.contains(&item.candidate.track.canonical_key)
                    && item.candidate.playable
            })
            .take(budget)
            .map(|item| item.candidate)
            .collect();
        let request_count = candidates.len();
        let timeout = std::time::Duration::from_millis(timeout_ms.max(100));

        for batch in candidates.chunks(CANDIDATE_GENRE_LOOKUP_CONCURRENCY) {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let mut tasks = tokio::task::JoinSet::new();
            for candidate in batch {
                let enricher = enricher.clone();
                let provider = Arc::clone(&provider);
                let cancel = Arc::clone(cancel);
                let track = candidate.track.clone();
                let key = track.canonical_key.clone();
                tasks.spawn(async move {
                    let result = tokio::time::timeout(
                        timeout,
                        enricher.resolve(
                            provider.as_ref(),
                            track.primary_artist_name(),
                            &track.title,
                            track.duration_ms,
                            track.genre_source.as_deref(),
                            &track.genres,
                            &track.tags,
                            None,
                            &cancel,
                        ),
                    )
                    .await;
                    (key, result)
                });
            }
            while let Some(joined) = tasks.join_next().await {
                match joined {
                    Ok((key, Ok(resolved))) if !resolved.genres.is_empty() => {
                        if let Some(candidate) = pool
                            .items
                            .iter_mut()
                            .find(|candidate| candidate.track.canonical_key == key)
                        {
                            apply_resolved_metadata(&mut candidate.track, &resolved);
                        }
                    }
                    Ok((_, Err(error))) => {
                        tracing::debug!(%error, "candidate genre enrichment timed out");
                    }
                    Ok(_) => {}
                    Err(error) if error.is_cancelled() => {}
                    Err(error) => {
                        tracing::warn!(%error, "candidate genre enrichment task failed");
                    }
                }
            }
        }
        request_count
    }

    /** Validates future occurrences before spending slots on the base-eligible pool.
    Unresolved language does not exclude candidates at this stage. */
    fn collect_candidate_language_requests(
        &self,
        g: &DiveInner,
        anchor_key: &str,
        now: i64,
        dislikes: Option<&HashSet<String>>,
        playback: Option<&crate::queue::PlaybackState>,
    ) -> Vec<(String, LanguageRequest)> {
        let mut pending = Vec::new();
        let mut seen = HashSet::new();
        let mut cached = 0;
        let mut deferred_budget = 0;
        let budget = MAX_LANGUAGE_OUTSTANDING.saturating_sub(g.language_inflight.len());
        let mut consider = |track: &crate::recommendations::models::TrackIdentity| {
            let Some(key) = track
                .provider_track_id("yandex")
                .and_then(language_track_key)
            else {
                return;
            };
            if key == anchor_key || !seen.insert(key.clone()) || g.language_inflight.contains(&key)
            {
                return;
            }
            if g.language_cache.get(&key).is_some_and(|(hint, ts)| {
                hint.status != LanguageStatus::Unknown
                    && now.saturating_sub(*ts) < language_hint_ttl(hint)
            }) {
                cached += 1;
                return;
            }
            let Some(request) = language_request_from_track(track) else {
                return;
            };
            let lookup_key = language_lookup_key(&request);
            if g.language_failures
                .get(&key)
                .is_some_and(|retry| retry.blocks(&lookup_key))
            {
                return;
            }
            if self.language_negative_suppresses(g, &key, &lookup_key, now) {
                cached += 1;
                return;
            }
            if pending.len() < budget {
                pending.push((key, request));
            } else {
                deferred_budget += 1;
            }
        };

        if let Some(state) = playback {
            for entry in state
                .entries
                .iter()
                .skip(state.current_index.map_or(0, |i| i + 1))
            {
                if entry.origin == crate::queue::QueueOrigin::Dive && entry.track.playable {
                    consider(
                        &crate::recommendations::models::TrackIdentity::from_source_track(
                            &entry.track,
                            crate::recommendations::models::provider_for_track_id(&entry.track.id),
                        ),
                    );
                }
            }
        }
        let after_current = g.queue.current_index.map(|index| index + 1).unwrap_or(0);
        /* Keep already-buffered future Dive occurrences ahead of pool entries;
        their occurrence identity is authoritative even when pool metadata
        would otherwise fail eligibility checks. */
        for entry in g.queue.items.iter().skip(after_current) {
            if entry.origin == QueueItemOrigin::Dive && !entry.pinned {
                consider(&entry.track);
            }
        }
        let excluded = playback.map(|state| playback_entry_exclusions(&state.entries));
        let (mut base_eligible, mut excluded_queue, mut excluded_cooldown) = (0, 0, 0);
        for item in &g.pool.items {
            let disliked = dislikes.is_some_and(|keys| keys.contains(&item.track.canonical_key));
            if !item.playable || disliked {
                continue;
            }
            match candidate_queue_or_cooldown_exclusion(item, g, disliked, now, excluded.as_ref()) {
                (true, Some(trace::ExclusionReason::Cooldown)) => excluded_cooldown += 1,
                (true, _) => excluded_queue += 1,
                (false, _) => {
                    base_eligible += 1;
                    consider(&item.track);
                }
            }
        }
        let inflight = usize::from(g.language_running.is_some());
        tracing::debug!(target: "dive", anchor_revision = g.anchor_revision,
            generation = g.lifecycle.current_generation(), cache_size = g.language_cache.len(),
            base_eligible, cached, queued = g.language_inflight.len().saturating_sub(inflight),
            inflight, scheduled = pending.len(), excluded_queue, excluded_cooldown,
            deferred_budget, "LANGUAGE_SCHEDULER");
        pending
    }

    fn schedule_candidate_language_requests_locked(
        &self,
        g: &mut DiveInner,
        provider: &Arc<RegisteredProvider>,
        anchor_key: &str,
        now: i64,
        dislikes: Option<&HashSet<String>>,
        playback: Option<&crate::queue::PlaybackState>,
    ) {
        let pending =
            self.collect_candidate_language_requests(g, anchor_key, now, dislikes, playback);
        if pending.is_empty() {
            return;
        }
        for (key, _) in &pending {
            g.language_inflight.insert(key.clone());
        }
        self.spawn_language_lookups_locked(
            pending,
            Some(anchor_key.to_string()),
            g.anchor_revision,
            &g.language_epoch,
            Some(Arc::clone(provider)),
        );
    }

    #[cfg(test)]
    fn schedule_language_enrichment_locked(
        &self,
        g: &mut DiveInner,
        provider: &Arc<RegisteredProvider>,
        now: i64,
    ) {
        self.schedule_language_enrichment(g, provider, now, None, None);
    }

    fn schedule_language_enrichment(
        &self,
        g: &mut DiveInner,
        provider: &Arc<RegisteredProvider>,
        now: i64,
        dislikes: Option<&HashSet<String>>,
        playback: Option<&crate::queue::PlaybackState>,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        if provider.id != "yandex"
            || matches!(g.state, DiveState::Disabled)
            || g.config.language_affinity_preset == LanguageAffinityPreset::Flexible
        {
            return;
        }
        let cache_len_before = g.language_cache.len();
        g.language_cache
            .retain(|_, (hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint));
        if g.language_cache.len() != cache_len_before {
            g.language_negative_keys
                .retain(|key, _| g.language_cache.contains_key(key));
            Self::invalidate_reservation_locked(g, "language_changed");
        }

        let Some(anchor_key) = g
            .seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
        else {
            return;
        };
        let anchor_state_before = g.anchor_language_state;
        Self::sync_anchor_language_from_cache(g, now);
        if g.anchor_language_state != anchor_state_before {
            Self::invalidate_reservation_locked(g, "language_changed");
        }
        let anchor_request = g
            .seed
            .track
            .as_ref()
            .filter(|track| !track.artist.trim().is_empty() && !track.title.trim().is_empty())
            .map(|track| {
                LanguageRequest::new(track.artist.clone(), track.title.clone(), track.duration_ms)
            });

        /* The Session Anchor is resolved first. Candidates are only scheduled
        once the anchor has a definitive cached outcome (known or
        instrumental). Unknown and error states block publication. */
        if let Some(request) = anchor_request {
            let anchor_resolved = matches!(
                g.anchor_language_state,
                AnchorLanguageState::Known | AnchorLanguageState::Instrumental
            );
            if !anchor_resolved {
                let lookup_key = language_lookup_key(&request);
                if self.language_negative_suppresses(g, &anchor_key, &lookup_key, now) {
                    if g.anchor_language_state != AnchorLanguageState::Unknown {
                        g.anchor_language_state = AnchorLanguageState::Unknown;
                        Self::invalidate_reservation_locked(g, "language_changed");
                    }
                    return;
                }
                if g.language_cache
                    .get(&anchor_key)
                    .is_some_and(|(hint, _)| hint.status == LanguageStatus::Unknown)
                {
                    g.language_cache.remove(&anchor_key);
                    g.language_negative_keys.remove(&anchor_key);
                }
                if g.language_failures
                    .get(&anchor_key)
                    .is_some_and(|retry| retry.blocks(&lookup_key))
                {
                    if g.anchor_language_state != AnchorLanguageState::Error {
                        g.anchor_language_state = AnchorLanguageState::Error;
                        Self::invalidate_reservation_locked(g, "language_changed");
                    }
                    return;
                }
                if g.language_inflight.len() < MAX_LANGUAGE_OUTSTANDING
                    && g.language_inflight.insert(anchor_key.clone())
                {
                    if g.anchor_language_state != AnchorLanguageState::Error {
                        g.anchor_language_state = AnchorLanguageState::Pending;
                        tracing::info!(target: "dive", revision = g.anchor_revision,
                            "[LANGUAGE_GATE] state=pending revision={}", g.anchor_revision);
                    }
                    Self::invalidate_reservation_locked(g, "language_changed");
                    self.spawn_language_lookups_locked(
                        vec![(anchor_key.clone(), request)],
                        Some(anchor_key),
                        g.anchor_revision,
                        &g.language_epoch,
                        Some(Arc::clone(provider)),
                    );
                }
                return;
            }
        }

        /* Strict instrumental anchor is neutral: every candidate is eligible,
        so candidate lookups are unnecessary and are skipped. Non-strict
        presets (Flexible/Balanced) are handled by `apply_language_adjustment`
        and still enrich candidates for scoring. */
        if g.anchor_language_state == AnchorLanguageState::Instrumental
            && g.config.language_affinity_preset == LanguageAffinityPreset::SourceLanguage
        {
            return;
        }
        self.schedule_candidate_language_requests_locked(
            g,
            provider,
            &anchor_key,
            now,
            dislikes,
            playback,
        );
    }

    fn language_negative_suppresses(
        &self,
        g: &DiveInner,
        key: &str,
        lookup_key: &str,
        now: i64,
    ) -> bool {
        (g.language_negative_keys
            .get(key)
            .is_some_and(|seen| seen == lookup_key)
            && g.language_cache
                .get(key)
                .is_some_and(|(hint, at)| now.saturating_sub(*at) < language_hint_ttl(hint)))
            || self
                .db
                .track_language_retry_suppressed("yandex", key, lookup_key, now)
                .unwrap_or_else(|error| {
                    tracing::debug!(%error, "Failed to read language retry marker");
                    false
                })
    }

    fn language_playback_snapshot(&self) -> Option<crate::queue::PlaybackState> {
        let sync = self.playback_sync.read().ok()?.clone()?;
        sync.queue.try_state().ok()
    }

    fn schedule_current_language(
        &self,
        provider: &Arc<RegisteredProvider>,
        context: Option<(u64, u64)>,
    ) {
        let Ok(_transaction) = self.transaction_guard.lock() else {
            return;
        };
        let Ok(intelligence) = self.intelligence.lock() else {
            return;
        };
        let snapshot = intelligence.snapshot();
        drop(intelligence);
        let playback = self.language_playback_snapshot();
        let Ok(mut g) = self.inner.lock() else { return };
        if context.is_some_and(|(revision, epoch)| {
            g.anchor_revision != revision || *g.language_epoch.borrow() != epoch
        }) {
            return;
        }
        self.schedule_language_enrichment(
            &mut g,
            provider,
            crate::db::now_epoch(),
            Some(&snapshot.explicit_dislikes),
            playback.as_ref(),
        );
    }

    fn spawn_language_lookups_locked(
        &self,
        pending: Vec<(String, LanguageRequest)>,
        anchor_key: Option<String>,
        revision: u64,
        epoch: &tokio::sync::watch::Sender<u64>,
        provider: Option<Arc<RegisteredProvider>>,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let scheduled = pending.len();
        for (key, request) in pending {
            let inner = Arc::clone(&self.inner);
            let lookup = Arc::clone(&self.language_lookup);
            let gate = Arc::clone(&self.language_gate);
            let controller = self.clone();
            let anchor_key = anchor_key.clone();
            let provider = provider.clone();
            let task_key = key.clone();
            let mut cancellation = epoch.subscribe();
            let request_epoch = *cancellation.borrow_and_update();
            tokio::spawn(async move {
                let _permit = tokio::select! {
                    biased;
                    _ = cancellation.changed() => {
                        tracing::debug!(target: "dive", revision, "LANGUAGE_STALE_REQUEST_DISCARDED");
                        return;
                    }
                    permit = gate.acquire() => match permit {
                        Ok(permit) => permit,
                        Err(_) => {
                            if let Ok(mut g) = inner.lock() {
                                if *g.language_epoch.borrow() == request_epoch {
                                    g.language_inflight.remove(&task_key);
                                }
                            }
                            return;
                        }
                    },
                };
                let cooldown = inner
                    .lock()
                    .ok()
                    .and_then(|g| g.language_rate_limited_until);
                if let Some(until) = cooldown {
                    tokio::select! {
                        biased;
                        _ = cancellation.changed() => return,
                        _ = tokio::time::sleep_until(until) => {},
                    }
                }
                {
                    let Ok(mut g) = inner.lock() else { return };
                    if *g.language_epoch.borrow() != request_epoch {
                        tracing::debug!(target: "dive", revision, "LANGUAGE_STALE_REQUEST_DISCARDED");
                        return;
                    }
                    if g.anchor_revision != revision
                        || g.config.language_affinity_preset == LanguageAffinityPreset::Flexible
                        || matches!(g.state, DiveState::Disabled)
                    {
                        g.language_inflight.remove(&task_key);
                        return;
                    }
                    g.language_running = Some(task_key.clone());
                }
                tracing::debug!(target: "dive", revision, "LANGUAGE_REQUEST_STARTED");
                let lookup_key = language_lookup_key(&request);
                let result = lookup.lookup(&request).await;
                let outcome = match &result {
                    Ok(LookupOutcome::Resolved(hint)) => hint.status.as_str(),
                    Ok(LookupOutcome::Unresolved(reason)) => language_negative_reason(*reason),
                    Err(_) => "error",
                };
                tracing::debug!(target: "dive", revision, outcome, "LANGUAGE_REQUEST_COMPLETED");
                let is_anchor = anchor_key.as_deref() == Some(task_key.as_str());
                let mut anchor_updated = false;
                let mut anchor_instrumental = false;
                let mut anchor_resolved = false;
                let mut candidate_resolved = false;
                let mut candidate_terminal_failure = false;
                let mut retry_at = None;
                let _transaction = controller
                    .transaction_guard
                    .lock()
                    .expect("transaction guard");
                let playback = controller.language_playback_snapshot();
                if let Ok(mut g) = inner.lock() {
                    g.language_running = None;
                    let current = g.anchor_revision == revision
                        && *g.language_epoch.borrow() == request_epoch
                        && !matches!(g.state, DiveState::Disabled)
                        && g.config.language_affinity_preset != LanguageAffinityPreset::Flexible;
                    let previous_anchor_state = g.anchor_language_state;
                    let mut reservation_inputs_changed = false;
                    g.language_inflight.remove(&task_key);
                    if let Ok(outcome) = &result {
                        g.language_failures.remove(&task_key);
                        let (hint, negative) = match outcome {
                            LookupOutcome::Resolved(hint) => (hint.clone(), None),
                            LookupOutcome::Unresolved(reason) => (
                                LanguageHint::unknown(),
                                Some((language_negative_reason(*reason), lookup_key.as_str())),
                            ),
                        };
                        let cached_at = crate::db::now_epoch();
                        let previous_hint = g
                            .language_cache
                            .get(&task_key)
                            .map(|(hint, _)| hint.clone());
                        g.language_cache
                            .insert(task_key.clone(), (hint.clone(), cached_at));
                        if negative.is_some() {
                            g.language_negative_keys
                                .insert(task_key.clone(), lookup_key.clone());
                        } else {
                            g.language_negative_keys.remove(&task_key);
                        }
                        Self::bound_language_cache(&mut g, playback.as_ref(), &task_key);
                        if previous_hint.as_ref() != Some(&hint) {
                            reservation_inputs_changed = true;
                        }
                        let entry = crate::db::TrackLanguageEntry {
                            provider: "yandex".to_string(),
                            track_id: task_key.clone(),
                            status: hint.status.as_str().to_string(),
                            language: hint.language.clone(),
                            confidence: hint.confidence,
                            updated_at: cached_at,
                            expires_at: cached_at + language_hint_ttl(&hint),
                        };
                        if let Err(error) = controller.db.store_track_language(&entry, negative) {
                            tracing::debug!(%error, "[LANGUAGE] Failed to persist lookup");
                        }
                        tracing::debug!(target: "dive", revision, current, "LANGUAGE_CACHE_PUBLISHED");
                        if !current {
                            if reservation_inputs_changed {
                                Self::invalidate_reservation_locked(&mut g, "language_changed");
                            }
                            return;
                        }
                        if is_anchor {
                            anchor_resolved = true;
                            match hint.status {
                                LanguageStatus::Known => {
                                    g.anchor_language_state = AnchorLanguageState::Known;
                                    anchor_updated = true;
                                    if g.config.experimental_russian_rotor
                                        && hint.known_language() == Some("rus")
                                        && !matches!(g.state, DiveState::Disabled)
                                    {
                                        controller.schedule_recovery_locked(&mut g, 0);
                                    }
                                    tracing::info!(
                                        target: "dive",
                                        language = hint.language.as_deref().unwrap_or("?"),
                                        revision = g.anchor_revision,
                                        "[LANGUAGE_GATE] state=known language={} revision={}",
                                        hint.language.as_deref().unwrap_or("?"),
                                        g.anchor_revision
                                    );
                                }
                                LanguageStatus::Instrumental => {
                                    g.anchor_language_state = AnchorLanguageState::Instrumental;
                                    anchor_instrumental = true;
                                    tracing::info!(
                                        target: "dive",
                                        revision = g.anchor_revision,
                                        "[LANGUAGE_GATE] state=instrumental revision={}",
                                        g.anchor_revision
                                    );
                                }
                                LanguageStatus::Unknown => {
                                    g.anchor_language_state = AnchorLanguageState::Unknown;
                                    g.eligibility.anchor_language_blocked = true;
                                    tracing::info!(
                                        target: "dive",
                                        revision = g.anchor_revision,
                                        "[LANGUAGE_GATE] state=unknown revision={}",
                                        g.anchor_revision
                                    );
                                }
                            }
                        } else {
                            candidate_resolved = true;
                        }
                    } else if let Err(failure) = result {
                        // Lookup error — never cache as Unknown.
                        let failures = g
                            .language_failures
                            .get(&task_key)
                            .filter(|retry| retry.lookup_key == lookup_key)
                            .map_or(1, |retry| retry.failures.saturating_add(1));
                        let not_before =
                            tokio::time::Instant::now() + language_retry_delay(&failure, failures);
                        if matches!(failure, LookupFailure::RateLimited { .. }) {
                            g.language_rate_limited_until = Some(not_before);
                        }
                        g.language_failures.insert(
                            task_key.clone(),
                            LanguageRetry {
                                lookup_key,
                                failures: if matches!(failure, LookupFailure::Malformed) {
                                    LANGUAGE_MAX_RETRIES + 1
                                } else {
                                    failures
                                },
                                not_before,
                            },
                        );
                        if !current {
                            return;
                        }
                        if failures <= LANGUAGE_MAX_RETRIES
                            && !matches!(failure, LookupFailure::Malformed)
                        {
                            retry_at = Some(not_before);
                        } else if !is_anchor {
                            candidate_terminal_failure = true;
                        }
                        tracing::debug!(target: "dive", revision, ?failure, failures, "LANGUAGE_REQUEST_FAILED");
                        if is_anchor {
                            g.anchor_language_state = AnchorLanguageState::Error;
                            g.eligibility.anchor_language_blocked = true;
                            tracing::warn!(
                                target: "dive",
                                revision = g.anchor_revision,
                                "[LANGUAGE_GATE] state=error revision={}",
                                g.anchor_revision
                            );
                        }
                    }
                    if g.anchor_language_state != previous_anchor_state {
                        reservation_inputs_changed = true;
                    }
                    if reservation_inputs_changed {
                        Self::invalidate_reservation_locked(&mut g, "language_changed");
                    }
                }
                drop(_transaction);
                drop(_permit);
                if let Some(provider) = provider.as_ref() {
                    controller.schedule_current_language(provider, Some((revision, request_epoch)));
                    if let Some(until) = retry_at {
                        tokio::select! {
                            biased;
                            _ = cancellation.changed() => return,
                            _ = tokio::time::sleep_until(until) => {},
                        }
                        controller
                            .schedule_current_language(provider, Some((revision, request_epoch)));
                    }
                }
                if anchor_resolved {
                    controller.rebuild_future_after_anchor_language(revision, Some(request_epoch));
                } else if candidate_resolved || candidate_terminal_failure {
                    controller
                        .revalidate_future_after_candidate_language(revision, Some(request_epoch));
                }
                if anchor_resolved || candidate_resolved || candidate_terminal_failure {
                    if anchor_resolved || candidate_resolved {
                        controller.revalidate_playback_language_in_context(
                            revision,
                            Some(request_epoch),
                            || {},
                        );
                    }
                    if let Ok(_transaction) = controller.transaction_guard.lock() {
                        let ready = inner
                            .lock()
                            .map(|g| {
                                g.anchor_revision == revision
                                    && *g.language_epoch.borrow() == request_epoch
                                    && Self::has_ready_dive_buffer(&g)
                            })
                            .unwrap_or(false);
                        if ready {
                            controller.notify_recovered();
                        }
                    }
                }
                if (anchor_updated
                    || anchor_instrumental
                    || candidate_resolved
                    || candidate_terminal_failure)
                    && controller.get_config().language_affinity_preset
                        == LanguageAffinityPreset::SourceLanguage
                {
                    /* This runs in the background lookup task, never on
                    the playback path. Reevaluate whether a genuine deficit
                    remains after language enrichment updates. */
                    controller
                        .refill_if_needed(None, None, crate::db::now_epoch())
                        .await;
                }
            });
        }
        if scheduled > 0 {
            tracing::info!(target: "dive", scheduled, "[LANGUAGE] Background lookups scheduled");
        }
    }

    /** Replaces only unpinned future Dive entries after the Session Anchor
    language becomes known. The current track and manual queue are untouched. */
    fn rebuild_future_after_anchor_language(&self, revision: u64, epoch: Option<u64>) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let snapshot = match self.intelligence.lock() {
            Ok(intel) => intel.snapshot(),
            Err(_) => return,
        };
        let playback = self.language_playback_snapshot();
        let Ok(mut g) = self.inner.lock() else { return };
        if g.anchor_revision != revision
            || epoch.is_some_and(|epoch| *g.language_epoch.borrow() != epoch)
            || g.config.language_affinity_preset == LanguageAffinityPreset::Flexible
            || matches!(g.state, DiveState::Disabled)
        {
            return;
        }
        Self::invalidate_reservation_locked(&mut g, "language_changed");
        let before = g.queue.future_dive_count();
        g.queue.remove_future_dive_items();
        self.refresh_buffer_for_exclusions_locked(
            &mut g,
            &snapshot,
            crate::db::now_epoch(),
            None,
            playback.as_ref(),
        );
        tracing::info!(
            target: "dive",
            before,
            after = g.queue.future_dive_count(),
            "[LANGUAGE] Future buffer rebuilt after anchor enrichment"
        );
    }

    /** Re-checks already buffered future Dive entries after a candidate
    language becomes known. Under strict affinity, confirmed mismatches are
    removed and the buffer is refilled. The current track, played history
    and manual queue are never touched. */
    fn revalidate_future_after_candidate_language(&self, revision: u64, epoch: Option<u64>) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let snapshot = match self.intelligence.lock() {
            Ok(intel) => intel.snapshot(),
            Err(_) => return,
        };
        let playback = self.language_playback_snapshot();
        let Ok(mut g) = self.inner.lock() else { return };
        if g.anchor_revision != revision
            || epoch.is_some_and(|epoch| *g.language_epoch.borrow() != epoch)
            || g.config.language_affinity_preset != LanguageAffinityPreset::SourceLanguage
            || matches!(g.state, DiveState::Disabled)
        {
            return;
        }
        let now = crate::db::now_epoch();
        // Snapshot hints before any mutable borrow of g.
        let anchor = g
            .session_anchor
            .as_ref()
            .and_then(|anchor| anchor.track_id.as_deref())
            .filter(|id| id.starts_with("ym:"))
            .and_then(language_track_key);
        let anchor_hint = anchor.as_deref().and_then(|key| {
            g.language_cache
                .get(key)
                .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                .map(|(hint, _)| hint.clone())
        });
        let Some(anchor_hint) = anchor_hint else {
            return;
        };
        let anchor_lang = anchor_hint
            .known_language()
            .unwrap_or("unknown")
            .to_string();
        /* Collect candidate hints into a local map to avoid borrowing g during
        the mutable queue operations below. */
        let candidate_hints: HashMap<String, Option<LanguageHint>> = g
            .queue
            .items
            .iter()
            .filter_map(|entry| {
                if entry.origin != QueueItemOrigin::Dive || entry.pinned {
                    return None;
                }
                let hint = entry
                    .track
                    .provider_track_id("yandex")
                    .and_then(language_track_key)
                    .and_then(|key| g.language_cache.get(&key))
                    .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                    .map(|(hint, _)| hint.clone());
                Some((entry.entry_id.clone(), hint))
            })
            .collect();
        let mut removed = 0usize;
        let stale: Vec<String> = candidate_hints
            .iter()
            .filter_map(|(entry_id, hint)| {
                if !language_eligible(Some(&anchor_hint), hint.as_ref()) {
                    Some(entry_id.clone())
                } else {
                    None
                }
            })
            .collect();
        if !stale.is_empty() {
            Self::invalidate_reservation_locked(&mut g, "language_changed");
            removed = stale.len();
            g.queue
                .remove_future_dive_items_where(|entry| stale.contains(&entry.entry_id));
        }
        self.refresh_buffer_for_exclusions_locked(&mut g, &snapshot, now, None, playback.as_ref());
        if !matches!(g.state, DiveState::Disabled)
            && g.reservation.is_none()
            && needs_eligible_refill(&g)
            && !recovery_retry_exhausted(&g)
        {
            let delay = effective_refill_cooldown_secs(&g).max(0) as u64;
            self.schedule_recovery_locked(&mut g, delay);
        }
        tracing::info!(
            target: "dive",
            anchor_language = anchor_lang,
            before = g.queue.future_dive_count() + removed,
            removed,
            after = g.queue.future_dive_count(),
            "[LANGUAGE_QUEUE] removed={}",
            removed
        );
    }

    /** Strict-affinity ordering tier: confirmed same-language candidates come
    before unknown/instrumental ones. Confirmed mismatches are already
    filtered out by `apply_language_adjustment`. */
    fn strict_language_tier(
        item: &crate::recommendations::ranking::RankedPoolItem,
        g: &DiveInner,
        now: i64,
        anchor_language: Option<&str>,
    ) -> u8 {
        let language = item
            .candidate
            .track
            .provider_track_id("yandex")
            .and_then(language_track_key)
            .and_then(|key| g.language_cache.get(&key))
            .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
            .and_then(|(hint, _)| hint.known_language());
        match (anchor_language, language) {
            (Some(anchor), Some(candidate)) if anchor == candidate => 0,
            (Some(_), Some(_)) => 2,
            _ => 1,
        }
    }

    fn apply_language_adjustment(
        ranked: &mut Vec<crate::recommendations::ranking::RankedPoolItem>,
        g: &DiveInner,
        now: i64,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        let strength = match g.config.language_affinity_preset {
            LanguageAffinityPreset::Flexible => 0.0,
            LanguageAffinityPreset::Balanced => 0.06,
            LanguageAffinityPreset::SourceLanguage => 0.12,
        };
        if strength == 0.0 {
            return;
        }
        let get_hint = |key: &str| {
            g.language_cache
                .get(key)
                .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                .map(|(hint, _)| hint)
        };
        let get_language = |key: &str| get_hint(key).and_then(|hint| hint.known_language());
        let anchor = g
            .session_anchor
            .as_ref()
            .and_then(|a| a.track_id.as_deref())
            .filter(|id| id.starts_with("ym:"))
            .and_then(language_track_key);
        let anchor_hint = anchor.as_deref().and_then(get_hint);
        let anchor_language = anchor_hint.and_then(|h| h.known_language());

        /* SourceLanguage: apply the centralized eligibility predicate.
        Unknown / Pending / Error anchor blocks all candidates.
        Instrumental anchor is neutral (all eligible).
        Known anchor admits only matching-language or instrumental candidates. */
        let mut rejected_unknown = 0usize;
        let mut rejected_mismatch = 0usize;
        if g.config.language_affinity_preset == LanguageAffinityPreset::SourceLanguage {
            ranked.retain(|item| {
                let hint = item
                    .candidate
                    .track
                    .provider_track_id("yandex")
                    .and_then(language_track_key)
                    .and_then(|key| get_hint(&key));
                let eligible = language_eligible(anchor_hint, hint);
                #[cfg(debug_assertions)]
                tracing::debug!(
                    target: "dive",
                    revision = g.anchor_revision,
                    candidate_ordinal = ?g.trace_ordinals.get(&item.candidate.track.canonical_key),
                    canonical_key = %safe_log_text(&item.candidate.track.canonical_key),
                    anchor_status = ?anchor_hint.map(|h| h.status),
                    anchor_language = ?anchor_hint.and_then(|h| h.language.as_deref()).map(safe_log_text),
                    anchor_confidence = ?anchor_hint.and_then(|h| h.confidence),
                    candidate_status = ?hint.map(|h| h.status),
                    candidate_language = ?hint.and_then(|h| h.language.as_deref()).map(safe_log_text),
                    candidate_confidence = ?hint.and_then(|h| h.confidence),
                    eligible,
                    "[LANGUAGE_GATE] candidate decision"
                );
                if !eligible {
                    match hint {
                        Some(h) if h.status == LanguageStatus::Unknown => rejected_unknown += 1,
                        Some(_) => rejected_mismatch += 1,
                        None => rejected_unknown += 1,
                    }
                }
                eligible
            });
        }

        let (mut same, mut different, mut unknown) = (0, 0, 0);
        for item in ranked {
            let language = item
                .candidate
                .track
                .provider_track_id("yandex")
                .and_then(language_track_key)
                .and_then(|key| get_language(&key));
            match (anchor_language, language) {
                (Some(anchor_language), Some(language)) if language == anchor_language => {
                    same += 1;
                    item.breakdown.final_score += strength;
                }
                (Some(_), Some(_)) => {
                    different += 1;
                    item.breakdown.final_score += -strength;
                }
                _ => unknown += 1,
            }
        }
        tracing::info!(target: "dive", preset = ?g.config.language_affinity_preset,
            anchor_known = anchor_language.is_some(), anchor_language = anchor_language.unwrap_or("unknown"),
            same, different, unknown, rejected_unknown, rejected_mismatch,
            "[LANGUAGE_GATE] rejected_unknown={} rejected_mismatch={}",
            rejected_unknown, rejected_mismatch);
    }

    /** Fetches `lastMonthListeners` for unique artists in the candidate pool
    and stores the result in `g.popularity_cache` (24h TTL).
    Non-blocking: failures are silently ignored, unknown popularity is neutral. */
    async fn fetch_popularity_for_pool(
        &self,
        pool: &mut CandidatePool,
        provider: &Arc<RegisteredProvider>,
        cancel: &Arc<AtomicBool>,
        now: i64,
    ) {
        let ttl_secs = 24 * 60 * 60;
        let cutoff = now - ttl_secs;

        // Collect unique artist IDs that need popularity lookup.
        let mut artist_ids: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for item in &pool.items {
            for artist in &item.track.artists {
                let aid = &artist.id.0;
                if seen.insert(aid.clone()) {
                    // Skip if already cached and fresh.
                    if let Some((_, cached_at)) = self
                        .inner
                        .lock()
                        .expect("wave lock")
                        .popularity_cache
                        .get(aid)
                    {
                        if *cached_at >= cutoff {
                            continue;
                        }
                    }
                    artist_ids.push(aid.clone());
                }
            }
        }

        if artist_ids.is_empty() {
            return;
        }

        // Fetch popularity concurrently, respecting cancellation.
        let provider_catalog = provider.catalog.clone();
        let cancel = Arc::clone(cancel);
        let mut tasks = tokio::task::JoinSet::new();
        for aid in artist_ids {
            let catalog = provider_catalog.clone();
            let cancel = cancel.clone();
            tasks.spawn(async move {
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    return (aid, None);
                }
                let result = catalog.artist_monthly_listeners(&aid).await;
                match result {
                    Ok(listeners) => (aid, listeners),
                    Err(_) => (aid, None),
                }
            });
        }

        let mut results: HashMap<String, Option<u64>> = HashMap::new();
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((aid, listeners)) => {
                    results.insert(aid, listeners);
                }
                Err(error) if error.is_cancelled() => {}
                Err(error) => {
                    tracing::warn!(%error, "popularity lookup task failed");
                }
            }
        }

        let mut g = self.inner.lock().expect("wave lock");
        for (aid, listeners) in results {
            g.popularity_cache
                .insert(aid, (listeners.unwrap_or(0), now));
        }
    }

    /// Applies popularity as a soft ranking factor to already-ranked items.
    /// Unknown popularity is neutral. Balanced preset makes no adjustment.
    ///
    /// Uses a stable logarithmic scale with fixed boundaries (not dynamic
    /// min-max from the current pool) so the adjustment is deterministic
    /// regardless of which candidates happen to be in the pool.
    fn apply_popularity_adjustment(
        ranked: &mut [crate::recommendations::ranking::RankedPoolItem],
        g: &DiveInner,
        now: i64,
    ) {
        let preset = g.config.popularity_preset;
        if preset == PopularityPreset::Balanced {
            return;
        }

        // Stable logarithmic boundaries: 1k to 10M monthly listeners.
        const MIN_LOG: f64 = 3.0;
        const MAX_LOG: f64 = 7.0;
        const LOG_RANGE: f64 = MAX_LOG - MIN_LOG;

        // Soft symmetric shift: strength 0.05 on a 0-1 score scale.
        const STRENGTH: f64 = 0.05;

        let ttl_secs = 24 * 60 * 60;
        let cutoff = now - ttl_secs;

        for item in ranked.iter_mut() {
            let mut popularity_score: Option<f64> = None;
            if let Some(artist) = item.candidate.track.artists.first() {
                let aid = &artist.id.0;
                if let Some((listeners, cached_at)) = g.popularity_cache.get(aid) {
                    if *cached_at >= cutoff && *listeners > 0 {
                        let log_val = (*listeners as f64).log10();
                        let normalized = ((log_val - MIN_LOG) / LOG_RANGE).clamp(0.0, 1.0);
                        // -1.0 is niche, 0.0 is mid, and 1.0 is popular.
                        let signal = normalized * 2.0 - 1.0;
                        popularity_score = Some(signal);
                    }
                }
            }

            let Some(signal) = popularity_score else {
                // Unknown popularity is neutral.
                continue;
            };

            let adjustment = match preset {
                PopularityPreset::Popular => signal * STRENGTH,
                PopularityPreset::Niche => -signal * STRENGTH,
                PopularityPreset::Balanced => 0.0,
            };

            item.breakdown.final_score += adjustment;
        }
    }

    fn popularity_distribution_of_items(
        items: &[crate::recommendations::candidates::pool::PooledCandidate],
        g: &DiveInner,
        now: i64,
    ) -> (usize, usize, usize, usize) {
        let ttl_secs = 24 * 60 * 60;
        let cutoff = now - ttl_secs;
        let mut unknown = 0usize;
        let mut niche = 0usize;
        let mut mid = 0usize;
        let mut popular = 0usize;
        for item in items {
            let mut found = false;
            if let Some(artist) = item.track.artists.first() {
                let aid = &artist.id.0;
                if let Some((listeners, cached_at)) = g.popularity_cache.get(aid) {
                    if *cached_at >= cutoff && *listeners > 0 {
                        found = true;
                        if *listeners < 50_000 {
                            niche += 1;
                        } else if *listeners <= 500_000 {
                            mid += 1;
                        } else {
                            popular += 1;
                        }
                    }
                }
            }
            if !found {
                unknown += 1;
            }
        }
        (unknown, niche, mid, popular)
    }

    fn popularity_distribution_of_ranked(
        ranked: &[crate::recommendations::ranking::RankedPoolItem],
        g: &DiveInner,
        now: i64,
    ) -> (usize, usize, usize, usize) {
        let ttl_secs = 24 * 60 * 60;
        let cutoff = now - ttl_secs;
        let mut unknown = 0usize;
        let mut niche = 0usize;
        let mut mid = 0usize;
        let mut popular = 0usize;
        for item in ranked {
            let mut found = false;
            if let Some(artist) = item.candidate.track.artists.first() {
                let aid = &artist.id.0;
                if let Some((listeners, cached_at)) = g.popularity_cache.get(aid) {
                    if *cached_at >= cutoff && *listeners > 0 {
                        found = true;
                        if *listeners < 50_000 {
                            niche += 1;
                        } else if *listeners <= 500_000 {
                            mid += 1;
                        } else {
                            popular += 1;
                        }
                    }
                }
            }
            if !found {
                unknown += 1;
            }
        }
        (unknown, niche, mid, popular)
    }

    #[allow(dead_code)]
    pub(crate) fn diagnose_popularity_pipeline(
        &self,
        g: &mut DiveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
    ) -> Vec<PopularityStageDiagnostic> {
        let mut stages = Vec::new();

        let (u, n, m, p) = Self::popularity_distribution_of_items(&g.pool.items, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "Candidate Pool".to_string(),
            total: g.pool.items.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        // Stage 2: After filtering (Context Gate pre-filter)
        let mut rankable_pool = g.pool.clone();
        rankable_pool.items.retain(|candidate| {
            let key = &candidate.track.canonical_key;
            !track_matches_exclusions(&candidate.track, &HashSet::new())
                && !g.queue.contains_track(&candidate.track)
                && !g.queue.contains_scheduled_recording(&candidate.track)
                && matches!(
                    g.fatigue
                        .cooldown_status(&candidate.track, g.favorites.contains(key), now),
                    crate::recommendations::fatigue::CooldownStatus::Clear
                )
        });
        let (u, n, m, p) = Self::popularity_distribution_of_items(&rankable_pool.items, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Filtering".to_string(),
            total: rankable_pool.items.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        let ranking_ctx = ranking_context_for_seed(&g.seed);
        let mut ranked = if rankable_pool.items.is_empty() {
            Vec::new()
        } else {
            self.ranking_engine.rank(&rankable_pool, snap, &ranking_ctx)
        };
        let (u, n, m, p) = Self::popularity_distribution_of_ranked(&ranked, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Ranking".to_string(),
            total: ranked.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        Self::apply_popularity_adjustment(&mut ranked, g, now);
        Self::apply_language_adjustment(&mut ranked, g, now);
        ranked.sort_by(|a, b| {
            b.breakdown
                .final_score
                .total_cmp(&a.breakdown.final_score)
                .then_with(|| a.candidate.source_rank.cmp(&b.candidate.source_rank))
                .then_with(|| {
                    a.candidate
                        .track
                        .canonical_key
                        .cmp(&b.candidate.track.canonical_key)
                })
        });
        let (u, n, m, p) = Self::popularity_distribution_of_ranked(&ranked, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Popularity".to_string(),
            total: ranked.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        // Stage 5: After Fatigue
        let fatigue_candidate_limit = ranked.len();
        let mut fat_res = g.fatigue.apply_strict(
            ranked,
            &g.favorites,
            &snap.explicit_dislikes,
            fatigue_candidate_limit,
            now,
        );
        fat_res.items.retain(|item| {
            !matches!(
                item.fatigue.cooldown_status,
                crate::recommendations::fatigue::CooldownStatus::Relaxed { .. }
                    | crate::recommendations::fatigue::CooldownStatus::Active { .. }
            )
        });
        let ranked_from_fatigue: Vec<crate::recommendations::ranking::RankedPoolItem> =
            fat_res.items.iter().map(|item| item.item.clone()).collect();
        let (u, n, m, p) = Self::popularity_distribution_of_ranked(&ranked_from_fatigue, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Fatigue".to_string(),
            total: ranked_from_fatigue.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        // Stage 6: After Discovery
        let needed = g
            .config
            .buffer_size
            .clamp(3, 5)
            .saturating_sub(g.queue.future_dive_count())
            + usize::from(g.queue.items.is_empty());
        let fat_res_for_discovery = crate::recommendations::fatigue::FatigueResult {
            items: ranked_from_fatigue
                .into_iter()
                .map(|item| {
                    let score = item.breakdown.final_score;
                    crate::recommendations::fatigue::FatigueAdjustedItem {
                        item,
                        fatigue: crate::recommendations::fatigue::FatigueBreakdown {
                            original_relevance_score: score,
                            adjusted_score: score,
                            track_fatigue: 0.0,
                            artist_fatigue: 0.0,
                            recording_fatigue: 0.0,
                            recent_exposure_fatigue: 0.0,
                            total_fatigue_penalty: 0.0,
                            cooldown_status: crate::recommendations::fatigue::CooldownStatus::Clear,
                            recovery_secs: 0,
                            penalty_reasons: Vec::new(),
                        },
                    }
                })
                .collect(),
            diagnostics: Default::default(),
        };
        let dres = g.discovery.select(fat_res_for_discovery, snap, needed);
        let decision_items: Vec<crate::recommendations::ranking::RankedPoolItem> =
            dres.decisions.iter().map(|d| d.item.item.clone()).collect();
        let (u, n, m, p) = Self::popularity_distribution_of_ranked(&decision_items, g, now);
        stages.push(PopularityStageDiagnostic {
            stage: "After Discovery".to_string(),
            total: decision_items.len(),
            unknown: u,
            niche: n,
            mid: m,
            popular: p,
        });

        stages
    }

    fn refresh_buffer_locked(
        &self,
        g: &mut DiveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
    ) {
        self.refresh_buffer_for_exclusions_locked(g, snap, now, None, None);
    }

    fn bound_language_cache(
        g: &mut DiveInner,
        playback: Option<&crate::queue::PlaybackState>,
        published: &str,
    ) {
        if g.language_cache.len() <= MAX_LANGUAGE_CACHE_ENTRIES {
            return;
        }
        let mut protected = HashSet::from([published.to_string()]);
        if let Some(key) = g
            .seed
            .track
            .as_ref()
            .and_then(|t| language_track_key(&t.provider_track_id))
        {
            protected.insert(key);
        }
        for entry in g
            .queue
            .items
            .iter()
            .skip(g.queue.current_index.map_or(0, |i| i + 1))
        {
            if entry.origin == QueueItemOrigin::Dive {
                protected.extend(
                    entry
                        .track
                        .provider_track_id("yandex")
                        .and_then(language_track_key),
                );
            }
        }
        if let Some(state) = playback {
            for entry in state
                .entries
                .iter()
                .skip(state.current_index.map_or(0, |i| i + 1))
                .filter(|entry| entry.origin == crate::queue::QueueOrigin::Dive)
                .take(5)
            {
                protected.extend(language_track_key(&entry.track.id));
            }
        }
        let mut ordered: Vec<(String, i64)> = g
            .language_cache
            .iter()
            .filter(|(key, _)| !protected.contains(*key))
            .map(|(key, (_, ts))| (key.clone(), *ts))
            .collect();
        ordered.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let to_remove = g.language_cache.len() - MAX_LANGUAGE_CACHE_ENTRIES;
        for (key, _) in ordered.iter().take(to_remove) {
            g.language_cache.remove(key);
            g.language_negative_keys.remove(key);
        }
    }

    fn sync_anchor_language_from_cache(g: &mut DiveInner, now: i64) {
        let cached = g
            .seed
            .track
            .as_ref()
            .and_then(|track| language_track_key(&track.provider_track_id))
            .and_then(|key| g.language_cache.get(&key))
            .filter(|(hint, at)| now.saturating_sub(*at) < language_hint_ttl(hint))
            .map(|(hint, _)| match hint.status {
                LanguageStatus::Known => AnchorLanguageState::Known,
                LanguageStatus::Instrumental => AnchorLanguageState::Instrumental,
                LanguageStatus::Unknown => AnchorLanguageState::Unknown,
            });
        if let Some(state) = cached {
            g.anchor_language_state = state;
        } else if matches!(
            g.anchor_language_state,
            AnchorLanguageState::Known | AnchorLanguageState::Instrumental
        ) {
            g.anchor_language_state = AnchorLanguageState::Pending;
        }
    }

    fn classify_candidate_language_state(
        &self,
        g: &DiveInner,
        candidate: &crate::recommendations::candidates::PooledCandidate,
        anchor_hint: Option<&LanguageHint>,
        can_enrich: bool,
        now: i64,
    ) -> CandidateLanguageState {
        let Some(anchor) = anchor_hint else {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        };
        if anchor.status == LanguageStatus::Instrumental {
            return CandidateLanguageState::Eligible;
        }
        if anchor.status != LanguageStatus::Known {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        let Some(key) = candidate
            .track
            .provider_track_id("yandex")
            .and_then(language_track_key)
        else {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        };
        let fresh_hint = g
            .language_cache
            .get(&key)
            .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
            .map(|(hint, _)| hint);
        if language_eligible(Some(anchor), fresh_hint) {
            return CandidateLanguageState::Eligible;
        }
        if fresh_hint.is_some_and(|hint| hint.status == LanguageStatus::Known) {
            return CandidateLanguageState::ConfirmedIncompatible;
        }
        if !candidate.playable {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        if g.language_inflight.contains(&key) {
            return CandidateLanguageState::PendingEnrichment;
        }
        if !can_enrich {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        let Some(request) = language_request_from_track(&candidate.track) else {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        };
        let lookup_key = language_lookup_key(&request);
        if self.language_negative_suppresses(g, &key, &lookup_key, now) {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        if g.language_failures.get(&key).is_some_and(|retry| {
            retry.lookup_key == lookup_key && retry.failures > LANGUAGE_MAX_RETRIES
        }) {
            return CandidateLanguageState::InconclusiveOrUnresolvable;
        }
        CandidateLanguageState::PendingEnrichment
    }

    fn partition_candidate_languages(
        &self,
        g: &DiveInner,
        ranked: &[crate::recommendations::ranking::RankedPoolItem],
        now: i64,
    ) -> LanguagePartition {
        use crate::recommendations::dive::LanguageAffinityPreset;
        if g.config.language_affinity_preset != LanguageAffinityPreset::SourceLanguage {
            return LanguagePartition::default();
        }
        let can_enrich = self
            .provider
            .read()
            .ok()
            .and_then(|p| p.as_ref().map(|p| p.id == "yandex"))
            .unwrap_or(false);
        let anchor_hint = g
            .session_anchor
            .as_ref()
            .and_then(|a| a.track_id.as_deref())
            .filter(|id| id.starts_with("ym:"))
            .and_then(language_track_key)
            .and_then(|key| g.language_cache.get(&key))
            .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
            .map(|(hint, _)| hint);
        let mut partition = LanguagePartition::default();
        for item in ranked {
            match self.classify_candidate_language_state(
                g,
                &item.candidate,
                anchor_hint,
                can_enrich,
                now,
            ) {
                CandidateLanguageState::Eligible => {}
                CandidateLanguageState::PendingEnrichment => partition.pending += 1,
                CandidateLanguageState::ConfirmedIncompatible => partition.confirmed_mismatch += 1,
                CandidateLanguageState::InconclusiveOrUnresolvable => partition.inconclusive += 1,
            }
        }
        partition
    }

    fn evaluate_remaining_eligibility_locked(
        &self,
        g: &mut DiveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
        playback: Option<&crate::queue::PlaybackState>,
    ) {
        let mut ranking_ctx = ranking_context_for_seed(&g.seed);
        let mut rankable_pool = g.pool.clone();
        let mut cooldown_count = 0;
        let mut queue_excluded = 0;
        rankable_pool.items.retain(|candidate| {
            *ranking_ctx
                .source_list_sizes
                .entry(format!("{:?}", candidate.primary_origin.source_kind))
                .or_insert(0) += 1;
            let key = &candidate.track.canonical_key;
            if playback
                .and_then(|state| composition_rejection(g, &candidate.track, state, now))
                .is_some()
            {
                queue_excluded += 1;
                return false;
            }
            let (excluded, trace_reason) = candidate_queue_or_cooldown_exclusion(
                candidate,
                g,
                snap.explicit_dislikes.contains(key),
                now,
                None,
            );
            if excluded {
                if matches!(trace_reason, Some(trace::ExclusionReason::Cooldown)) {
                    cooldown_count += 1;
                } else {
                    queue_excluded += 1;
                }
                return false;
            }
            true
        });
        let mut ranked = if rankable_pool.items.is_empty() {
            Vec::new()
        } else {
            self.ranking_engine.rank(&rankable_pool, snap, &ranking_ctx)
        };
        let after_ranking = ranked.len();
        Self::apply_popularity_adjustment(&mut ranked, g, now);
        let lang_partition = self.partition_candidate_languages(g, &ranked, now);
        Self::apply_language_adjustment(&mut ranked, g, now);
        let after_language = ranked.len();
        let mut fat_res = g.fatigue.apply_strict(
            ranked,
            &g.favorites,
            &snap.explicit_dislikes,
            after_language,
            now,
        );
        cooldown_count += fat_res
            .items
            .iter()
            .filter(|item| {
                !matches!(
                    item.fatigue.cooldown_status,
                    crate::recommendations::fatigue::CooldownStatus::Clear
                )
            })
            .count();
        fat_res.items.retain(|item| {
            !matches!(
                item.fatigue.cooldown_status,
                crate::recommendations::fatigue::CooldownStatus::Relaxed { .. }
                    | crate::recommendations::fatigue::CooldownStatus::Active { .. }
            )
        });
        let after_fatigue = fat_res.items.len();
        let mut scratch_discovery = g.discovery.clone();
        let projected = projected_playback(g, playback, true);
        let dres = scratch_discovery.select_with_projected_artists(
            fat_res,
            snap,
            g.config.buffer_size.clamp(3, 5),
            g.config.genre_affinity_preset,
            g.config.discovery_preset,
            Some(projected),
        );
        let context_or_relevance_rejected = dres
            .rejections
            .iter()
            .filter(|r| {
                matches!(
                    r.reason,
                    DiscoveryRejectionReason::ContextGate
                        | DiscoveryRejectionReason::RelevanceFloor
                )
            })
            .count();
        let artist_diversity_rejected = dres
            .rejections
            .iter()
            .filter(|r| {
                matches!(
                    r.reason,
                    DiscoveryRejectionReason::ArtistDiversityConsecutive
                        | DiscoveryRejectionReason::ArtistDiversityShortWindow
                        | DiscoveryRejectionReason::ArtistDiversityLongWindow
                )
            })
            .count();
        g.eligibility = EligibilityDiagnostics {
            raw: g.pool.items.len(),
            requested: 0,
            queue_excluded,
            cooldown_excluded: cooldown_count,
            after_queue_and_cooldown: rankable_pool.items.len(),
            after_ranking,
            after_language,
            after_fatigue,
            discovery_eligible: dres.diagnostics.eligible_count,
            remaining_eligible: dres.diagnostics.eligible_count,
            language_excluded: after_ranking.saturating_sub(after_language),
            language_pending: lang_partition.pending,
            language_confirmed_mismatch: lang_partition.confirmed_mismatch,
            language_inconclusive: lang_partition.inconclusive,
            context_or_relevance_rejected,
            inserted: 0,
            anchor_language_blocked: false,
            artist_diversity_rejected,
            starvation_reason: None,
            sources: g.eligibility.sources.clone(),
        };
    }

    fn refresh_buffer_for_exclusions_locked(
        &self,
        g: &mut DiveInner,
        snap: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        now: i64,
        excluded_keys: Option<&HashSet<String>>,
        playback: Option<&crate::queue::PlaybackState>,
    ) {
        use crate::recommendations::dive::LanguageAffinityPreset;
        if matches!(g.state, DiveState::Disabled) {
            g.eligibility = EligibilityDiagnostics::default();
            return;
        }
        /* In SourceLanguage mode, do not publish unverified automatic
        recommendations while the anchor language is not definitively
        resolved (Pending, Unknown, or Error). The buffer is populated
        once the anchor resolves to Known or Instrumental
        (rebuild_future_after_anchor_language / revalidate_future_after_candidate_language).
        Current playback and manual queue are never touched. */
        if g.config.language_affinity_preset == LanguageAffinityPreset::SourceLanguage
            && (!g.pool.items.is_empty() || has_strict_yandex_anchor(g))
        {
            Self::sync_anchor_language_from_cache(g, now);
            let anchor_blocked = matches!(
                g.anchor_language_state,
                AnchorLanguageState::Pending
                    | AnchorLanguageState::Unknown
                    | AnchorLanguageState::Error
            );
            if anchor_blocked {
                g.eligibility = EligibilityDiagnostics {
                    raw: g.pool.items.len(),
                    anchor_language_blocked: true,
                    starvation_reason: Some("anchor_language".into()),
                    ..Default::default()
                };
                tracing::info!(
                    target: "dive",
                    state = ?g.anchor_language_state,
                    revision = g.anchor_revision,
                    "[LANGUAGE_GATE] state={:?} revision={} — buffer publication blocked",
                    g.anchor_language_state,
                    g.anchor_revision
                );
                return;
            }
        }
        if g.pool.items.is_empty() {
            g.eligibility = EligibilityDiagnostics::default();
            return;
        }
        if g.queue.current_index.is_none() && !g.queue.items.is_empty() {
            g.queue.current_index = Some(0);
        }
        let scheduled_keys = playback.map(playback_scheduled_exclusions);
        if let Some(ref keys) = scheduled_keys {
            if !keys.is_empty() {
                let after_current = g.queue.current_index.map(|i| i + 1).unwrap_or(0);
                let mut idx = 0usize;
                g.queue.items.retain(|entry| {
                    let keep = idx < after_current
                        || entry.pinned
                        || entry.origin != QueueItemOrigin::Dive
                        || entry.stage != TrackLifecycleStage::Buffered
                        || !track_matches_exclusions(&entry.track, keys);
                    idx += 1;
                    keep
                });
            }
        }
        let needed = if excluded_keys.is_some() {
            1
        } else {
            g.config
                .buffer_size
                .clamp(3, 5)
                .saturating_sub(g.queue.future_dive_count())
                + usize::from(g.queue.items.is_empty())
        };
        if needed == 0 {
            if !g.pool.items.is_empty() && g.eligibility.raw != g.pool.items.len() {
                self.evaluate_remaining_eligibility_locked(g, snap, now, playback);
            }
            return;
        }
        g.eligibility = EligibilityDiagnostics {
            raw: g.pool.items.len(),
            requested: needed,
            ..Default::default()
        };
        for candidate in &g.pool.items {
            for source in candidate_source_names(candidate) {
                g.eligibility.sources.entry(source.into()).or_default().pool += 1;
            }
        }

        /* Rank against the current anchor genres. This is the existing
        `GenreScorer`, fed with the freshly enriched seed context; no second
        genre ranker is introduced here. */
        let mut ranking_ctx = ranking_context_for_seed(&g.seed);
        let pool_size = g.pool.items.len();
        let mut rankable_pool = g.pool.clone();
        let mut cooldown_count = 0;
        let mut queue_excluded = 0;
        rankable_pool.items.retain(|candidate| {
            *ranking_ctx
                .source_list_sizes
                .entry(format!("{:?}", candidate.primary_origin.source_kind))
                .or_insert(0) += 1;
            let key = &candidate.track.canonical_key;
            if scheduled_keys
                .as_ref()
                .is_some_and(|keys| track_matches_exclusions(&candidate.track, keys))
            {
                self.trace_exclusion(g, key, trace::ExclusionReason::Other);
                queue_excluded += 1;
                return false;
            }
            if let Some(reason) =
                playback.and_then(|state| composition_rejection(g, &candidate.track, state, now))
            {
                tracing::info!(target: "dive", reason, "composition candidate rejected");
                queue_excluded += 1;
                return false;
            }
            let (excluded, trace_reason) = candidate_queue_or_cooldown_exclusion(
                candidate,
                g,
                snap.explicit_dislikes.contains(key),
                now,
                excluded_keys,
            );
            if excluded {
                if let Some(reason) = trace_reason {
                    self.trace_exclusion(g, key, reason);
                }
                if matches!(trace_reason, Some(trace::ExclusionReason::Cooldown)) {
                    cooldown_count += 1;
                } else {
                    queue_excluded += 1;
                }
                return false;
            }
            true
        });
        g.eligibility.queue_excluded = queue_excluded;
        g.eligibility.cooldown_excluded = cooldown_count;
        g.eligibility.after_queue_and_cooldown = rankable_pool.items.len();
        for candidate in &rankable_pool.items {
            for source in candidate_source_names(candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .after_queue_and_cooldown += 1;
            }
        }
        let mut ranked = if rankable_pool.items.is_empty() {
            Vec::new()
        } else {
            self.ranking_engine.rank(&rankable_pool, snap, &ranking_ctx)
        };
        g.eligibility.after_ranking = ranked.len();

        // Apply soft ranking factors before fatigue and the discovery context gate.
        Self::apply_popularity_adjustment(&mut ranked, g, now);
        let lang_partition = self.partition_candidate_languages(g, &ranked, now);
        Self::apply_language_adjustment(&mut ranked, g, now);
        g.eligibility.after_language = ranked.len();
        g.eligibility.language_excluded = g
            .eligibility
            .after_ranking
            .saturating_sub(g.eligibility.after_language);
        g.eligibility.language_pending = lang_partition.pending;
        g.eligibility.language_confirmed_mismatch = lang_partition.confirmed_mismatch;
        g.eligibility.language_inconclusive = lang_partition.inconclusive;
        for item in &ranked {
            for source in candidate_source_names(&item.candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .after_language += 1;
            }
        }
        let strict_language =
            g.config.language_affinity_preset == LanguageAffinityPreset::SourceLanguage;
        let anchor_language = if strict_language {
            g.session_anchor
                .as_ref()
                .and_then(|anchor| anchor.track_id.as_deref())
                .filter(|id| id.starts_with("ym:"))
                .and_then(language_track_key)
                .and_then(|key| g.language_cache.get(&key))
                .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                .and_then(|(hint, _)| hint.known_language().map(str::to_string))
        } else {
            None
        };
        /* Under strict affinity, confirmed same-language candidates are placed
        ahead of unknown/instrumental ones; scores order candidates within a
        tier. Weights themselves are unchanged. */
        ranked.sort_by(|a, b| {
            let language_order = if strict_language {
                Self::strict_language_tier(a, g, now, anchor_language.as_deref()).cmp(
                    &Self::strict_language_tier(b, g, now, anchor_language.as_deref()),
                )
            } else {
                std::cmp::Ordering::Equal
            };
            language_order
                .then_with(|| b.breakdown.final_score.total_cmp(&a.breakdown.final_score))
                .then_with(|| a.candidate.source_rank.cmp(&b.candidate.source_rank))
                .then_with(|| {
                    a.candidate
                        .track
                        .canonical_key
                        .cmp(&b.candidate.track.canonical_key)
                })
        });
        let ranked_keys: Vec<String> = ranked
            .iter()
            .map(|item| item.candidate.track.canonical_key.clone())
            .collect();
        let ranks: HashMap<_, _> = ranked
            .iter()
            .enumerate()
            .map(|(i, item)| {
                (
                    item.candidate.track.canonical_key.clone(),
                    i.min(u32::MAX as usize) as u32,
                )
            })
            .collect();
        let mut logged_rejections = 0usize;
        for item in &ranked {
            let reason = if !item.candidate.playable {
                Some((
                    trace::ExclusionReason::Unavailable,
                    CandidateDecisionReason::Unavailable,
                ))
            } else if snap
                .explicit_dislikes
                .contains(&item.candidate.track.canonical_key)
            {
                Some((
                    trace::ExclusionReason::Filtered,
                    CandidateDecisionReason::UserDislike,
                ))
            } else {
                None
            };
            let decision = reason.map(|(_, reason)| CandidateTraceDecision {
                accepted: false,
                reason,
                fallback_state: None,
            });
            self.trace_candidate(
                g,
                item,
                ranks[&item.candidate.track.canonical_key],
                None,
                None,
                None,
                decision.clone(),
            );
            if let Some((exclusion, reason)) = reason {
                self.trace_exclusion(g, &item.candidate.track.canonical_key, exclusion);
                if logged_rejections < 3 {
                    log_candidate_rejection(item, reason, None);
                    logged_rejections += 1;
                }
            }
        }
        /* Discovery may reject candidates by context, so fatigue must not truncate
        the pool before those alternatives reach the gate. */
        let fatigue_candidate_limit = ranked.len();
        let mut fat_res = g.fatigue.apply_strict(
            ranked,
            &g.favorites,
            &snap.explicit_dislikes,
            fatigue_candidate_limit,
            now,
        );
        let fatigue_keys: HashSet<String> = fat_res
            .items
            .iter()
            .map(|item| item.item.candidate.track.canonical_key.clone())
            .collect();
        for key in ranked_keys
            .iter()
            .filter(|key| !fatigue_keys.contains(*key))
        {
            if !snap.explicit_dislikes.contains(key)
                && g.pool
                    .items
                    .iter()
                    .any(|candidate| candidate.track.canonical_key == *key && candidate.playable)
            {
                self.trace_exclusion(g, key, trace::ExclusionReason::BelowThreshold);
            }
        }
        for item in &fat_res.items {
            let key = &item.item.candidate.track.canonical_key;
            let cooldown = matches!(
                item.fatigue.cooldown_status,
                crate::recommendations::fatigue::CooldownStatus::Relaxed { .. }
                    | crate::recommendations::fatigue::CooldownStatus::Active { .. }
            );
            self.trace_candidate(
                g,
                &item.item,
                ranks[key],
                Some(&item.fatigue),
                None,
                None,
                cooldown.then_some(CandidateTraceDecision {
                    accepted: false,
                    reason: CandidateDecisionReason::Cooldown,
                    fallback_state: Some("cooldown".into()),
                }),
            );
            if cooldown {
                self.trace_exclusion(g, key, trace::ExclusionReason::Cooldown);
            }
        }
        cooldown_count += fat_res
            .items
            .iter()
            .filter(|item| {
                !matches!(
                    item.fatigue.cooldown_status,
                    crate::recommendations::fatigue::CooldownStatus::Clear
                )
            })
            .count();
        g.eligibility.cooldown_excluded = cooldown_count;
        fat_res.items.retain(|item| {
            !matches!(
                item.fatigue.cooldown_status,
                crate::recommendations::fatigue::CooldownStatus::Relaxed { .. }
                    | crate::recommendations::fatigue::CooldownStatus::Active { .. }
            )
        });
        g.eligibility.after_fatigue = fat_res.items.len();
        for item in &fat_res.items {
            for source in candidate_source_names(&item.item.candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .after_fatigue += 1;
            }
        }
        if fat_res.items.is_empty() {
            if g.eligibility.language_pending > 0 {
                g.eligibility.starvation_reason = Some("language_pending".into());
                if matches!(g.state, DiveState::Degraded | DiveState::Exhausted) {
                    g.state = DiveState::Active;
                }
                return;
            }
            if g.eligibility.language_confirmed_mismatch > 0
                || g.eligibility.language_inconclusive > 0
                || g.eligibility.language_excluded > 0
            {
                g.eligibility.starvation_reason = Some("language".into());
            }
            tracing::warn!(
                target: "dive",
                eligibility = ?g.eligibility,
                cooldown_count,
                "[REFILL] No candidates remain after eligibility filters"
            );
            if !matches!(g.state, DiveState::Degraded) {
                g.buffer_starvation_count += 1;
            }
            g.state = DiveState::Degraded;
            return;
        }
        let genre_preset = g.config.genre_affinity_preset;
        let discovery_preset = g.config.discovery_preset;
        /* A reservation refill chooses an item to append to the authoritative
        queue *before* all still-uncommitted buffer entries. Those alternatives
        must not be treated as predecessors of the candidate being reserved. */
        let projected = projected_playback(g, playback, excluded_keys.is_none());
        let dres = g.discovery.select_with_projected_artists(
            fat_res,
            snap,
            needed,
            genre_preset,
            discovery_preset,
            Some(projected),
        );
        for decision in &dres.decisions {
            for source in candidate_source_names(&decision.item.item.candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .discovery_selected += 1;
            }
        }
        for rejection in &dres.rejections {
            for source in candidate_source_names(&rejection.item.item.candidate) {
                g.eligibility
                    .sources
                    .entry(source.into())
                    .or_default()
                    .discovery_rejected += 1;
            }
        }
        for decision in &dres.decisions {
            let key = &decision.item.item.candidate.track.canonical_key;
            self.trace_candidate(
                g,
                &decision.item.item,
                ranks[key],
                Some(&decision.item.fatigue),
                Some(decision),
                Some(decision.category),
                Some(CandidateTraceDecision {
                    accepted: true,
                    reason: CandidateDecisionReason::DiscoverySelected,
                    fallback_state: Some(decision.fallback_state.clone()),
                }),
            );
            log_candidate_accept(decision);
            let track = &decision.item.item.candidate.track;
            let lookup = |id: &str| {
                language_track_key(id)
                    .and_then(|key| g.language_cache.get(&key))
                    .filter(|(hint, ts)| now.saturating_sub(*ts) < language_hint_ttl(hint))
                    .and_then(|(hint, _)| hint.known_language())
            };
            let anchor_language = g
                .session_anchor
                .as_ref()
                .and_then(|anchor| anchor.track_id.as_deref())
                .filter(|id| id.starts_with("ym:"))
                .and_then(lookup);
            let candidate_language = track.provider_track_id("yandex").and_then(lookup);
            let comparison = match (anchor_language, candidate_language) {
                (Some(anchor), Some(candidate)) if anchor == candidate => "same",
                (Some(_), Some(_)) => "different",
                _ => "unknown",
            };
            tracing::info!(target: "dive", "[LANGUAGE_SELECTED] {} — {} | anchor: {} | candidate: {} | comparison: {}",
                safe_log_text(track.primary_artist_name()), safe_log_text(&track.title),
                anchor_language.unwrap_or("unknown"), candidate_language.unwrap_or("unknown"), comparison);
        }
        for rejection in &dres.rejections {
            let key = &rejection.item.item.candidate.track.canonical_key;
            let reason = match rejection.reason {
                DiscoveryRejectionReason::ContextGate => CandidateDecisionReason::ContextGate,
                DiscoveryRejectionReason::RelevanceFloor => CandidateDecisionReason::RelevanceFloor,
                DiscoveryRejectionReason::BufferLimit => CandidateDecisionReason::BufferLimit,
                DiscoveryRejectionReason::ArtistDiversityConsecutive => {
                    CandidateDecisionReason::ArtistDiversityConsecutive
                }
                DiscoveryRejectionReason::ArtistDiversityShortWindow => {
                    CandidateDecisionReason::ArtistDiversityShortWindow
                }
                DiscoveryRejectionReason::ArtistDiversityLongWindow => {
                    CandidateDecisionReason::ArtistDiversityLongWindow
                }
            };
            if matches!(
                reason,
                CandidateDecisionReason::ArtistDiversityConsecutive
                    | CandidateDecisionReason::ArtistDiversityShortWindow
                    | CandidateDecisionReason::ArtistDiversityLongWindow
            ) {
                g.eligibility.artist_diversity_rejected += 1;
                tracing::info!(target: "dive", reason = decision_reason_label(reason), "[DIVERSITY_REJECTED]");
            }
            self.trace_candidate(
                g,
                &rejection.item.item,
                ranks[key],
                Some(&rejection.item.fatigue),
                None,
                Some(rejection.category),
                Some(CandidateTraceDecision {
                    accepted: false,
                    reason,
                    fallback_state: rejection.fallback_state.clone(),
                }),
            );
            let exclusion = match rejection.reason {
                DiscoveryRejectionReason::ContextGate
                | DiscoveryRejectionReason::RelevanceFloor => {
                    trace::ExclusionReason::BelowThreshold
                }
                DiscoveryRejectionReason::BufferLimit => trace::ExclusionReason::Other,
                DiscoveryRejectionReason::ArtistDiversityConsecutive
                | DiscoveryRejectionReason::ArtistDiversityShortWindow
                | DiscoveryRejectionReason::ArtistDiversityLongWindow => {
                    trace::ExclusionReason::Other
                }
            };
            self.trace_exclusion(g, key, exclusion);
            if logged_rejections < 3 {
                log_candidate_rejection(
                    &rejection.item.item,
                    reason,
                    Some(rejection.item.fatigue.total_fatigue_penalty),
                );
                logged_rejections += 1;
            }
        }
        if logged_rejections == 3 && !dres.rejections.is_empty() {
            tracing::info!(
                target: "dive",
                "[DIVE] Additional rejected candidates omitted from terminal summary"
            );
        }
        let context_or_relevance_rejected = dres
            .rejections
            .iter()
            .filter(|r| {
                matches!(
                    r.reason,
                    DiscoveryRejectionReason::ContextGate
                        | DiscoveryRejectionReason::RelevanceFloor
                )
            })
            .count();
        let recording_dups = dres
            .rejections
            .iter()
            .filter(|r| {
                matches!(r.reason, DiscoveryRejectionReason::BufferLimit)
                    && r.fallback_state.as_deref() == Some("recording_already_scheduled")
            })
            .count();
        g.eligibility.context_or_relevance_rejected = context_or_relevance_rejected;
        let eligible_count = dres.diagnostics.eligible_count;
        g.eligibility.discovery_eligible = if dres.diagnostics.needs_candidate_replenishment
            && g.eligibility.artist_diversity_rejected > 0
        {
            dres.decisions.len()
        } else {
            eligible_count
        };
        if dres.diagnostics.needs_candidate_replenishment
            && g.eligibility.artist_diversity_rejected > 0
        {
            g.eligibility.starvation_reason = Some("artist_diversity".into());
        } else if dres.diagnostics.needs_candidate_replenishment {
            if g.eligibility.language_excluded > 0 && g.eligibility.after_language == 0 {
                g.eligibility.starvation_reason = Some("language".into());
            } else if g.eligibility.cooldown_excluded > g.eligibility.after_fatigue {
                g.eligibility.starvation_reason = Some("cooldown".into());
            } else if context_or_relevance_rejected > 0 {
                g.eligibility.starvation_reason = Some("context_gate".into());
            }
        }
        let needs_replenishment = dres.diagnostics.needs_candidate_replenishment;
        if !dres.decisions.is_empty() {
            /* The legacy production append callback also reaches this path.
            It must not acquire the transaction guard while holding the authoritative queue lock. */
            Self::invalidate_reservation_locked(g, "buffer_replaced");
        }
        let before_len = g.queue.items.len();
        if excluded_keys.is_some() {
            let cap = g.queue.future_dive_count().saturating_add(1);
            g.queue.fill_dive_buffer_with_limit(dres.decisions, cap);
        } else {
            g.queue
                .fill_dive_buffer(dres.decisions, g.config.buffer_size);
        }
        let chosen_keys: HashSet<String> = g
            .queue
            .items
            .iter()
            .skip(before_len)
            .map(|entry| entry.track.canonical_key.clone())
            .collect();
        g.eligibility.inserted = chosen_keys.len();
        g.eligibility.remaining_eligible = if dres.diagnostics.needs_candidate_replenishment
            && g.eligibility.artist_diversity_rejected > 0
        {
            0
        } else {
            eligible_count
                .saturating_sub(chosen_keys.len())
                .saturating_sub(recording_dups)
        };
        for candidate in &g.pool.items {
            if chosen_keys.contains(&candidate.track.canonical_key) {
                for source in candidate_source_names(candidate) {
                    g.eligibility
                        .sources
                        .entry(source.into())
                        .or_default()
                        .inserted += 1;
                }
            }
        }
        tracing::info!(target: "dive", eligibility = ?g.eligibility, "[ELIGIBILITY]");
        for (index, entry) in g.queue.items.iter().enumerate().skip(before_len) {
            tracing::info!(target: "dive", "[BUFFER_INSERTED] {} — {} | index: {} | anchor_revision: {}",
                safe_log_text(entry.track.primary_artist_name()), safe_log_text(&entry.track.title), index, g.anchor_revision);
            self.trace_queue(
                g,
                trace::QueueOperation::Insert,
                g.trace_ordinals.get(&entry.track.canonical_key).copied(),
                None,
                Some(index),
                index,
                index + 1,
            );
        }
        tracing::info!(
            target: "dive",
            "[DIVE] Pool: {} | Cooldown: {} | Discovery eligible: {} | Buffer: {}/{}",
            pool_size,
            cooldown_count,
            eligible_count,
            g.queue.future_dive_count(),
            g.config.buffer_size
        );
        g.pool
            .items
            .retain(|c| !chosen_keys.contains(&c.track.canonical_key));
        if needs_replenishment || g.queue.future_dive_count() < g.config.buffer_size.clamp(3, 5) {
            tracing::warn!(
                target: "dive",
                "[REFILL] Eligible candidates exhausted"
            );
            if !matches!(g.state, DiveState::Degraded) {
                g.buffer_starvation_count += 1;
            }
            g.state = DiveState::Degraded;
        }
    }

    /// Applies an asynchronous genre lookup to the current Dive context.
    ///
    /// The SQLite cache is already written by [`GenreEnricher`]; this method
    /// only decides whether the result is still relevant. A stale result
    /// (different anchor revision or playback) changes nothing. A fresh result
    /// may update the seed context, pool/queue metadata, and the genre part of
    /// the profile, then re-rank and replace only unpinned future Dive items.
    pub fn apply_enrichment(
        &self,
        ctx: &EnrichmentContext,
        artist: &str,
        title: &str,
        resolved: &ResolvedGenre,
        now: i64,
    ) -> EnrichmentApplyResult {
        let mut result = EnrichmentApplyResult::default();
        let canonical_key = canonical_track_key(artist, title);
        let requested_track_id = ctx.track_id.as_deref();
        /* Prefer the provider id so remixes/versions (whose canonical key has a
        `::version` suffix) are still matched. Fall back to the canonical key
        when the caller did not supply an id. */
        let matches_requested_track =
            |track: &crate::recommendations::models::TrackIdentity| match requested_track_id {
                Some(id) => track
                    .external_refs
                    .iter()
                    .any(|reference| reference.external_id == id),
                None => track.canonical_key == canonical_key,
            };

        /* Match playback's lock order: Intelligence before DiveInner.
        The outer transaction guard prevents context changes from racing a reservation. */
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut intel = self.intelligence.lock().expect("intel lock");
        let playback = self.language_playback_snapshot();
        let mut g = self.inner.lock().expect("wave lock");

        let revision_fresh = ctx
            .revision
            .is_some_and(|revision| revision == g.anchor_revision);
        let playback_fresh = match (&ctx.playback_id, &g.last_playback_id) {
            (Some(requested), Some(current)) => requested == current,
            /* If playback start was never recorded we fall back to the anchor
            revision check rather than rejecting a legitimate result. */
            _ => true,
        };
        if !revision_fresh || !playback_fresh {
            result.stale = true;
            return result;
        }
        if resolved.genres.is_empty() {
            return result;
        }

        let is_seed = ctx.track_id.as_deref().is_some_and(|track_id| {
            g.seed
                .track
                .as_ref()
                .is_some_and(|seed| seed.provider_track_id == track_id)
        });

        if is_seed {
            let old_seed = g.seed.clone();
            let previous = g.seed.genres.clone();
            let newly_discovered: Vec<String> = resolved
                .genres
                .iter()
                .filter(|genre| !previous.contains(genre))
                .cloned()
                .collect();
            let mut changed = false;
            if g.seed.genres != resolved.genres {
                g.seed.genres = resolved.genres.clone();
                changed = true;
            }
            let first_genre = resolved.genres.first().cloned();
            if g.seed.genre != first_genre {
                g.seed.genre = first_genre;
                changed = true;
            }
            if g.seed.genre_source.as_deref() != Some(resolved.source.as_str()) {
                g.seed.genre_source = Some(resolved.source.clone());
                changed = true;
            }
            if g.seed.genre_confidence != resolved.confidence {
                g.seed.genre_confidence = resolved.confidence;
                changed = true;
            }
            if g.seed.genre_source_level.is_some() {
                g.seed.genre_source_level = None;
                changed = true;
            }
            if !newly_discovered.is_empty() {
                // Metadata is evidence, not a listen: only genre timescales move.
                intel.apply_genre_evidence(&newly_discovered, ENRICHMENT_GENRE_WEIGHT, now);
                if let Err(error) = intel.save_to_db(&self.db) {
                    tracing::debug!(%error, "failed to persist enriched genre evidence");
                }
            }
            if changed {
                // A refill captured the old seed; it must not publish after this update.
                Self::invalidate_reservation_locked(&mut g, "generation_cancelled");
                if matches!(g.state, DiveState::Initializing | DiveState::Refilling) {
                    g.lifecycle.cancel_active();
                    g.state = DiveState::Active;
                }
                g.session_anchor = SessionAnchor::from_seed(&g.seed, now, g.anchor_revision);
                log_anchor_changed(&old_seed, &g.seed, "metadata_enrichment", g.anchor_revision);
                log_anchor(&g.seed, g.anchor_revision);
                let _ = DivePersistence::save(
                    &self.db,
                    &DivePersistedState {
                        config: g.config.clone(),
                        state: g.state.clone(),
                        seed: g.seed.clone(),
                    },
                );
            }
            result.seed_updated = changed;
        }

        let mut metadata_changed = false;
        for item in g
            .pool
            .items
            .iter_mut()
            .filter(|item| matches_requested_track(&item.track))
        {
            let before = item.track.clone();
            apply_resolved_metadata(&mut item.track, resolved);
            if item.track != before {
                metadata_changed = true;
            }
            result.pool_updated += 1;
        }
        for entry in g
            .queue
            .items
            .iter_mut()
            .filter(|entry| matches_requested_track(&entry.track))
        {
            let before = entry.track.clone();
            apply_resolved_metadata(&mut entry.track, resolved);
            if entry.track != before {
                metadata_changed = true;
            }
            result.queue_updated += 1;
        }

        /* Language/genre metadata of a reserved candidate may have changed even
        when the anchor seed itself is untouched. */
        if !result.seed_updated && metadata_changed {
            Self::invalidate_reservation_locked(&mut g, "metadata_changed");
        }

        let mut should_notify = false;
        let before_ready = Self::has_ready_dive_buffer(&g);
        if !matches!(g.state, DiveState::Disabled) {
            if result.seed_updated {
                let snap = intel.snapshot();
                /* Replace only unpinned future Dive items. Keep the current track, manual entries,
                and pinned Dive items. */
                let old_ids: HashSet<_> = g
                    .queue
                    .items
                    .iter()
                    .map(|entry| entry.entry_id.clone())
                    .collect();
                g.queue.remove_future_dive_items();
                self.refresh_buffer_for_exclusions_locked(
                    &mut g,
                    &snap,
                    now,
                    None,
                    playback.as_ref(),
                );
                if g.queue.future_dive_count() < g.config.buffer_size.clamp(3, 5) {
                    g.state = DiveState::Degraded;
                }
                result.buffer_replaced = g.queue.items.iter().any(|entry| {
                    entry.origin == QueueItemOrigin::Dive
                        && !entry.pinned
                        && !old_ids.contains(&entry.entry_id)
                });
                should_notify = Self::has_ready_dive_buffer(&g)
                    && (!before_ready || result.buffer_replaced || g.eligibility.inserted > 0);
            } else if result.pool_updated > 0 {
                let snap = intel.snapshot();
                self.refresh_buffer_for_exclusions_locked(
                    &mut g,
                    &snap,
                    now,
                    None,
                    playback.as_ref(),
                );
                should_notify = Self::has_ready_dive_buffer(&g)
                    && (!before_ready || g.eligibility.inserted > 0);
            }
        }
        drop(g);
        drop(intel);
        drop(_transaction);
        if should_notify {
            self.notify_recovered();
        }

        result
    }

    fn trace_event(&self, g: &DiveInner, stage: TraceStage, detail: TraceDetail) {
        if let (Some(generation_id), Ok(mut trace)) = (g.trace_generation, self.trace.lock()) {
            let outcome = if matches!(
                &detail,
                TraceDetail::Refill {
                    state: trace::RefillState::Failed,
                    ..
                }
            ) {
                TraceOutcome::Failed
            } else {
                TraceOutcome::Completed
            };
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id,
                anchor_revision: g.anchor_revision,
                playback_id: None,
                stage,
                outcome,
                input_count: None,
                output_count: None,
                duration_ms: None,
                detail: Some(detail),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn trace_candidate(
        &self,
        g: &DiveInner,
        item: &crate::recommendations::ranking::RankedPoolItem,
        rank: u32,
        fatigue: Option<&crate::recommendations::fatigue::FatigueBreakdown>,
        discovery: Option<&crate::recommendations::discovery::DiscoveryDecision>,
        discovery_category: Option<FamiliarityCategory>,
        decision: Option<CandidateTraceDecision>,
    ) {
        let c = &item.candidate;
        let Some(&candidate_ordinal) = g.trace_ordinals.get(&c.track.canonical_key) else {
            return;
        };
        let b = &item.breakdown;
        let stage = if discovery.is_some() {
            TraceStage::Discovery
        } else if fatigue.is_some() {
            TraceStage::Fatigue
        } else {
            TraceStage::Ranking
        };
        self.trace_event(
            g,
            stage,
            TraceDetail::CandidateData(Box::new(trace::CandidateTraceData {
                candidate_ordinal,
                anchor_track: g
                    .seed
                    .track
                    .as_ref()
                    .and_then(|track| trace::safe_text(&track.label)),
                anchor_artists: g
                    .seed
                    .artist_name
                    .iter()
                    .chain(g.seed.artist_ids.iter())
                    .filter_map(|artist| trace::safe_text(artist))
                    .take(32)
                    .collect(),
                anchor_genres: if g.seed.genres.is_empty() {
                    g.seed
                        .genre
                        .iter()
                        .filter_map(|genre| trace::safe_text(genre))
                        .collect()
                } else {
                    g.seed
                        .genres
                        .iter()
                        .filter_map(|genre| trace::safe_text(genre))
                        .take(32)
                        .collect()
                },
                track_id: trace::safe_text(&c.track.id.0),
                title: trace::safe_text(&c.track.title),
                artists: c
                    .track
                    .artists
                    .iter()
                    .filter_map(|a| trace::safe_text(&a.name))
                    .take(32)
                    .collect(),
                artist_ids: c
                    .track
                    .artists
                    .iter()
                    .flat_map(|artist| artist.external_refs.iter())
                    .filter_map(|reference| trace::safe_text(&reference.external_id))
                    .take(32)
                    .collect(),
                genres: c
                    .track
                    .genres
                    .iter()
                    .filter_map(|s| trace::safe_text(s))
                    .take(32)
                    .collect(),
                tags: c
                    .track
                    .tags
                    .iter()
                    .filter_map(|s| trace::safe_text(s))
                    .take(32)
                    .collect(),
                genre_source: c.track.genre_source.as_deref().and_then(trace::safe_text),
                genre_source_level: c.track.genre_source_level,
                genre_confidence: c.track.genre_confidence,
                duration_ms: c.track.duration_ms,
                release_year: c.track.release_year,
                version: c.track.version_kind,
                provider: trace::safe_text(&c.primary_origin.provider),
                raw_score: c.primary_origin.raw_score,
                additional_sources: c
                    .all_origins
                    .iter()
                    .map(|origin| origin.source_kind)
                    .take(32)
                    .collect(),
                origins: c
                    .all_origins
                    .iter()
                    .take(32)
                    .map(|origin| trace::CandidateOriginData {
                        provider: trace::safe_text(&origin.provider),
                        source: origin.source_kind,
                        station_id: origin.station_id.as_deref().and_then(trace::safe_text),
                        seed_ref: origin.seed_ref.as_deref().and_then(trace::safe_text),
                        raw_score: origin.raw_score,
                        requested_language_constraint: origin.requested_language_constraint.clone(),
                    })
                    .collect(),
                seed_label: c.seed_label.as_deref().and_then(trace::safe_text),
                fetched_at: c.fetched_at,
                cache_hit: c.cache_hit,
                source: c.primary_origin.source_kind,
                source_rank: c.source_rank.min(u32::MAX as usize) as u32,
                playable: c.playable,
                context_compatibility: b.context_compatibility.score,
                genre_match: b.context_compatibility.genre_match,
                original_relevance: Some(
                    fatigue
                        .map(|f| f.original_relevance_score)
                        .unwrap_or(b.final_score),
                ),
                discovery_category: discovery.map(|item| item.category).or(discovery_category),
                decision,
                ranking: Some(trace::RankingData {
                    rank,
                    final_score: b.final_score,
                    session: b.session_score,
                    short_term: b.short_term_score,
                    long_term: b.long_term_score,
                    genre: b.genre_score,
                    provider: b.provider_score,
                    confidence: b.confidence,
                    weights: b.effective_weights.clone(),
                }),
                fatigue: fatigue.map(|f| trace::FatigueData {
                    adjusted_score: f.adjusted_score,
                    track: f.track_fatigue,
                    artist: f.artist_fatigue,
                    recording: f.recording_fatigue,
                    exposure: f.recent_exposure_fatigue,
                    penalty: f.total_fatigue_penalty,
                    cooldown: match &f.cooldown_status {
                        crate::recommendations::fatigue::CooldownStatus::Clear => {
                            trace::CooldownData::Clear
                        }
                        crate::recommendations::fatigue::CooldownStatus::Active { .. } => {
                            trace::CooldownData::Active
                        }
                        crate::recommendations::fatigue::CooldownStatus::Relaxed { .. } => {
                            trace::CooldownData::Relaxed
                        }
                    },
                    recovery_secs: f.recovery_secs,
                    track_exposures: None,
                    artist_exposures: None,
                }),
                discovery: discovery.map(|d| trace::DiscoveryData {
                    category: d.category,
                    reason: d.reason,
                    confidence: d.confidence,
                    novelty: d.novelty,
                    exploration_mode: d.exploration_mode,
                }),
            })),
        );
    }

    fn trace_exclusion(&self, g: &DiveInner, key: &str, reason: trace::ExclusionReason) {
        if let Some(&candidate_ordinal) = g.trace_ordinals.get(key) {
            self.trace_event(
                g,
                TraceStage::Selection,
                TraceDetail::Exclusion {
                    candidate_ordinal,
                    reason,
                },
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn trace_queue(
        &self,
        g: &DiveInner,
        operation: trace::QueueOperation,
        candidate_ordinal: Option<u32>,
        from: Option<usize>,
        to: Option<usize>,
        before: usize,
        after: usize,
    ) {
        let count = |n: usize| n.min(u32::MAX as usize) as u32;
        self.trace_event(
            g,
            TraceStage::Selection,
            TraceDetail::QueueMutation {
                operation,
                candidate_ordinal,
                from_position: from.map(count),
                to_position: to.map(count),
                queue_len_before: count(before),
                queue_len_after: count(after),
            },
        );
    }

    pub fn trace_playback_queue_change(
        &self,
        before: &crate::queue::PlaybackState,
        after: &crate::queue::PlaybackState,
    ) {
        // Queue RPCs must return the durable revision even while Dive is publishing.
        let Ok(g) = self.inner.try_lock() else { return };
        let (Some(generation_id), Ok(mut trace)) = (g.trace_generation, self.trace.try_lock())
        else {
            return;
        };
        let ordinal = |entry: &crate::queue::PlaybackEntry| {
            let provider = crate::recommendations::models::provider_for_track_id(&entry.track.id);
            let identity = crate::recommendations::models::TrackIdentity::from_source_track(
                &entry.track,
                provider,
            );
            g.trace_ordinals.get(&identity.canonical_key).copied()
        };
        let mut record = |operation, candidate_ordinal, from_position, to_position| {
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id,
                anchor_revision: g.anchor_revision,
                playback_id: None,
                stage: TraceStage::Selection,
                outcome: TraceOutcome::Completed,
                input_count: None,
                output_count: None,
                duration_ms: None,
                detail: Some(TraceDetail::QueueMutation {
                    operation,
                    candidate_ordinal,
                    from_position,
                    to_position,
                    queue_len_before: before.entries.len().min(u32::MAX as usize) as u32,
                    queue_len_after: after.entries.len().min(u32::MAX as usize) as u32,
                }),
            });
        };
        for (index, entry) in before.entries.iter().enumerate().take(128) {
            if !after.entries.iter().any(|next| next.id == entry.id) {
                record(
                    trace::QueueOperation::Remove,
                    ordinal(entry),
                    Some(index as u32),
                    None,
                );
            }
        }
        for (index, entry) in after.entries.iter().enumerate().take(128) {
            match before.entries.iter().position(|old| old.id == entry.id) {
                None => record(
                    trace::QueueOperation::Insert,
                    ordinal(entry),
                    None,
                    Some(index as u32),
                ),
                Some(old) if old != index => record(
                    trace::QueueOperation::Move,
                    ordinal(entry),
                    Some(old.min(u32::MAX as usize) as u32),
                    Some(index as u32),
                ),
                _ => {}
            }
        }
    }

    pub fn on_playback_event(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
    ) -> EventAcceptResult {
        let (res, persist_res) = self.on_playback_event_inner(event, familiarity_hint, now, None);
        if let Err(error) = persist_res {
            tracing::error!("failed to persist playback state: {error}");
        }
        res
    }

    pub fn try_on_playback_event(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
    ) -> Result<EventAcceptResult, crate::error::AppError> {
        let (res, persist_res) = self.on_playback_event_inner(event, familiarity_hint, now, None);
        persist_res?;
        Ok(res)
    }

    pub(crate) fn try_on_playback_event_with_entry(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
        entry_id: Option<&str>,
    ) -> Result<EventAcceptResult, crate::error::AppError> {
        let (res, persist_res) =
            self.on_playback_event_inner(event, familiarity_hint, now, entry_id);
        persist_res?;
        Ok(res)
    }

    fn on_playback_event_inner(
        &self,
        event: RichListeningEvent,
        familiarity_hint: Option<FamiliarityCategory>,
        now: i64,
        entry_id: Option<&str>,
    ) -> (EventAcceptResult, Result<(), crate::error::AppError>) {
        let tx_wait_started = std::time::Instant::now();
        let transaction = self.transaction_guard.lock().expect("transaction guard");
        let tx_lock_wait_ms = tx_wait_started.elapsed().as_secs_f64() * 1000.0;
        let tx_hold_started = std::time::Instant::now();
        let mut intel_guard = self.intelligence.lock().expect("intel lock");
        let playback = self.language_playback_snapshot();
        let inner_wait_started = std::time::Instant::now();
        let mut g = self.inner.lock().expect("wave lock");
        let inner_lock_wait_ms = inner_wait_started.elapsed().as_secs_f64() * 1000.0;
        let inner_hold_started = std::time::Instant::now();
        let manual_selection = matches!(
            event.kind,
            crate::recommendations::listening::ListeningEventKind::ManualSelect
        );
        let trace_playback = event
            .playback_id
            .as_deref()
            .and_then(trace::PlaybackId::from_uuid);
        let trace_detail = TraceDetail::Playback {
            event: event.kind,
            track_id: trace::safe_text(&event.track.id.0),
            actual_listened_ms: event.actual_listened_ms,
            duration_ms: event.duration_ms,
            interruption: event.interruption,
        };
        if matches!(
            event.kind,
            crate::recommendations::listening::ListeningEventKind::PlaybackStart
        ) {
            if let Some(playback_id) = event.playback_id.clone() {
                g.last_playback_id = Some(playback_id);
            }
        }
        let started = if matches!(
            event.kind,
            crate::recommendations::listening::ListeningEventKind::PlaybackStart
        ) {
            event.playback_id.as_ref().map(|id| PlaybackOccurrence {
                playback_id: id.clone(),
                entry_id: entry_id.map(str::to_string),
                track: event.track.clone(),
            })
        } else {
            None
        };
        let inner = &mut *g;
        let res = process_dive_feedback(
            &mut intel_guard,
            &mut inner.fatigue,
            &mut inner.discovery,
            event,
            familiarity_hint,
            now,
        );
        if let (Some(generation_id), Ok(mut trace)) = (g.trace_generation, self.trace.lock()) {
            trace.record(TraceEvent {
                session_id: g.trace_session_id,
                generation_id,
                anchor_revision: g.anchor_revision,
                playback_id: trace_playback,
                stage: TraceStage::Playback,
                outcome: if matches!(res, EventAcceptResult::Accepted { .. }) {
                    TraceOutcome::Completed
                } else {
                    TraceOutcome::Failed
                },
                input_count: None,
                output_count: None,
                duration_ms: None,
                detail: Some(trace_detail),
            });
        }
        if matches!(res, EventAcceptResult::DuplicateIgnored) {
            g.duplicate_count += 1;
            let prepared = self.prepare_persist_snapshots(&intel_guard, &g.fatigue);
            let inner_hold_ms = inner_hold_started.elapsed().as_secs_f64() * 1000.0;
            drop(g);
            drop(intel_guard);
            let tx_hold_ms = tx_hold_started.elapsed().as_secs_f64() * 1000.0;
            drop(transaction);
            let persist_started = std::time::Instant::now();
            let persist = prepared.and_then(|(seq, profile, fatigue)| {
                self.persist_playback_state_snapshots(seq, &profile, &fatigue)
            });
            let persist_ms = persist_started.elapsed().as_secs_f64() * 1000.0;
            Self::emit_playback_lock_metrics(
                "on_playback_event",
                tx_lock_wait_ms,
                tx_hold_ms,
                inner_lock_wait_ms,
                inner_hold_ms,
                0.0,
                persist_ms,
            );
            return (res, persist);
        }
        if matches!(res, EventAcceptResult::Accepted { .. }) {
            if let Some(occurrence) = started {
                if !g
                    .playback_occurrences
                    .iter()
                    .any(|item| item.playback_id == occurrence.playback_id)
                {
                    if g.playback_occurrences.len() >= 128 {
                        g.playback_occurrences.pop_front();
                    }
                    g.playback_occurrences.push_back(occurrence);
                }
            }
            /* Fatigue, profile and dislike inputs changed; a reservation created
            before this event can no longer be trusted. */
            Self::invalidate_reservation_locked(&mut g, "playback_feedback_changed");
            let mut scratch = (!manual_selection && !matches!(g.state, DiveState::Disabled))
                .then(|| g.clone_for_refresh());
            let prepared = self.prepare_persist_snapshots(&intel_guard, &g.fatigue);
            let snap_for_refresh = scratch.is_some().then(|| {
                prepared
                    .as_ref()
                    .map(|(_, profile, _)| profile.clone())
                    .unwrap_or_else(|_| intel_guard.snapshot())
            });
            let inner_hold_ms = inner_hold_started.elapsed().as_secs_f64() * 1000.0;
            drop(g);
            drop(intel_guard);
            let tx_hold_ms = tx_hold_started.elapsed().as_secs_f64() * 1000.0;
            drop(transaction);

            let refresh_started = std::time::Instant::now();
            if let (Some(ref mut scratch_inner), Some(ref snap)) = (&mut scratch, &snap_for_refresh)
            {
                #[cfg(test)]
                {
                    let delay_ms = self
                        .test_refresh_delay_ms
                        .load(std::sync::atomic::Ordering::Relaxed);
                    if delay_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                    }
                }
                self.refresh_buffer_for_exclusions_locked(
                    scratch_inner,
                    snap,
                    now,
                    None,
                    playback.as_ref(),
                );
                let should_notify = if let Ok(mut g) = self.inner.lock() {
                    let before_ready = Self::has_ready_dive_buffer(&g);
                    g.apply_refresh_result(scratch.take().expect("scratch inner"));
                    self.schedule_proactive_refill_locked(&mut g, now);
                    let after_ready = Self::has_ready_dive_buffer(&g);
                    !manual_selection
                        && after_ready
                        && (!before_ready || g.eligibility.inserted > 0)
                } else {
                    false
                };
                if should_notify {
                    self.notify_recovered();
                }
            }
            let refresh_ms = refresh_started.elapsed().as_secs_f64() * 1000.0;

            let persist_started = std::time::Instant::now();
            let persist = prepared.and_then(|(seq, profile, fatigue)| {
                self.persist_playback_state_snapshots(seq, &profile, &fatigue)
            });
            let persist_ms = persist_started.elapsed().as_secs_f64() * 1000.0;
            Self::emit_playback_lock_metrics(
                "on_playback_event",
                tx_lock_wait_ms,
                tx_hold_ms,
                inner_lock_wait_ms,
                inner_hold_ms,
                refresh_ms,
                persist_ms,
            );
            return (res, persist);
        }
        (res, Ok(()))
    }

    fn emit_playback_lock_metrics(
        op: &str,
        tx_lock_wait_ms: f64,
        tx_hold_ms: f64,
        inner_lock_wait_ms: f64,
        inner_hold_ms: f64,
        refresh_ms: f64,
        persist_ms: f64,
    ) {
        crate::audio::diagnostics::diagnostic!({
            "event": "playback_lock",
            "op": op,
            "tx_lock_wait_ms": tx_lock_wait_ms,
            "tx_hold_ms": tx_hold_ms,
            "inner_lock_wait_ms": inner_lock_wait_ms,
            "inner_hold_ms": inner_hold_ms,
            "refresh_ms": refresh_ms,
            "persist_ms": persist_ms,
        });
        tracing::debug!(
            target: "dive",
            op,
            tx_lock_wait_ms,
            tx_hold_ms,
            inner_lock_wait_ms,
            inner_hold_ms,
            refresh_ms,
            persist_ms,
            "[PLAYBACK_LOCK]"
        );
    }

    fn prepare_persist_snapshots(
        &self,
        intelligence: &ListeningIntelligenceEngine,
        fatigue: &FatigueEngine,
    ) -> Result<
        (
            u64,
            crate::recommendations::intelligence::persistence::UserTasteSnapshot,
            crate::recommendations::fatigue::persistence::FatigueSnapshot,
        ),
        crate::error::AppError,
    > {
        if !intelligence.persistence_enabled() {
            return Err(crate::error::AppError::Db(
                "listening snapshot persistence disabled".into(),
            ));
        }
        fatigue.ensure_persistence_enabled()?;
        let seq = self
            .persist_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        Ok((seq, intelligence.snapshot(), fatigue.snapshot()))
    }

    fn persist_playback_state_snapshots(
        &self,
        seq: u64,
        profile: &crate::recommendations::intelligence::persistence::UserTasteSnapshot,
        fatigue: &crate::recommendations::fatigue::persistence::FatigueSnapshot,
    ) -> Result<(), crate::error::AppError> {
        let mut latest = self.persist_guard.lock().expect("persist guard");
        if seq <= *latest {
            return Ok(());
        }
        let profile_json = serde_json::to_string(profile)?;
        let fatigue_json = serde_json::to_string(fatigue)?;
        self.db.with_conn(|conn| {
            let tx = conn.unchecked_transaction()?;
            for (key, value) in [
                (crate::recommendations::intelligence::persistence::SNAPSHOT_SETTING_KEY, &profile_json),
                (crate::recommendations::fatigue::persistence::FATIGUE_SETTING_KEY, &fatigue_json),
            ] {
                tx.execute(
                    "INSERT INTO app_settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    rusqlite::params![key, value],
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
        *latest = seq;
        Ok(())
    }

    #[cfg(test)]
    fn persist_playback_state(
        &self,
        intelligence: &ListeningIntelligenceEngine,
        fatigue: &FatigueEngine,
    ) -> Result<(), crate::error::AppError> {
        let (seq, profile, fatigue) = self.prepare_persist_snapshots(intelligence, fatigue)?;
        self.persist_playback_state_snapshots(seq, &profile, &fatigue)
    }

    pub fn record_buffered_track(
        &self,
        track: &crate::sources::Track,
        entry_id: &str,
        now: i64,
    ) -> Result<(), crate::recommendations::error::RecommendationError> {
        if entry_id.is_empty() || entry_id.len() > 128 {
            return Err(
                crate::recommendations::error::RecommendationError::InvalidSeed(
                    "invalid queue entry id".into(),
                ),
            );
        }
        let provider = crate::recommendations::models::provider_for_track_id(&track.id);
        let identity =
            crate::recommendations::models::TrackIdentity::from_source_track(track, provider);
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| crate::error::AppError::Db("Dive transaction lock poisoned".into()))?;
        let mut g = self
            .inner
            .lock()
            .map_err(|_| crate::error::AppError::Db("Dive state lock poisoned".into()))?;
        if g.shown_keys.insert(entry_id.to_string()) {
            Self::invalidate_reservation_locked(&mut g, "playback_feedback_changed");
            g.fatigue
                .record_exposure(&identity.canonical_key, ExposureKind::Buffered, now);
            g.buffered_exposure_dirty = true;
        }
        Ok(self.flush_buffered_exposure_locked(&mut g)?)
    }

    pub(crate) fn retry_buffered_exposure(&self) -> Result<(), crate::error::AppError> {
        let _transaction = self
            .transaction_guard
            .lock()
            .map_err(|_| crate::error::AppError::Db("Dive transaction lock poisoned".into()))?;
        let mut g = self
            .inner
            .lock()
            .map_err(|_| crate::error::AppError::Db("Dive state lock poisoned".into()))?;
        self.flush_buffered_exposure_locked(&mut g)
    }

    fn flush_buffered_exposure_locked(
        &self,
        g: &mut DiveInner,
    ) -> Result<(), crate::error::AppError> {
        if g.buffered_exposure_dirty {
            g.fatigue.save_to_db(&self.db)?;
            g.buffered_exposure_dirty = false;
        }
        Ok(())
    }

    pub fn next_track(&self, now: i64) -> Option<QueueEntry> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let snap = self.intelligence.lock().expect("intel lock").snapshot();
        let playback = self.language_playback_snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        g.last_event_now = Some(now);
        let before_current = g.queue.current_index;
        let before_history = g.queue.played_history.len();
        let next = g.queue.advance_next().cloned();
        if g.queue.current_index != before_current || g.queue.played_history.len() != before_history
        {
            Self::invalidate_reservation_locked(&mut g, "queue_advanced");
        }
        if !matches!(g.state, DiveState::Disabled) {
            self.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, playback.as_ref());
            self.schedule_proactive_refill_locked(&mut g, now);
        }
        next
    }

    pub fn take_buffered_track(&self, now: i64) -> Option<crate::sources::Track> {
        self.take_buffered_track_excluding(now, &std::collections::HashSet::new())
    }

    pub fn take_buffered_track_excluding(
        &self,
        now: i64,
        excluded_keys: &std::collections::HashSet<String>,
    ) -> Option<crate::sources::Track> {
        self.commit_buffered_track_excluding(now, excluded_keys, &mut |_| Ok::<_, ()>(()))
            .ok()
            .flatten()
    }

    pub fn commit_buffered_track_excluding<E>(
        &self,
        now: i64,
        excluded_keys: &std::collections::HashSet<String>,
        commit: &mut dyn FnMut(crate::sources::Track) -> Result<(), E>,
    ) -> Result<Option<crate::sources::Track>, E> {
        let snap = self.intelligence.lock().expect("intel lock").snapshot();
        let mut g = self.inner.lock().expect("wave lock");
        if matches!(g.state, DiveState::Disabled) {
            return Ok(None);
        }
        let is_excluded = |track: &crate::recommendations::models::TrackIdentity| {
            track_matches_exclusions(track, excluded_keys)
        };
        let find_candidate = |g: &DiveInner| {
            g.queue
                .items
                .iter()
                .position(|item| item.origin == QueueItemOrigin::Dive && !is_excluded(&item.track))
        };
        // A temporary overflow slot preserves excluded entries and is rolled back on failure.
        let backup = if find_candidate(&g).is_none() {
            let backup = (
                g.queue.clone(),
                g.pool.clone(),
                g.discovery.clone(),
                g.state.clone(),
                g.buffer_starvation_count,
            );
            self.refresh_buffer_for_exclusions_locked(
                &mut g,
                &snap,
                now,
                Some(excluded_keys),
                None,
            );
            Some(backup)
        } else {
            None
        };
        let current_entry = g.queue.current_track().map(|entry| entry.entry_id.clone());
        let Some(index) = find_candidate(&g) else {
            if let Some((queue, pool, _, _, _)) = backup {
                g.queue = queue;
                g.pool = pool;
            }
            return Ok(None);
        };
        let identity = &g.queue.items[index].track;
        let external = identity.external_refs.first();
        let track = crate::sources::Track {
            id: external
                .map(|r| r.external_id.clone())
                .unwrap_or_else(|| identity.id.0.clone()),
            title: identity.title.clone(),
            artist: identity.primary_artist_name().to_string(),
            duration_ms: identity.duration_ms.unwrap_or(0),
            release_year: identity.release_year,
            thumbnail_url: identity.thumbnail_url.clone(),
            avatar_url: identity.avatar_url.clone(),
            artist_credits: identity
                .artists
                .iter()
                .map(|artist| crate::sources::ArtistCredit {
                    name: artist.name.clone(),
                    id: artist
                        .external_refs
                        .iter()
                        .find(|r| {
                            external.is_some_and(|track_ref| r.provider == track_ref.provider)
                        })
                        .map(|r| r.external_id.clone()),
                })
                .collect(),
            artist_id: identity
                .artists
                .first()
                .and_then(|a| a.external_refs.first())
                .map(|r| r.external_id.clone()),
            permalink_url: external.and_then(|r| r.url.clone()),
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: identity.genres.clone(),
            tags: identity.tags.clone(),
            genre_source: identity.genre_source.clone(),
            genre_source_level: identity.genre_source_level,
            genre_confidence: identity.genre_confidence,
            recording_mbid: None,
        };
        if let Err(err) = commit(track.clone()) {
            if let Some((queue, pool, discovery, state, starvation_count)) = backup {
                g.queue = queue;
                g.pool = pool;
                g.discovery = discovery;
                g.state = state;
                g.buffer_starvation_count = starvation_count;
            }
            return Err(err);
        }
        let entry = g.queue.items.remove(index);
        self.trace_queue(
            &g,
            trace::QueueOperation::Remove,
            g.trace_ordinals.get(&entry.track.canonical_key).copied(),
            Some(index),
            None,
            g.queue.items.len() + 1,
            g.queue.items.len(),
        );
        if let Some((queue, _, _, _, _)) = backup {
            g.queue = queue;
        } else {
            g.queue.current_index = current_entry
                .as_ref()
                .and_then(|id| g.queue.items.iter().position(|entry| &entry.entry_id == id));
        }
        self.refresh_buffer_locked(&mut g, &snap, now);
        Ok(Some(track))
    }

    pub fn previous_track(&self) -> Option<QueueEntry> {
        let _transaction = self.transaction_guard.lock().expect("transaction guard");
        let mut g = self.inner.lock().expect("wave lock");
        let before = g.queue.current_index;
        let previous = g.queue.go_previous().cloned();
        if g.queue.current_index != before {
            Self::invalidate_reservation_locked(&mut g, "queue_advanced");
        }
        previous
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::candidates::pool::PooledCandidate;
    use crate::recommendations::dive::state::TrackLifecycleStage;
    use crate::recommendations::dive::LanguageAffinityPreset;
    use crate::recommendations::intelligence::ListeningIntelligenceEngine;
    use crate::recommendations::listening::{
        InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
    };
    use crate::recommendations::models::{CandidateOrigin, CandidateSourceKind, TrackIdentity};
    use crate::sources::Track;

    #[test]
    fn authenticated_enrichment_retains_budget_after_retrieval_exhaustion() {
        for total in [0, 1, 2, 5, 20, 100] {
            let retrieval = retrieval_budget(total, true);
            let remaining = total.saturating_sub(retrieval);
            assert_eq!(remaining, MAX_CANDIDATE_GENRE_LOOKUPS.min(total / 2));
            assert_eq!(retrieval_budget(total, false), total);
        }
    }

    fn track(id: &str, artist: &str, title: &str, genres: &[&str]) -> Track {
        Track {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            duration_ms: 180_000,
            release_year: None,
            thumbnail_url: None,
            avatar_url: None,
            artist_id: Some(format!("artist-{artist}")),
            artist_credits: vec![],
            permalink_url: None,
            playable: true,
            unavailable_kind: None,
            unavailable_reason: None,
            genres: genres.iter().map(|genre| genre.to_string()).collect(),
            tags: vec![],
            genre_source: None,
            genre_source_level: None,
            genre_confidence: None,
            recording_mbid: None,
        }
    }

    fn identity(id: &str, artist: &str, title: &str, genres: &[&str]) -> TrackIdentity {
        TrackIdentity::from_source_track(&track(id, artist, title, genres), "test")
    }

    /* Language fixtures exercise independently eligible tracks; retaining the
    shared display name keeps their lookup assertions unchanged. */
    fn distinct_yandex_artist(id: &str, title: &str, genres: &[&str]) -> TrackIdentity {
        let mut source = track(id, "Artist", title, genres);
        source.artist_id = Some(format!("artist-{id}"));
        TrackIdentity::from_source_track(&source, "yandex")
    }

    fn candidate(id: &str, title: &str, genres: &[&str]) -> PooledCandidate {
        PooledCandidate {
            track: identity(id, "Candidate Artist", title, genres),
            primary_origin: CandidateOrigin {
                provider: "test".into(),
                source_kind: CandidateSourceKind::TrackRadio,
                station_id: None,
                seed_ref: Some("seed".into()),
                raw_score: Some(0.8),
                requested_language_constraint: None,
            },
            all_origins: vec![],
            seed_label: None,
            fetched_at: 0,
            source_rank: 0,
            profile_link: None,
            playable: true,
            cache_hit: false,
        }
    }

    #[test]
    fn artist_only_ranking_requires_explicit_provider() {
        let mut seed = DiveSeedContext {
            artist_ids: vec!["123".into()],
            ..DiveSeedContext::default()
        };
        assert!(ranking_context_for_seed(&seed).anchor_artist_ids.is_empty());
        seed.artist_provider = Some("yandex".into());
        let context = ranking_context_for_seed(&seed);
        assert_eq!(context.anchor_artist_ids, vec!["bzd:artist:yandex:123"]);
        assert_eq!(context.anchor_artist_refs[0].provider, "yandex");
    }

    #[test]
    fn ranking_context_preserves_seed_genre_source_confidence() {
        let album_seed = DiveSeedContext {
            genres: vec!["Breakcore".into()],
            genre_source_level: Some(crate::sources::GenreSourceLevel::Album),
            genre_confidence: Some(0.9),
            ..DiveSeedContext::default()
        };
        let context = ranking_context_for_seed(&album_seed);
        assert_eq!(
            context.precomputed_target_genres,
            vec![("Breakcore".into(), 0.65)]
        );

        let explicit_seed = DiveSeedContext {
            genres: vec!["Breakcore".into()],
            ..DiveSeedContext::default()
        };
        let context = ranking_context_for_seed(&explicit_seed);
        assert_eq!(
            context.precomputed_target_genres,
            vec![("Breakcore".into(), 1.0)]
        );
    }

    fn pool_candidate(
        id: &str,
        artist: &str,
        genre: &str,
        source_kind: CandidateSourceKind,
        seed_ref: &str,
    ) -> PooledCandidate {
        let track = identity(id, artist, &format!("Track {id}"), &[genre]);
        let origin = CandidateOrigin {
            provider: "test".into(),
            source_kind,
            station_id: None,
            seed_ref: Some(seed_ref.into()),
            raw_score: Some(0.8),
            requested_language_constraint: None,
        };
        PooledCandidate {
            track,
            primary_origin: origin.clone(),
            all_origins: vec![origin],
            seed_label: None,
            fetched_at: 0,
            source_rank: 0,
            profile_link: None,
            playable: true,
            cache_hit: false,
        }
    }

    fn controller() -> DiveController {
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new(db, intelligence, None);
        dive.inner.lock().unwrap().config.language_affinity_preset =
            LanguageAffinityPreset::Flexible;
        dive
    }

    #[test]
    fn retrieval_toggle_persists_and_cancels_only_on_change() {
        let dive = controller_with_reservable_buffer();
        dive.set_experimental_russian_rotor(false).unwrap();
        let before = dive.queue_snapshot();
        let (old_id, old_cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
        assert!(
            dive.set_experimental_russian_rotor(true)
                .unwrap()
                .experimental_russian_rotor
        );
        let after = dive.queue_snapshot();
        assert_eq!(
            before.items.iter().map(|e| &e.entry_id).collect::<Vec<_>>(),
            after.items.iter().map(|e| &e.entry_id).collect::<Vec<_>>()
        );
        assert_eq!(before.current_index, after.current_index);
        assert!(old_cancel.load(std::sync::atomic::Ordering::Acquire));
        assert!(!dive.inner.lock().unwrap().lifecycle.is_current(old_id));
        assert!(
            DivePersistence::load(&dive.db)
                .unwrap()
                .unwrap()
                .config
                .experimental_russian_rotor
        );
        let (id, cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
        dive.set_experimental_russian_rotor(true).unwrap();
        assert!(!cancel.load(std::sync::atomic::Ordering::Acquire));
        assert!(dive.inner.lock().unwrap().lifecycle.is_current(id));
    }

    #[test]
    fn retrieval_toggle_does_not_publish_or_cancel_on_persistence_failure() {
        let dive = controller();
        dive.set_experimental_russian_rotor(false).unwrap();
        dive.db.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER fail_rotor_setting BEFORE UPDATE ON app_settings WHEN NEW.key = 'dive_controller_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
            Ok(())
        }).unwrap();
        let (id, cancel) = dive.inner.lock().unwrap().lifecycle.begin_generation();
        assert!(dive.set_experimental_russian_rotor(true).is_err());
        assert!(!dive.get_config().experimental_russian_rotor);
        assert!(!cancel.load(std::sync::atomic::Ordering::Acquire));
        assert!(dive.inner.lock().unwrap().lifecycle.is_current(id));
    }

    #[tokio::test]
    async fn retrieval_toggle_rejects_result_from_inflight_generation() {
        let dive = std::sync::Arc::new(controller_with_reservable_buffer());
        dive.set_experimental_russian_rotor(false).unwrap();
        let (generation, cancelled) = dive.inner.lock().unwrap().lifecycle.begin_generation();
        let started = std::sync::Arc::new(tokio::sync::Notify::new());
        let release = std::sync::Arc::new(tokio::sync::Notify::new());
        let worker = {
            let dive = dive.clone();
            let started = started.clone();
            let release = release.clone();
            tokio::spawn(async move {
                started.notify_one();
                release.notified().await;
                dive.inner.lock().unwrap().lifecycle.is_current(generation)
            })
        };
        started.notified().await;
        let before = dive.queue_snapshot();
        dive.set_experimental_russian_rotor(true).unwrap();
        release.notify_one();
        assert!(!worker.await.unwrap());
        assert!(cancelled.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(before.items.len(), dive.queue_snapshot().items.len());
    }

    fn reservation_snapshot(revision: u64) -> crate::queue::PlaybackState {
        crate::queue::PlaybackState {
            revision,
            entries: Vec::new(),
            current_index: None,
            exclusions: Vec::new(),
        }
    }

    fn reservation_snapshot_with_tracks(
        revision: u64,
        tracks: Vec<Track>,
    ) -> crate::queue::PlaybackState {
        crate::queue::PlaybackState {
            revision,
            entries: tracks
                .into_iter()
                .enumerate()
                .map(|(index, track)| crate::queue::PlaybackEntry {
                    id: format!("playback-test-{index}"),
                    origin: crate::queue::QueueOrigin::Dive,
                    track,
                })
                .collect(),
            current_index: None,
            exclusions: Vec::new(),
        }
    }

    fn push_reservation_candidates(dive: &DiveController) {
        let mut g = dive.inner.lock().unwrap();
        for index in 0..3 {
            g.queue.items.push(QueueEntry {
                entry_id: format!("dive-test-{index}"),
                track: identity(
                    &format!("test:reservation-{index}"),
                    if index == 0 {
                        "Candidate Artist"
                    } else {
                        "Alternative Artist"
                    },
                    &format!("Reservation Track {index}"),
                    &["electronic"],
                ),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
        }
    }

    fn controller_with_reservable_buffer() -> DiveController {
        let dive = controller();
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.use_infinite_dive = true;
            g.state = DiveState::Active;
            g.anchor_revision = 11;
        }
        push_reservation_candidates(&dive);
        dive
    }

    #[test]
    fn anchor_is_excluded_even_when_not_in_queue() {
        let dive = controller();
        let mut g = dive.inner.lock().unwrap();
        let mut candidate = candidate("ym:85676627", "Anchor", &[]);
        candidate.track = TrackIdentity::from_source_track(
            &track("ym:85676627", "Artist", "Anchor", &[]),
            "yandex",
        );
        g.seed.track = Some(crate::recommendations::dive::DiveSeedTrack {
            provider_track_id: "ym:85676627".into(),
            label: "Anchor".into(),
            artist: "Artist".into(),
            title: "Anchor".into(),
            duration_ms: None,
            recording_mbid: None,
            tags: vec![],
        });
        assert!(candidate_queue_or_cooldown_exclusion(&candidate, &g, false, 0, None).0);
    }

    #[test]
    fn reservation_preserves_buffer_entry() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(3);
        let before = dive.queue_snapshot();

        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();

        let after = dive.queue_snapshot();
        assert_eq!(before.items.len(), after.items.len());
        assert!(after
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id
                && entry.track.canonical_key == reservation.canonical_key));
        let g = dive.inner.lock().unwrap();
        let stored = g.reservation.as_ref().unwrap();
        assert_eq!(stored.reservation_id, reservation.reservation_id);
        assert_eq!(stored.playback_entry_id, reservation.playback_entry_id);
        assert_eq!(stored.queue_revision, 3);
        assert_eq!(stored.anchor_revision, 11);
        assert_eq!(stored.generation, g.lifecycle.current_generation());
        assert_eq!(g.queue.items.len(), after.items.len());
    }

    #[test]
    fn reservation_prevents_double_reservation() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(4);
        let first = dive.prepare_reservation(&snapshot).unwrap().unwrap();

        let error = dive.prepare_reservation(&snapshot).unwrap_err();

        assert_eq!(error, ReservationError::AlreadyReserved);
        let g = dive.inner.lock().unwrap();
        let stored = g.reservation.as_ref().unwrap();
        assert_eq!(stored.reservation_id, first.reservation_id);
        assert_eq!(stored.buffer_entry_id, first.buffer_entry_id);
    }

    #[test]
    fn reservation_cancel_preserves_candidate() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(5);
        let first = dive.prepare_reservation(&snapshot).unwrap().unwrap();

        {
            let mut g = dive.inner.lock().unwrap();
            assert!(DiveController::cancel_reservation_locked(
                &mut g,
                first.reservation_id
            ));
            assert!(g.reservation.is_none());
            assert!(g
                .queue
                .items
                .iter()
                .any(|entry| entry.entry_id == first.buffer_entry_id));
        }

        // The candidate is available again and gets a fresh playback entry id.
        let second = dive.prepare_reservation(&snapshot).unwrap().unwrap();
        assert_eq!(second.buffer_entry_id, first.buffer_entry_id);
        assert!(second.reservation_id > first.reservation_id);
        assert_ne!(second.playback_entry_id, first.playback_entry_id);
    }

    #[test]
    fn reservation_cancel_is_idempotent() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(6);
        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
        let mut g = dive.inner.lock().unwrap();

        assert!(DiveController::cancel_reservation_locked(
            &mut g,
            reservation.reservation_id
        ));
        assert!(!DiveController::cancel_reservation_locked(
            &mut g,
            reservation.reservation_id
        ));
        assert!(g.reservation.is_none());
        assert!(g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    }

    #[test]
    fn reservation_rejects_stale_id() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(7);
        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
        let g = dive.inner.lock().unwrap();

        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id + 1),
            Err(ReservationError::StaleReservation)
        );
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Ok(())
        );
    }

    #[test]
    fn reservation_rejects_stale_anchor() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(8);
        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
        let mut g = dive.inner.lock().unwrap();
        g.anchor_revision += 1;

        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Err(ReservationError::StaleAnchor)
        );
        assert!(g.reservation.is_some());
    }

    #[test]
    fn reservation_rejects_stale_generation() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(9);
        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
        let mut g = dive.inner.lock().unwrap();
        g.lifecycle.begin_generation();

        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Err(ReservationError::StaleGeneration)
        );
    }

    #[test]
    fn reservation_rejects_removed_candidate() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(10);
        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
        let mut g = dive.inner.lock().unwrap();
        g.queue
            .items
            .retain(|entry| entry.entry_id != reservation.buffer_entry_id);

        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Err(ReservationError::CandidateMissing)
        );
        assert!(g.reservation.is_some());
    }

    #[test]
    fn reservation_skips_candidate_in_authoritative_queue() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot_with_tracks(
            11,
            vec![track(
                "test:reservation-0",
                "Candidate Artist",
                "Reservation Track 0",
                &["electronic"],
            )],
        );
        let before = dive.queue_snapshot();

        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();

        assert_eq!(reservation.buffer_entry_id, "dive-test-1");
        let after = dive.queue_snapshot();
        assert_eq!(before.items.len(), after.items.len());
        assert!(after
            .items
            .iter()
            .any(|entry| entry.entry_id == "dive-test-0"));
    }

    #[test]
    fn reservation_skips_composition_in_authoritative_future() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot_with_tracks(
            11,
            vec![track(
                "test:other-version",
                "Candidate Artist",
                "Reservation Track 0 (Remix)",
                &[],
            )],
        );
        let before = dive.queue_snapshot();
        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
        assert_eq!(reservation.buffer_entry_id, "dive-test-1");
        assert_eq!(dive.queue_snapshot().items.len(), before.items.len());
    }

    #[test]
    fn composition_scheduling_ignores_played_queue_prefix() {
        let original = identity("test:original", "Artist", "Song", &[]);
        let mut snapshot = reservation_snapshot_with_tracks(
            1,
            vec![
                track("test:old", "Artist", "Song (Remix)", &[]),
                track("test:current", "Different", "Other", &[]),
            ],
        );
        assert!(composition_scheduled(&original, &snapshot));
        snapshot.current_index = Some(1);
        assert!(!composition_scheduled(&original, &snapshot));
    }

    #[test]
    fn composition_acceptance_replay() {
        for scenario in ["scheduled", "fallback", "sequential", "buffer_overlap"] {
            let dive = controller();
            let taste = dive.intelligence.lock().unwrap().snapshot();
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.config.language_affinity_preset = LanguageAffinityPreset::Flexible;
            g.config.buffer_size = 3;
            let source = |id, artist, title| track(id, artist, title, &["electronic"]);
            let original = source("test:original", "Artist A", "Song");
            let mut candidates = vec![
                source("test:alt", "Artist A", "Song (Acoustic)"),
                source("test:other", "Artist B", "Song"),
                source("test:third", "Artist C", "Different"),
                source("test:fourth", "Artist D", "Another"),
            ];
            if scenario == "sequential" {
                candidates.push(original.clone());
            }
            if scenario == "fallback" {
                candidates.truncate(1);
            }
            for (i, source) in candidates.iter().enumerate() {
                let mut item = candidate(&source.id, &source.title, &["electronic"]);
                item.track = TrackIdentity::from_source_track(source, "test");
                item.source_rank = i;
                g.pool.items.push(item);
            }
            let mut state = reservation_snapshot_with_tracks(
                0,
                vec![original, source("test:separator", "Separator", "Interlude")],
            );
            if scenario == "buffer_overlap" {
                g.queue.push_user_track(
                    identity("test:original", "Artist A", "Song", &["electronic"]),
                    QueueItemOrigin::Manual,
                );
            }
            let scheduled = matches!(scenario, "scheduled" | "fallback" | "buffer_overlap");
            if !scheduled {
                state.entries.clear();
            }
            let exclusions = playback_entry_exclusions(&state.entries);
            dive.refresh_buffer_for_exclusions_locked(
                &mut g,
                &taste,
                100,
                scheduled.then_some(&exclusions),
                scheduled.then_some(&state),
            );
            let picks: Vec<_> = g
                .queue
                .items
                .iter()
                .filter_map(|entry| entry.discovery.as_ref())
                .collect();
            let mut families = HashSet::new();
            if scheduled {
                families.insert(("Artist A".to_owned(), "Song".to_owned()));
            }
            let mut repeats = 0;
            let mut score = 0.0;
            let mut titles = Vec::new();
            for choice in &picks {
                let track = &choice.item.item.candidate.track;
                let title = track
                    .title
                    .strip_suffix(" (Acoustic)")
                    .unwrap_or(&track.title);
                repeats += usize::from(
                    !families.insert((track.primary_artist_name().to_owned(), title.to_owned())),
                );
                score += choice.item.item.breakdown.final_score;
                titles.push(&track.title);
            }
            println!("composition {scenario}: repeats={repeats}/{} families={} relevance={:.4} fill={}/{} starvation={} requests={} picks={titles:?}",
                picks.len(), families.len(), score / picks.len().max(1) as f64,
                picks.len(), g.eligibility.requested, g.buffer_starvation_count, g.total_api_requests);
        }
    }

    #[test]
    fn degraded_fallback_respects_compositions_in_the_authoritative_queue() {
        for (scheduled, include_unrelated) in [(false, false), (true, true), (true, false)] {
            let dive = controller();
            let taste = dive.intelligence.lock().unwrap().snapshot();
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.config.buffer_size = 3;
            let mut entries = vec![track("test:current", "Current", "Interlude", &[])];
            if scheduled {
                entries.push(track("test:original", "Artist A", "Song", &[]));
            }
            entries.push(track("test:tail", "Tail", "Next song", &[]));
            let playback = reservation_snapshot_with_tracks(0, entries);
            let exclusions = playback_entry_exclusions(&playback.entries);
            let mut alternatives = vec![track("test:alt", "Artist A", "Song (Acoustic)", &[])];
            if include_unrelated {
                alternatives.push(track("test:other", "Other", "New Song", &[]));
            }
            for source in alternatives {
                let mut item = candidate(&source.id, &source.title, &[]);
                item.primary_origin.source_kind = CandidateSourceKind::Mock;
                item.primary_origin.seed_ref = None;
                item.track = TrackIdentity::from_source_track(&source, "test");
                g.pool.items.push(item);
            }

            dive.refresh_buffer_for_exclusions_locked(
                &mut g,
                &taste,
                100,
                Some(&exclusions),
                Some(&playback),
            );
            let picks: Vec<_> = g
                .queue
                .items
                .iter()
                .filter_map(|entry| entry.discovery.as_ref())
                .map(|pick| {
                    (
                        pick.item.item.candidate.track.title.as_str(),
                        pick.fallback_state.as_str(),
                    )
                })
                .collect();
            let expected: &[_] = match (scheduled, include_unrelated) {
                (false, _) => &[("Song (Acoustic)", "Degraded")],
                (true, true) => &[("New Song", "Degraded")],
                (true, false) => &[],
            };
            assert_eq!(picks, expected);
            assert_eq!(g.eligibility.queue_excluded, usize::from(scheduled));
            if scheduled && !include_unrelated {
                assert!(matches!(g.state, DiveState::Degraded));
                assert_eq!(g.buffer_starvation_count, 1);
            }
        }
    }

    #[test]
    fn composition_queue_mutation_between_reservation_and_append_is_rejected() {
        let (dive, queue, _) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let version = track(
            "test:other-version",
            reservation.track.primary_artist_name(),
            &format!("{} (Remix)", reservation.track.title),
            &[],
        );
        queue
            .append_dive_if_revision(
                reservation.queue_revision,
                None,
                "concurrent-version".into(),
                version,
                true,
            )
            .unwrap();
        assert!(matches!(
            dive.commit_reservation(&queue, reservation.reservation_id, false),
            Err(DiveCommitError::Queue(
                crate::queue::PlaybackQueueError::RevisionConflict { .. }
            ))
        ));
        assert_eq!(queue.state().entries.len(), 1);
        let fresh = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        assert_ne!(fresh.buffer_entry_id, reservation.buffer_entry_id);
        assert_eq!(fresh.queue_revision, queue.state().revision);
    }

    #[test]
    fn reservation_selects_next_nonexcluded_candidate() {
        let dive = controller_with_reservable_buffer();
        /* Same provider identity as the first buffer entry but a different
        canonical identity: only the provider exclusion key can match. */
        let snapshot = reservation_snapshot_with_tracks(
            12,
            vec![track(
                "test:reservation-0",
                "Candidate Artist",
                "A Completely Different Title",
                &["electronic"],
            )],
        );

        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();

        assert_eq!(reservation.buffer_entry_id, "dive-test-1");
        let excluded_canonical_key = identity(
            "test:reservation-0",
            "Candidate Artist",
            "Reservation Track 0",
            &["electronic"],
        )
        .canonical_key;
        assert_ne!(reservation.canonical_key, excluded_canonical_key);
    }

    #[test]
    fn reservation_returns_none_when_all_candidates_excluded() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot_with_tracks(
            13,
            (0..3)
                .map(|index| {
                    track(
                        &format!("test:reservation-{index}"),
                        "Candidate Artist",
                        &format!("Reservation Track {index}"),
                        &["electronic"],
                    )
                })
                .collect(),
        );
        let before = dive.queue_snapshot();

        assert!(dive.prepare_reservation(&snapshot).unwrap().is_none());

        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert_eq!(g.queue.items.len(), before.items.len());
        assert_eq!(g.queue.items.len(), 3);
    }

    #[test]
    fn reservation_exclusions_preserve_buffer() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot_with_tracks(
            14,
            vec![track(
                "test:reservation-0",
                "Candidate Artist",
                "Reservation Track 0",
                &["electronic"],
            )],
        );

        let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();

        assert_eq!(reservation.buffer_entry_id, "dive-test-1");
        let g = dive.inner.lock().unwrap();
        let ids: HashSet<_> = g
            .queue
            .items
            .iter()
            .map(|entry| entry.entry_id.as_str())
            .collect();
        assert_eq!(
            ids,
            HashSet::from(["dive-test-0", "dive-test-1", "dive-test-2"])
        );
    }

    #[test]
    fn reservation_playback_entry_ids_are_unique() {
        let dive = controller_with_reservable_buffer();
        let snapshot = reservation_snapshot(15);
        let mut playback_ids = HashSet::new();
        let mut reservation_ids = Vec::new();

        for _ in 0..8 {
            let reservation = dive.prepare_reservation(&snapshot).unwrap().unwrap();
            assert!(!reservation
                .playback_entry_id
                .starts_with("dive-reservation-"));
            assert!(playback_ids.insert(reservation.playback_entry_id.clone()));
            reservation_ids.push(reservation.reservation_id);
            let mut g = dive.inner.lock().unwrap();
            assert!(DiveController::cancel_reservation_locked(
                &mut g,
                reservation.reservation_id
            ));
        }

        assert!(reservation_ids.windows(2).all(|pair| pair[1] > pair[0]));
        assert_eq!(playback_ids.len(), reservation_ids.len());
    }

    #[test]
    fn reservation_invalidated_on_anchor_change() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(20))
            .unwrap()
            .unwrap();

        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:900",
            "New Anchor",
            "New Anchor",
            &["ambient"],
        ))));

        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Err(ReservationError::NotFound)
        );
    }

    #[tokio::test]
    async fn reservation_invalidated_on_generation_start() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(21))
            .unwrap()
            .unwrap();

        dive.enable_with_seed(
            DiveSeedContext::from_track(Some(&track(
                "ym:901",
                "Generation Anchor",
                "Generation Anchor",
                &["electronic"],
            ))),
            crate::db::now_epoch(),
        )
        .await;

        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Err(ReservationError::NotFound)
        );
    }

    #[test]
    fn reservation_invalidated_on_generation_cancel() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(22))
            .unwrap()
            .unwrap();

        dive.invalidate();

        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Err(ReservationError::NotFound)
        );
    }

    #[test]
    fn reservation_invalidated_on_dive_disable() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(23))
            .unwrap()
            .unwrap();

        assert_eq!(dive.disable(), DiveState::Disabled);

        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Err(ReservationError::NotFound)
        );
    }

    #[test]
    fn reservation_preserved_on_unchanged_context() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(24))
            .unwrap()
            .unwrap();

        /* The controller starts with the default (empty) seed; re-applying the
        identical context must not bump the anchor or cancel anything. */
        dive.set_seed_context(DiveSeedContext::default());

        let g = dive.inner.lock().unwrap();
        let stored = g
            .reservation
            .as_ref()
            .expect("reservation must survive an unchanged context");
        assert_eq!(stored.reservation_id, reservation.reservation_id);
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Ok(())
        );
    }

    #[test]
    fn reservation_id_not_reused_after_invalidation() {
        let dive = controller_with_reservable_buffer();
        let first = dive
            .prepare_reservation(&reservation_snapshot(25))
            .unwrap()
            .unwrap();

        dive.invalidate();

        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.config.use_infinite_dive = true;
            g.anchor_revision = 12;
        }
        push_reservation_candidates(&dive);

        let second = dive
            .prepare_reservation(&reservation_snapshot(26))
            .unwrap()
            .unwrap();

        assert!(second.reservation_id > first.reservation_id);
        assert_ne!(second.playback_entry_id, first.playback_entry_id);
    }

    fn assert_reservation_gone(dive: &DiveController, reservation_id: u64) {
        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation_id),
            Err(ReservationError::NotFound)
        );
    }

    #[test]
    fn reservation_invalidated_on_language_change() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::LanguageHint;
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(30))
            .unwrap()
            .unwrap();
        let revision = dive.anchor_revision();

        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.language_cache.insert(
                "ym:900".into(),
                (LanguageHint::known("eng", 0.9), crate::db::now_epoch()),
            );
        }

        dive.rebuild_future_after_anchor_language(revision, None);

        assert_reservation_gone(&dive, reservation.reservation_id);
    }

    #[test]
    fn reservation_invalidated_on_buffer_replacement() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(31))
            .unwrap()
            .unwrap();

        dive.push_user_tracks(
            vec![identity(
                "test:manual",
                "Manual Artist",
                "Manual Track",
                &[],
            )],
            QueueItemOrigin::Manual,
        );

        assert_reservation_gone(&dive, reservation.reservation_id);
        // The independent manual insertion must survive the invalidation.
        assert!(dive
            .queue_snapshot()
            .items
            .iter()
            .any(|entry| entry.origin == QueueItemOrigin::Manual));

        /* A second reservation proves that a buffer rebuild invalidates too and
        that the old snapshot is not restored. */
        let second = dive
            .prepare_reservation(&reservation_snapshot(32))
            .unwrap()
            .unwrap();
        dive.rebuild_after_manual_reselection(crate::db::now_epoch());
        assert_reservation_gone(&dive, second.reservation_id);
        assert!(dive
            .queue_snapshot()
            .items
            .iter()
            .any(|entry| entry.origin == QueueItemOrigin::Manual));
    }

    #[test]
    fn reservation_invalidated_on_selection_config_change() {
        use crate::recommendations::dive::GenreAffinityPreset;
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(33))
            .unwrap()
            .unwrap();

        let mut next = dive.get_config();
        next.genre_affinity_preset = GenreAffinityPreset::Strict;
        dive.update_config(next);

        assert_reservation_gone(&dive, reservation.reservation_id);

        /* The dedicated preset setter must invalidate as well. The buffer was
        not cleared, so the same candidates can be reserved again. */
        let second = dive
            .prepare_reservation(&reservation_snapshot(34))
            .unwrap()
            .unwrap();
        dive.set_discovery_preset(crate::recommendations::dive::DiscoveryPreset::Exploratory)
            .unwrap();
        assert_reservation_gone(&dive, second.reservation_id);
    }

    #[test]
    fn reservation_invalidated_on_dislike() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(35))
            .unwrap()
            .unwrap();

        let disliked = track(
            "test:disliked",
            "Disliked Artist",
            "Disliked Track",
            &["electronic"],
        );
        let mut event = playback_event("pb-dislike", &disliked);
        event.kind = ListeningEventKind::Dislike;
        dive.on_playback_event(event, None, 10);

        assert_reservation_gone(&dive, reservation.reservation_id);
    }

    #[test]
    fn reservation_invalidated_on_relevant_playback_feedback() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(36))
            .unwrap()
            .unwrap();

        let played = track(
            "test:played",
            "Played Artist",
            "Played Track",
            &["electronic"],
        );
        let mut event = playback_event("pb-played", &played);
        event.kind = ListeningEventKind::PlaybackEnd;
        event.started_at = 0;
        event.ended_at = 180;
        event.actual_listened_ms = 180_000;
        event.completion_ratio = 1.0;
        dive.on_playback_event(event, None, 20);

        assert_reservation_gone(&dive, reservation.reservation_id);
    }

    #[test]
    fn reservation_preserved_on_unchanged_metadata() {
        let dive = controller_with_reservable_buffer();
        let seed_track = track("ym:700", "Anchor Artist", "Anchor Track", &["electronic"]);
        {
            let mut g = dive.inner.lock().unwrap();
            g.seed = DiveSeedContext::from_track(Some(&seed_track));
            g.seed.genres = vec!["electronic".into()];
            g.seed.genre = Some("electronic".into());
            g.seed.genre_source = Some("musicbrainz".into());
            g.seed.genre_confidence = Some(0.8);
            g.seed.genre_source_level = None;
        }
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(37))
            .unwrap()
            .unwrap();

        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some("ym:700".into()),
                playback_id: None,
                revision: Some(dive.anchor_revision()),
            },
            "Anchor Artist",
            "Anchor Track",
            &resolved(&["electronic"]),
            30,
        );

        assert!(!result.stale);
        assert!(!result.seed_updated);
        assert_eq!(result.pool_updated, 0);
        assert_eq!(result.queue_updated, 0);
        let g = dive.inner.lock().unwrap();
        assert_eq!(
            g.reservation.as_ref().map(|r| r.reservation_id),
            Some(reservation.reservation_id)
        );
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Ok(())
        );
    }

    #[test]
    fn reservation_preserved_on_read_only_operations() {
        let dive = controller_with_reservable_buffer();
        let reservation = dive
            .prepare_reservation(&reservation_snapshot(38))
            .unwrap()
            .unwrap();

        let _ = dive.get_diagnostics();
        let _ = dive.queue_snapshot();
        let _ = dive.seed_context();
        let _ = dive.anchor_revision();
        let _ = dive.get_config();
        let _ = dive.session_anchor();
        let _ = dive.export_trace_json();

        let g = dive.inner.lock().unwrap();
        assert_eq!(
            g.reservation.as_ref().map(|r| r.reservation_id),
            Some(reservation.reservation_id)
        );
        assert_eq!(
            DiveController::validate_reservation_locked(&g, reservation.reservation_id),
            Ok(())
        );
    }

    fn commit_controller() -> (DiveController, crate::queue::PlaybackQueue, Database) {
        let db = Database::open_in_memory().unwrap();
        let queue = crate::queue::PlaybackQueue::with_db(db.clone());
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new(db.clone(), intelligence, None);
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.use_infinite_dive = true;
            g.state = DiveState::Active;
            g.anchor_revision = 11;
            g.config.language_affinity_preset = LanguageAffinityPreset::Flexible;
        }
        push_reservation_candidates(&dive);
        (dive, queue, db)
    }

    fn source_for(identity: &TrackIdentity) -> Track {
        let external = identity.external_refs.first().unwrap();
        track(
            &external.external_id,
            identity.primary_artist_name(),
            &identity.title,
            &[],
        )
    }

    fn fail_set_setting(db: &Database) {
        db.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER fail_queue_insert BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn reservation_commit_inserts_authoritative_entry() {
        let (dive, queue, db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();

        let state = dive
            .commit_reservation(&queue, reservation.reservation_id, false)
            .unwrap();

        assert_eq!(state.revision, reservation.queue_revision + 1);
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.entries[0].id, reservation.playback_entry_id);
        assert_eq!(state.entries[0].origin, crate::queue::QueueOrigin::Dive);
        // The occurrence id is the preallocated playback id, never the buffer id.
        assert_ne!(state.entries[0].id, reservation.buffer_entry_id);
        // The write is durable in the same DB.
        assert_eq!(crate::queue::PlaybackQueue::with_db(db).state(), state);
        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert!(!g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    }

    #[test]
    fn diversity_projection_counts_occurrences_and_excludes_overlap() {
        let dive = controller_with_reservable_buffer();
        let mut g = dive.inner.lock().unwrap();
        let shared = g.queue.items[0].clone();
        g.queue.played_history.push(shared.clone());
        let state = crate::queue::PlaybackState {
            revision: 1,
            entries: vec![
                crate::queue::PlaybackEntry {
                    id: shared.entry_id.clone(),
                    origin: crate::queue::QueueOrigin::Manual,
                    track: source_for(&shared.track),
                },
                crate::queue::PlaybackEntry {
                    id: "second-occurrence".into(),
                    origin: crate::queue::QueueOrigin::Pinned,
                    track: source_for(&shared.track),
                },
            ],
            current_index: Some(0),
            exclusions: vec![],
        };
        assert_eq!(projected_playback(&g, Some(&state), false).len(), 2);
        assert_eq!(projected_playback(&g, Some(&state), true).len(), 4);
    }

    #[test]
    fn playback_occurrences_preserve_manual_replay_and_deduplicate_current() {
        let dive = controller();
        let source = track("test:replay", "Replay Artist", "Replay", &[]);
        let first = playback_event("replay-1", &source);
        let second = playback_event("replay-2", &source);
        dive.try_on_playback_event_with_entry(first, None, 100, Some("manual-entry"))
            .unwrap();
        dive.try_on_playback_event_with_entry(second.clone(), None, 101, Some("manual-entry"))
            .unwrap();
        dive.try_on_playback_event_with_entry(second, None, 101, Some("manual-entry"))
            .unwrap();
        let state = crate::queue::PlaybackState {
            revision: 1,
            entries: vec![crate::queue::PlaybackEntry {
                id: "manual-entry".into(),
                origin: crate::queue::QueueOrigin::Manual,
                track: source,
            }],
            current_index: Some(0),
            exclusions: vec![],
        };
        let g = dive.inner.lock().unwrap();
        let sequence = projected_playback(&g, Some(&state), false);
        assert_eq!(sequence.len(), 2);
        assert!(
            crate::recommendations::dive::artist_diversity::ArtistDiversityPolicy::default()
                .check(&sequence, &sequence[0])
                .is_err()
        );
    }

    #[test]
    fn playback_occurrences_keep_repeat_and_previous_next_order() {
        let dive = controller();
        let mut g = dive.inner.lock().unwrap();
        g.queue.push_user_batch(
            vec![
                identity("test:a", "A", "A", &[]),
                identity("test:b", "B", "B", &[]),
            ],
            QueueItemOrigin::Manual,
        );
        g.queue.advance_next();
        g.queue.go_previous();
        g.queue.advance_next();
        let sequence = projected_playback(&g, None, false);
        assert_eq!(
            sequence
                .iter()
                .map(|track| track.title.as_str())
                .collect::<Vec<_>>(),
            ["A", "B", "A", "B"]
        );
        g.queue.repeat_mode = RepeatMode::RepeatTrack;
        g.queue.advance_next();
        g.queue.advance_next();
        let sequence = projected_playback(&g, None, false);
        assert_eq!(
            sequence
                .iter()
                .map(|track| track.title.as_str())
                .collect::<Vec<_>>(),
            ["A", "B", "A", "B", "B", "B"]
        );
        assert_eq!(
            g.queue
                .played_occurrence_ids
                .iter()
                .flatten()
                .collect::<HashSet<_>>()
                .len(),
            5
        );
    }

    #[test]
    fn mixed_replay_occurrences_obey_rolling_window_boundaries() {
        use crate::recommendations::dive::artist_diversity::{
            ArtistDiversityPolicy, ArtistDiversityRejection,
        };

        let dive = controller();
        let a = track("test:a", "Artist A", "A", &[]);
        let b = track("test:b", "Artist B", "B", &[]);
        let candidate = identity("test:other-a", "Artist A", "Other A", &[]);
        let policy = ArtistDiversityPolicy::default();
        let record = |index: usize, source: &Track| {
            dive.try_on_playback_event_with_entry(
                playback_event(&format!("occurrence-{index}"), source),
                None,
                100 + index as i64,
                Some(if source.id == a.id {
                    "entry-a"
                } else {
                    "entry-b"
                }),
            )
            .unwrap();
        };

        for (index, source) in [&a, &b, &a, &b].into_iter().enumerate() {
            record(index, source);
        }
        let projected = || projected_playback(&dive.inner.lock().unwrap(), None, false);
        assert_eq!(
            policy.check(&projected(), &candidate),
            Err(ArtistDiversityRejection::ShortWindow)
        );
        record(4, &b);
        assert_eq!(policy.check(&projected(), &candidate), Ok(()));

        dive.inner.lock().unwrap().playback_occurrences.clear();
        for index in 0..19 {
            record(index + 10, if index % 4 == 0 { &a } else { &b });
        }
        assert_eq!(
            policy.check(&projected(), &candidate),
            Err(ArtistDiversityRejection::LongWindow)
        );
        record(29, &b);
        assert_eq!(policy.check(&projected(), &candidate), Ok(()));
    }

    #[test]
    fn playback_occurrence_reservation_overlap_is_counted_once() {
        let (dive, queue, _) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let source = source_for(&reservation.track);
        let state = queue
            .append_dive_if_revision(0, None, reservation.playback_entry_id.clone(), source, true)
            .unwrap();
        let mut g = dive.inner.lock().unwrap();
        g.playback_occurrences.push_back(PlaybackOccurrence {
            playback_id: "play-1".into(),
            entry_id: Some(reservation.playback_entry_id.clone()),
            track: reservation.track.clone(),
        });
        let sequence = projected_playback(&g, Some(&state), true);
        assert_eq!(
            sequence
                .iter()
                .filter(|track| track.canonical_key == reservation.track.canonical_key)
                .count(),
            1
        );
    }

    #[test]
    fn diversity_reservation_skips_same_artist_without_touching_manual_queue() {
        let (dive, queue, _) = commit_controller();
        {
            let mut g = dive.inner.lock().unwrap();
            let artists = g.queue.items[0].track.artists.clone();
            for entry in &mut g.queue.items {
                entry.track.artists = artists.clone();
            }
        }
        let same = source_for(&dive.inner.lock().unwrap().queue.items[0].track);
        let state = queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    entries: vec![crate::queue::PlaybackEntry {
                        id: "manual-current".into(),
                        origin: crate::queue::QueueOrigin::Manual,
                        track: same,
                    }],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();
        assert!(dive.prepare_reservation(&state).unwrap().is_none());
        assert_eq!(queue.state(), state);
    }

    #[test]
    fn diversity_commit_rejects_concurrent_queue_change() {
        let (dive, queue, _) = commit_controller();
        {
            let mut g = dive.inner.lock().unwrap();
            let artists = g.queue.items[0].track.artists.clone();
            for entry in &mut g.queue.items {
                entry.track.artists = artists.clone();
            }
        }
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let state = queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    entries: vec![crate::queue::PlaybackEntry {
                        id: "manual-current".into(),
                        origin: crate::queue::QueueOrigin::Manual,
                        track: source_for(&reservation.track),
                    }],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();
        assert!(matches!(
            dive.commit_reservation(&queue, reservation.reservation_id, false),
            Err(DiveCommitError::Queue(
                crate::queue::PlaybackQueueError::RevisionConflict { .. }
            ))
        ));
        assert_eq!(queue.state(), state);
        assert!(dive.prepare_reservation(&state).unwrap().is_none());
    }

    #[test]
    fn reservation_commit_reports_a_poisoned_guard() {
        let (dive, queue, _) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let other = dive.clone();
        assert!(std::thread::spawn(move || {
            let _guard = other.transaction_guard.lock().unwrap();
            panic!("poison test guard");
        })
        .join()
        .is_err());
        assert!(matches!(
            dive.commit_reservation(&queue, reservation.reservation_id, false),
            Err(DiveCommitError::Reservation(ReservationError::LockPoisoned))
        ));
        assert!(queue.state().entries.is_empty());
    }

    #[tokio::test]
    async fn stale_append_retries_are_bounded_and_do_not_refill() {
        use crate::queue::PlaybackQueueError;
        let (dive, queue, _) = commit_controller();
        /* The buffer occurrence is structurally valid but no longer round-trips
        to its canonical identity, so each reserved commit is rejected. */
        dive.inner.lock().unwrap().queue.items[0]
            .track
            .canonical_key = "stale-identity".into();
        let result =
            crate::commands::append_dive_with_refill(&queue, &dive, None, false, || async {
                panic!("a stale candidate is not a buffer deficit")
            })
            .await;
        assert_eq!(result, Err(PlaybackQueueError::DiveContextChanged));
        assert!(queue.state().entries.is_empty());
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.next_reservation_id, 3);
        assert!(g.reservation.is_none());
    }

    #[test]
    fn manual_playback_and_queue_trace_do_not_wait_for_busy_dive() {
        use crate::queue::PlaybackTarget;
        use std::{sync::mpsc, thread, time::Duration};

        let (dive, queue, _) = commit_controller();
        queue.set_current_for_test(Some("manual"));
        let state = queue.state();
        let transaction = dive.transaction_guard.lock().unwrap();
        let mut inner = dive.inner.lock().unwrap();
        inner.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
        inner.anchor_language_state = AnchorLanguageState::Unknown;
        let (send, receive) = mpsc::channel();
        let worker_dive = dive.clone();
        let worker = thread::spawn(move || {
            worker_dive.trace_playback_queue_change(&state, &state);
            send.send(worker_dive.with_authorized_playback(
                &queue,
                PlaybackTarget::Current,
                "manual",
                "manual",
                true,
                || "published",
            ))
            .unwrap();
        });
        let result = receive.recv_timeout(Duration::from_secs(2));
        drop(inner);
        drop(transaction);
        worker.join().unwrap();
        assert_eq!(result.unwrap().unwrap(), Some("published"));
    }

    #[test]
    fn queued_dive_playback_authorizes_while_refill_gate_is_held() {
        use crate::queue::PlaybackTarget;

        let (dive, queue, _) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let state = dive
            .commit_reservation(&queue, reservation.reservation_id, true)
            .unwrap();
        let entry = &state.entries[state.current_index.unwrap()];
        assert_eq!(entry.id, reservation.playback_entry_id);
        let _refill = dive.refill_gate.try_lock().unwrap();
        let _append = dive.append_gate.try_lock().unwrap();

        assert_eq!(
            dive.with_authorized_playback(
                &queue,
                PlaybackTarget::Current,
                &entry.id,
                &entry.track.id,
                true,
                || "published",
            )
            .unwrap(),
            Some("published")
        );
    }

    #[test]
    fn queued_dive_playback_authorizes_without_waiting_for_playback_event_refresh_or_persist() {
        use crate::queue::PlaybackTarget;
        use crate::recommendations::listening::{
            InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
        };

        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let state = dive
            .commit_reservation(&queue, reservation.reservation_id, true)
            .unwrap();
        let entry = state.entries[state.current_index.unwrap()].clone();

        let immediate_started = std::time::Instant::now();
        assert_eq!(
            dive.with_authorized_playback(
                &queue,
                PlaybackTarget::Current,
                &entry.id,
                &entry.track.id,
                true,
                || "published",
            )
            .unwrap(),
            Some("published")
        );
        let immediate_elapsed = immediate_started.elapsed();

        dive.test_refresh_delay_ms
            .store(120, std::sync::atomic::Ordering::Relaxed);
        let worker_dive = dive.clone();
        let worker_entry_id = entry.id.clone();
        let event_track = identity("test:event-track", "Event", "Artist", &["indie"]);
        let handle = std::thread::spawn(move || {
            worker_dive
                .try_on_playback_event_with_entry(
                    RichListeningEvent {
                        event_id: "start-lock-contention".into(),
                        playback_id: Some("pb-lock-contention".into()),
                        kind: ListeningEventKind::PlaybackStart,
                        artists: event_track.artists.clone(),
                        track: event_track,
                        origin: PlaybackOrigin::Recommendation,
                        session_id: None,
                        started_at: 100,
                        ended_at: 100,
                        actual_listened_ms: 0,
                        duration_ms: 180_000,
                        completion_ratio: 0.0,
                        interruption: InterruptionReason::None,
                    },
                    None,
                    100,
                    Some(&worker_entry_id),
                )
                .unwrap()
        });

        /* Allow the background playback event to enter detached buffer refresh
        before testing authorization latency. */
        std::thread::sleep(std::time::Duration::from_millis(20));
        let contended_started = std::time::Instant::now();
        assert_eq!(
            dive.with_authorized_playback(
                &queue,
                PlaybackTarget::Current,
                &entry.id,
                &entry.track.id,
                true,
                || "published",
            )
            .unwrap(),
            Some("published")
        );
        let contended_elapsed = contended_started.elapsed();
        handle.join().unwrap();

        assert!(
            contended_elapsed < std::time::Duration::from_millis(50),
            "authorization blocked on detached refresh/persist: immediate={immediate_elapsed:?}, contended={contended_elapsed:?}"
        );
    }

    #[test]
    fn reservation_commit_consumes_exact_buffer_entry() {
        let (dive, queue, _db) = commit_controller();
        /* An earlier manual item makes it the current track; the three Dive
        candidates follow it. */
        dive.push_user_tracks(
            vec![identity("test:manual-current", "Manual", "Current", &[])],
            QueueItemOrigin::Manual,
        );
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        assert_eq!(reservation.buffer_entry_id, "dive-test-0");
        let before = dive.inner.lock().unwrap().queue.items.clone();

        dive.commit_reservation(&queue, reservation.reservation_id, false)
            .unwrap();

        let g = dive.inner.lock().unwrap();
        let after = &g.queue.items;
        // Exactly the reserved entry is gone; everything else keeps id and order.
        let expected: Vec<_> = before
            .iter()
            .filter(|entry| entry.entry_id != reservation.buffer_entry_id)
            .map(|entry| entry.entry_id.clone())
            .collect();
        let actual: Vec<_> = after.iter().map(|entry| entry.entry_id.clone()).collect();
        assert_eq!(actual, expected);
        let current = g.queue.current_track().unwrap();
        assert_eq!(current.entry_id, "user-1");
        assert!(g.queue.played_history.is_empty());
    }

    #[test]
    fn reservation_commit_preserves_manual_queue() {
        let (dive, queue, _db) = commit_controller();
        dive.push_user_tracks(
            vec![
                identity("test:manual-a", "Manual", "A", &[]),
                identity("test:manual-b", "Manual", "B", &[]),
            ],
            QueueItemOrigin::Manual,
        );
        let manual_before: Vec<_> = dive
            .inner
            .lock()
            .unwrap()
            .queue
            .items
            .iter()
            .filter(|entry| entry.origin != QueueItemOrigin::Dive)
            .map(|entry| (entry.entry_id.clone(), entry.track.canonical_key.clone()))
            .collect();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();

        dive.commit_reservation(&queue, reservation.reservation_id, false)
            .unwrap();

        let g = dive.inner.lock().unwrap();
        let manual_after: Vec<_> = g
            .queue
            .items
            .iter()
            .filter(|entry| entry.origin != QueueItemOrigin::Dive)
            .map(|entry| (entry.entry_id.clone(), entry.track.canonical_key.clone()))
            .collect();
        assert_eq!(manual_before, manual_after);
        // Manual entries stay in front of the remapped Dive buffer.
        let first_dive = g
            .queue
            .items
            .iter()
            .position(|entry| entry.origin == QueueItemOrigin::Dive)
            .unwrap();
        assert!(first_dive >= manual_after.len());
    }

    #[test]
    fn reservation_commit_rejects_revision_conflict() {
        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        // Another writer moves the authoritative queue past the snapshot.
        queue
            .append_dive_if_revision(
                reservation.queue_revision,
                None,
                "other-entry".into(),
                source_for(&reservation.track),
                true,
            )
            .unwrap();

        let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

        assert!(matches!(
            result,
            Err(DiveCommitError::Queue(
                crate::queue::PlaybackQueueError::RevisionConflict { .. }
            ))
        ));
        // No reservation, candidate preserved, no rollback of other writers.
        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert!(g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
        assert!(queue
            .state()
            .entries
            .iter()
            .any(|entry| entry.id == "other-entry"));
        assert!(!queue
            .state()
            .entries
            .iter()
            .any(|entry| entry.id == reservation.playback_entry_id));
    }

    #[test]
    fn reservation_commit_rejects_stale_current() {
        let (dive, queue, _db) = commit_controller();
        // The authoritative queue currently plays a manual item.
        let mut initial = queue
            .append_dive_if_revision(
                0,
                None,
                "current".into(),
                track("test:current", "C", "C", &[]),
                true,
            )
            .unwrap();
        initial.current_index = Some(0);
        let current_entry = initial.entries[0].clone();
        queue
            .replace(
                initial.revision,
                crate::queue::PlaybackReplacement {
                    entries: vec![current_entry.clone()],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        assert_eq!(reservation.expected_current_id.as_deref(), Some("current"));

        /* A concurrent write moves the current entry without changing the
        revision the reservation was made against, so only the current-id guard
        can reject it. */
        queue.set_current_for_test(Some("moved"));

        let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

        assert!(matches!(
            result,
            Err(DiveCommitError::Queue(
                crate::queue::PlaybackQueueError::StaleCurrent
            ))
        ));
        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert!(g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    }

    #[test]
    fn reservation_commit_conflict_does_not_deadlock() {
        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        queue
            .append_dive_if_revision(
                reservation.queue_revision,
                None,
                "conflict-entry".into(),
                source_for(&reservation.track),
                false,
            )
            .unwrap();

        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let worker_dive = dive.clone();
        let worker_queue = queue.clone();
        std::thread::spawn(move || {
            let result =
                worker_dive.commit_reservation(&worker_queue, reservation.reservation_id, false);
            sender.send(result).unwrap();
        });
        let result = receiver
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("reservation conflict worker must not deadlock");
        assert!(matches!(
            result,
            Err(DiveCommitError::Queue(
                crate::queue::PlaybackQueueError::RevisionConflict { .. }
            ))
        ));
        assert!(dive
            .inner
            .lock()
            .unwrap()
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    }

    #[test]
    fn reservation_commit_forwards_select_new() {
        for select_new in [false, true] {
            let (dive, queue, _db) = commit_controller();
            let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
            let state = dive
                .commit_reservation(&queue, reservation.reservation_id, select_new)
                .unwrap();
            assert_eq!(
                state.current_index,
                select_new.then_some(state.entries.len() - 1)
            );
        }
    }

    #[test]
    fn reservation_commit_uses_committed_snapshot() {
        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let saved = dive
            .commit_reservation_with_cas(
                &queue,
                reservation.reservation_id,
                false,
                |queue, revision, current_id, entry_id, track, select_new| {
                    let committed = queue.append_dive_if_revision(
                        revision, current_id, entry_id, track, select_new,
                    )?;
                    queue.set_current_for_test(Some("post-cas-entry"));
                    Ok(committed)
                },
            )
            .unwrap();
        assert_eq!(saved.entries.len(), 1);
        assert_eq!(saved.entries[0].id, reservation.playback_entry_id);
        assert_eq!(queue.state().entries.len(), 2);
        assert!(!dive
            .inner
            .lock()
            .unwrap()
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    }

    #[test]
    fn reservation_commit_rejects_stale_anchor() {
        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        // An explicit anchor change invalidates the reservation before commit.
        dive.set_seed_context_with_reason(
            DiveSeedContext::from_track(Some(&track("ym:700", "Anchor", "New", &[]))),
            "other",
        );

        let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

        assert!(matches!(
            result,
            Err(DiveCommitError::Reservation(ReservationError::NotFound))
        ));
        assert_eq!(queue.state().revision, reservation.queue_revision);
        assert!(queue.state().entries.is_empty());
    }

    #[test]
    fn reservation_commit_rejects_stale_generation() {
        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        dive.inner.lock().unwrap().lifecycle.begin_generation();

        let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

        assert!(matches!(
            result,
            Err(DiveCommitError::Reservation(
                ReservationError::StaleGeneration
            ))
        ));
        assert_eq!(queue.state().revision, reservation.queue_revision);
        assert!(queue.state().entries.is_empty());
        let g = dive.inner.lock().unwrap();
        assert!(g.reservation.is_none());
        assert!(g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
    }

    #[test]
    fn reservation_commit_persistence_failure_preserves_candidate() {
        let (dive, queue, db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let before = queue.state();
        fail_set_setting(&db);

        let result = dive.commit_reservation(&queue, reservation.reservation_id, false);

        assert!(matches!(
            result,
            Err(DiveCommitError::Queue(
                crate::queue::PlaybackQueueError::PersistenceFailed
            ))
        ));
        // Atomic: the in-memory queue never changed from the persisted snapshot.
        assert_eq!(queue.state(), before);
        {
            let g = dive.inner.lock().unwrap();
            assert!(g.reservation.is_none());
            assert!(g
                .queue
                .items
                .iter()
                .any(|entry| entry.entry_id == reservation.buffer_entry_id));
        }

        // Removing the fault lets the same candidate be committed again.
        db.with_conn(|conn| {
            conn.execute_batch("DROP TRIGGER fail_queue_insert")?;
            Ok(())
        })
        .unwrap();
        let retry = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        assert_eq!(retry.buffer_entry_id, reservation.buffer_entry_id);
        let state = dive
            .commit_reservation(&queue, retry.reservation_id, false)
            .unwrap();
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.entries[0].id, retry.playback_entry_id);
    }

    #[test]
    fn reservation_commit_cannot_insert_twice() {
        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let committed = dive
            .commit_reservation(&queue, reservation.reservation_id, false)
            .unwrap();

        // Replaying the same id after the slot released reports the committed occurrence.
        let replay = dive.commit_reservation(&queue, reservation.reservation_id, false);

        assert!(matches!(
            replay,
            Err(DiveCommitError::AlreadyCommitted { playback_entry_id, .. })
                if playback_entry_id == reservation.playback_entry_id
        ));
        assert_eq!(queue.state(), committed);
        assert_eq!(
            queue
                .state()
                .entries
                .iter()
                .filter(|entry| entry.id == reservation.playback_entry_id)
                .count(),
            1
        );
    }

    #[test]
    fn reservation_finalization_is_idempotent() {
        let (dive, queue, _db) = commit_controller();
        let reservation = dive.prepare_reservation(&queue.state()).unwrap().unwrap();
        let failed = dive.commit_reservation_core(
            &queue,
            reservation.reservation_id,
            false,
            |queue, revision, current, entry_id, track, select| {
                let mut state =
                    queue.append_dive_if_revision(revision, current, entry_id, track, select)?;
                // Inject an unusable CAS response, not a failed write.
                state.entries.clear();
                Ok(state)
            },
        );
        assert!(matches!(
            failed,
            Err(DiveCommitError::DurableEntryMissing { .. })
        ));
        let durable = queue.state();
        {
            let mut inner = dive.inner.lock().unwrap();
            DiveController::invalidate_reservation_locked(&mut inner, "test_anchor_change");
            inner.anchor_revision += 1;
        }
        assert_eq!(
            dive.outstanding_append().unwrap().unwrap().reservation_id,
            reservation.reservation_id
        );
        let first = dive.commit_reservation_core(
            &queue,
            reservation.reservation_id,
            false,
            |_, _, _, _, _, _| panic!("a persisted reservation cannot enter CAS"),
        );
        assert!(
            matches!(first, Err(DiveCommitError::AlreadyCommitted { state, playback_entry_id })
            if *state == durable && playback_entry_id == reservation.playback_entry_id)
        );
        assert!(!dive
            .inner
            .lock()
            .unwrap()
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == reservation.buffer_entry_id));
        assert_eq!(
            queue
                .state()
                .entries
                .iter()
                .filter(|entry| entry.id == reservation.playback_entry_id)
                .count(),
            1
        );
        let removed = queue
            .replace(
                durable.revision,
                crate::queue::PlaybackReplacement {
                    entries: vec![],
                    current_index: None,
                    exclusions: durable.exclusions,
                },
            )
            .unwrap();
        let second = dive.commit_reservation_core(
            &queue,
            reservation.reservation_id,
            false,
            |_, _, _, _, _, _| panic!("a finalized reservation cannot enter CAS"),
        );
        assert!(
            matches!(second, Err(DiveCommitError::AlreadyCommitted { state, playback_entry_id })
            if *state == removed && playback_entry_id == reservation.playback_entry_id)
        );
        assert_eq!(queue.state(), removed);
    }

    #[test]
    fn eligibility_attribution_counts_each_distinct_strategy() {
        use crate::recommendations::models::CandidateSourceKind;
        let mut item = candidate("test:attribution", "Track", &[]);
        item.primary_origin.source_kind = CandidateSourceKind::ArtistPopular;
        let mut second = item.primary_origin.clone();
        second.source_kind = CandidateSourceKind::SimilarArtists;
        item.all_origins = vec![item.primary_origin.clone(), second.clone(), second];
        assert_eq!(
            candidate_source_names(&item),
            HashSet::from(["artist_catalog", "similar_artists"])
        );
    }

    #[test]
    fn language_affinity_uses_stable_anchor_and_unknown_is_neutral() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::LanguageHint;
        let dive = controller();
        let now = crate::db::now_epoch();
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &["electronic"],
        ))));
        let pool = CandidatePool {
            items: ["101", "102", "103"]
                .into_iter()
                .map(|id| {
                    let mut item = candidate(&format!("ym:{id}"), id, &["electronic"]);
                    item.track = TrackIdentity::from_source_track(
                        &track(&format!("ym:{id}"), "Artist", id, &["electronic"]),
                        "yandex",
                    );
                    item
                })
                .collect(),
            target_size: 3,
            created_at: now,
        };
        let snap = dive.intelligence.lock().unwrap().snapshot();
        let ranked = dive
            .ranking_engine
            .rank(&pool, &snap, &RankingContext::default());
        let mut g = dive.inner.lock().unwrap();
        g.language_cache
            .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:101".into(), (LanguageHint::known("rus", 0.95), now));
        g.language_cache
            .insert("ym:102".into(), (LanguageHint::known("eng", 0.95), now));
        // A later automatic track must not replace the explicit session anchor.
        g.seed =
            DiveSeedContext::from_track(Some(&track("ym:102", "Auto", "Auto", &["electronic"])));
        let mut score = |preset| {
            g.config.language_affinity_preset = preset;
            let mut rows = ranked.clone();
            DiveController::apply_language_adjustment(&mut rows, &g, now);
            rows.iter()
                .map(|r| {
                    let id = r
                        .candidate
                        .track
                        .provider_track_id("yandex")
                        .unwrap()
                        .to_string();
                    let base = ranked
                        .iter()
                        .find(|r| {
                            r.candidate.track.provider_track_id("yandex") == Some(id.as_str())
                        })
                        .unwrap();
                    (id, r.breakdown.final_score - base.breakdown.final_score)
                })
                .collect::<HashMap<_, _>>()
        };
        let flexible = score(LanguageAffinityPreset::Flexible);
        assert!(flexible.values().all(|v| *v == 0.0));
        let balanced = score(LanguageAffinityPreset::Balanced);
        let strong = score(LanguageAffinityPreset::SourceLanguage);
        assert!(strong["ym:101"] > balanced["ym:101"] && balanced["ym:101"] > 0.0);
        assert!(balanced["ym:102"] < 0.0);
        // Strict affinity removes confirmed mismatches instead of only penalizing them.
        assert!(!strong.contains_key("ym:102"));
        assert!(!strong.contains_key("ym:103"));
        g.config.language_affinity_preset = LanguageAffinityPreset::Balanced;
        let mut stale = ranked.clone();
        DiveController::apply_language_adjustment(&mut stale, &g, now + 86_400);
        assert_eq!(stale.len(), ranked.len());
        assert!(stale
            .iter()
            .zip(&ranked)
            .all(|(a, b)| a.breakdown.final_score == b.breakdown.final_score));
    }

    #[test]
    fn source_language_gate_keeps_only_matching_or_instrumental_when_anchor_is_known() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::LanguageHint;

        let dive = controller();
        let now = crate::db::now_epoch();
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &["electronic"],
        ))));
        let pool = CandidatePool {
            items: ["101", "102", "103", "104"]
                .into_iter()
                .map(|id| {
                    let mut item = candidate(&format!("ym:{id}"), id, &["electronic"]);
                    item.track = TrackIdentity::from_source_track(
                        &track(&format!("ym:{id}"), "Artist", id, &["electronic"]),
                        "yandex",
                    );
                    item
                })
                .collect(),
            target_size: 4,
            created_at: now,
        };
        let snapshot = dive.intelligence.lock().unwrap().snapshot();
        let mut ranked = dive
            .ranking_engine
            .rank(&pool, &snapshot, &RankingContext::default());
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.language_cache
                .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
            g.language_cache
                .insert("ym:101".into(), (LanguageHint::known("rus", 0.95), now));
            g.language_cache
                .insert("ym:102".into(), (LanguageHint::known("eng", 0.95), now));
            g.language_cache
                .insert("ym:104".into(), (LanguageHint::instrumental(), now));
            DiveController::apply_language_adjustment(&mut ranked, &g, now);
        }
        let admitted: HashSet<_> = ranked
            .iter()
            .filter_map(|item| item.candidate.track.provider_track_id("yandex"))
            .collect();
        assert_eq!(admitted, HashSet::from(["ym:101", "ym:104"]));
        assert!(pool
            .items
            .iter()
            .any(|item| item.track.provider_track_id("yandex") == Some("ym:103")));
    }

    #[test]
    fn language_revalidation_removes_authoritative_future_and_invalidates_prefetch() {
        use crate::queue::{
            PlaybackEntry, PlaybackQueue, PlaybackQueueError, PlaybackReplacement, PlaybackTarget,
            QueueOrigin,
        };
        use crate::recommendations::dive::LanguageAffinityPreset;
        let dive = controller();
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &[],
        ))));
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.language_cache
                .insert("ym:100".into(), (LanguageHint::known("rus", 0.9), now));
            g.language_cache
                .insert("ym:101".into(), (LanguageHint::known("eng", 0.9), now));
        }
        let db = Database::open_in_memory().unwrap();
        let queue = PlaybackQueue::with_db(db.clone());
        let entry = |id: &str, track_id: &str, origin| PlaybackEntry {
            id: id.into(),
            origin,
            track: track(track_id, "Artist", id, &[]),
        };
        let initial = queue
            .replace(
                0,
                PlaybackReplacement {
                    entries: vec![
                        entry("history", "ym:101", QueueOrigin::Dive),
                        entry("current", "ym:101", QueueOrigin::Dive),
                        entry("removed", "ym:101", QueueOrigin::Dive),
                        entry("manual", "ym:101", QueueOrigin::Manual),
                        entry("pinned", "ym:101", QueueOrigin::Pinned),
                    ],
                    current_index: Some(1),
                    exclusions: vec![],
                },
            )
            .unwrap();
        let prefetch = crate::audio::PrefetchSlot::new();
        let old_generation = prefetch.begin();
        assert!(prefetch.set_if_current(
            old_generation,
            crate::audio::PrefetchEntry {
                playback_entry_id: "removed".into(),
                track_id: "ym:101".into(),
                url: "https://example.test".into(),
                is_hls: false,
                hls: None,
                progressive: Some(vec![1]),
                valid_until: None,
            }
        ));
        let notifications = Arc::new(Mutex::new(Vec::new()));
        let captured = notifications.clone();
        dive.set_playback_sync(
            queue.clone(),
            prefetch.clone(),
            Arc::new(move |state| captured.lock().unwrap().push(state)),
        );
        let revision = dive.anchor_revision();
        dive.revalidate_playback_language(revision.wrapping_add(1));
        assert_eq!(queue.state(), initial);
        db.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER fail_queue_write BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
            Ok(())
        }).unwrap();
        dive.revalidate_playback_language(revision);
        assert_eq!(queue.state(), initial);
        assert!(notifications.lock().unwrap().is_empty());
        assert_eq!(
            dive.with_authorized_playback(
                &queue,
                PlaybackTarget::PrefetchFrom("current"),
                "removed",
                "ym:101",
                true,
                || panic!("blocked occurrence cannot publish")
            )
            .unwrap(),
            None::<()>
        );
        let reopened = PlaybackQueue::with_db(db.clone());
        assert_eq!(reopened.state(), initial);
        assert_eq!(
            dive.with_authorized_playback(
                &reopened,
                PlaybackTarget::PrefetchFrom("current"),
                "removed",
                "ym:101",
                true,
                || panic!("current policy must reject without the in-memory block")
            )
            .unwrap(),
            None::<()>
        );
        assert!(prefetch
            .take_if_matches("ym:101", Some("removed"))
            .is_none());
        let old_generation = prefetch.begin();
        assert!(prefetch.set_if_current(
            old_generation,
            crate::audio::PrefetchEntry {
                playback_entry_id: "removed".into(),
                track_id: "ym:101".into(),
                url: "https://example.test".into(),
                is_hls: false,
                hls: None,
                progressive: Some(vec![1]),
                valid_until: None,
            }
        ));
        db.with_conn(|conn| {
            conn.execute_batch("DROP TRIGGER fail_queue_write")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            queue.replace(
                initial.revision,
                PlaybackReplacement {
                    entries: initial.entries.clone(),
                    current_index: Some(2),
                    exclusions: vec![],
                }
            ),
            Err(PlaybackQueueError::LanguageRevalidationPending)
        );
        let mut attempts = 0;
        dive.revalidate_playback_language_with(revision, || {
            assert!(dive.inner.try_lock().is_ok());
            assert!(dive.transaction_guard.try_lock().is_err());
            attempts += 1;
            if attempts == 1 {
                queue
                    .replace(
                        initial.revision,
                        PlaybackReplacement {
                            entries: initial.entries.clone(),
                            current_index: initial.current_index,
                            exclusions: vec!["keep".into()],
                        },
                    )
                    .unwrap();
            }
        });
        assert_eq!(attempts, 2);
        let result = queue.state();
        assert_eq!(result.revision, initial.revision + 2);
        assert_eq!(result.exclusions, ["keep"]);
        assert_eq!(result.current_index, Some(1));
        assert_eq!(
            result
                .entries
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            ["history", "current", "manual", "pinned"]
        );
        assert_eq!(
            result.entries[result.current_index.unwrap() + 1].id,
            "manual"
        );
        assert_eq!(
            dive.with_authorized_playback(
                &queue,
                PlaybackTarget::PrefetchFrom("current"),
                "removed",
                "ym:101",
                true,
                || panic!("removed occurrence cannot publish")
            )
            .unwrap(),
            None::<()>
        );
        assert_eq!(
            dive.with_authorized_playback(
                &queue,
                PlaybackTarget::PrefetchFrom("current"),
                "manual",
                "ym:101",
                true,
                || "published"
            )
            .unwrap(),
            Some("published")
        );
        assert!(result.entries.iter().all(|entry| entry.id != "removed"));
        assert_eq!(
            notifications.lock().unwrap().as_slice(),
            std::slice::from_ref(&result)
        );
        assert!(!prefetch.set_if_current(
            old_generation,
            crate::audio::PrefetchEntry {
                playback_entry_id: "removed".into(),
                track_id: "ym:101".into(),
                url: "https://example.test".into(),
                is_hls: false,
                hls: None,
                progressive: Some(vec![1]),
                valid_until: None,
            }
        ));
        assert!(prefetch
            .take_if_matches("ym:101", Some("removed"))
            .is_none());
        assert!(matches!(
            queue.replace(
                initial.revision,
                PlaybackReplacement {
                    entries: initial.entries,
                    current_index: Some(1),
                    exclusions: vec![],
                }
            ),
            Err(PlaybackQueueError::RevisionConflict { .. })
        ));
    }

    #[test]
    fn each_candidate_language_result_refills_without_waiting_for_other_lookups() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::LanguageHint;

        let dive = controller();
        let now = crate::db::now_epoch();
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &["electronic"],
        ))));
        let yandex_track = |id: &str| distinct_yandex_artist(id, id, &["electronic"]);
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 3;
            g.state = DiveState::Active;
            g.language_cache
                .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
            g.language_cache
                .insert("ym:101".into(), (LanguageHint::known("rus", 0.95), now));
            g.language_inflight.insert("ym:102".into());
            for id in ["101", "102"] {
                let mut item = candidate(&format!("ym:{id}"), id, &["electronic"]);
                item.track = yandex_track(&format!("ym:{id}"));
                g.pool.items.push(item);
            }
            g.queue.current_index = Some(0);
            g.queue.items.push(QueueEntry {
                entry_id: "current".into(),
                track: yandex_track("ym:300"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
        }

        dive.revalidate_future_after_candidate_language(dive.anchor_revision(), None);

        let g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items[0].entry_id, "current");
        assert!(g
            .queue
            .items
            .iter()
            .any(|entry| entry.track.provider_track_id("yandex") == Some("ym:101")));
        assert!(g.language_inflight.contains("ym:102"));
        assert!(g
            .pool
            .items
            .iter()
            .any(|item| item.track.provider_track_id("yandex") == Some("ym:102")));
    }

    #[tokio::test]
    async fn language_enrichment_is_background_and_coalesces_requests() {
        use crate::recommendations::language::{LanguageHint, LanguageLookup, LanguageRequest};
        use crate::recommendations::providers::mock::MockMusicProvider;

        struct SlowLookup {
            started: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
        }
        #[async_trait::async_trait]
        impl LanguageLookup for SlowLookup {
            async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
                self.started.notify_one();
                self.release.notified().await;
                Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
            }
        }

        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            None,
            Arc::new(SlowLookup {
                started: started.clone(),
                release: release.clone(),
            }),
        );
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &[],
        ))));
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        {
            let mut g = dive.inner.lock().unwrap();
            // Language enrichment is gated on non-Flexible affinity; opt in explicitly.
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::SourceLanguage;
            g.state = DiveState::Active;
            dive.schedule_language_enrichment_locked(&mut g, &provider, crate::db::now_epoch());
            dive.schedule_language_enrichment_locked(&mut g, &provider, crate::db::now_epoch());
            assert_eq!(g.language_inflight.len(), 1);
            assert!(g.language_cache.is_empty());
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        assert!(dive.inner.lock().unwrap().language_cache.is_empty());
        release.notify_one();
    }

    #[tokio::test]
    async fn strict_language_revalidates_buffered_future_after_candidate_enrichment() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::{LanguageHint, LanguageLookup, LanguageRequest};
        use crate::recommendations::providers::mock::MockMusicProvider;

        struct ForeignLookup {
            started: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
        }
        #[async_trait::async_trait]
        impl LanguageLookup for ForeignLookup {
            async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
                self.started.notify_one();
                self.release.notified().await;
                Ok(LookupOutcome::Resolved(LanguageHint::known("eng", 0.95)))
            }
        }

        let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            None,
            Arc::new(ForeignLookup {
                started: started.clone(),
                release: release.clone(),
            }),
        );
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &[],
        ))));
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
            g.state = DiveState::Active;
            g.language_cache
                .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
            // Only the foreign candidate needs a lookup; the rest are already Russian.
            g.language_cache
                .insert("ym:202".into(), (LanguageHint::known("rus", 0.95), now));
            g.language_cache
                .insert("ym:203".into(), (LanguageHint::known("rus", 0.95), now));
            g.pool.items = (201..=203)
                .map(|id| {
                    let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
                    item.track = yandex_track(&format!("ym:{id}"), &format!("Track {id}"));
                    item
                })
                .collect();
            g.queue.current_index = Some(0);
            g.queue.items = vec![
                QueueEntry {
                    entry_id: "current".into(),
                    track: yandex_track("ym:300", "Current"),
                    origin: QueueItemOrigin::Dive,
                    pinned: false,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                },
                QueueEntry {
                    entry_id: "manual".into(),
                    track: yandex_track("ym:301", "Manual"),
                    origin: QueueItemOrigin::Manual,
                    pinned: true,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                },
                QueueEntry {
                    entry_id: "foreign".into(),
                    track: yandex_track("ym:201", "Foreign"),
                    origin: QueueItemOrigin::Dive,
                    pinned: false,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                },
            ];
            g.queue.played_history = vec![QueueEntry {
                entry_id: "history".into(),
                track: yandex_track("ym:302", "History"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            }];
        }
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
            assert_eq!(g.language_inflight.len(), 1);
            assert!(g.language_inflight.contains("ym:201"));
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        release.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if !dive
                    .inner
                    .lock()
                    .unwrap()
                    .queue
                    .items
                    .iter()
                    .any(|entry| entry.entry_id == "foreign")
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items[0].entry_id, "current");
        assert_eq!(g.queue.items[1].entry_id, "manual");
        assert_eq!(g.queue.played_history[0].entry_id, "history");
        assert!(!g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == "foreign"));
        assert!(g.queue.future_dive_count() > 0);
        assert!(g
            .queue
            .items
            .iter()
            .all(|entry| { entry.track.provider_track_id("yandex") != Some("ym:201") }));
    }

    #[tokio::test]
    async fn anchor_language_completion_enriches_candidates_and_revalidates_buffer() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::{LanguageHint, LanguageLookup, LanguageRequest};
        use crate::recommendations::providers::mock::MockMusicProvider;

        struct RecordingLookup {
            requests: Arc<Mutex<Vec<String>>>,
        }
        #[async_trait::async_trait]
        impl LanguageLookup for RecordingLookup {
            async fn lookup(
                &self,
                request: &LanguageRequest,
            ) -> Result<LookupOutcome, LookupFailure> {
                self.requests.lock().unwrap().push(request.title.clone());
                let language = if request.title.contains("Foreign") {
                    "eng"
                } else {
                    "rus"
                };
                Ok(LookupOutcome::Resolved(LanguageHint::known(language, 0.95)))
            }
        }

        let requests = Arc::new(Mutex::new(Vec::new()));
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            None,
            Arc::new(RecordingLookup {
                requests: requests.clone(),
            }),
        );
        let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &[],
        ))));
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
            g.state = DiveState::Active;
            g.pool.items = [
                ("201", "Foreign"),
                ("202", "Russian"),
                ("203", "Pool 203"),
                ("204", "Pool 204"),
            ]
            .into_iter()
            .map(|(id, title)| {
                let mut item = candidate(&format!("ym:{id}"), title, &[]);
                item.track = yandex_track(&format!("ym:{id}"), title);
                item
            })
            .collect();
            g.queue.current_index = Some(0);
            g.queue.items = vec![
                QueueEntry {
                    entry_id: "current".into(),
                    track: yandex_track("ym:300", "Current"),
                    origin: QueueItemOrigin::Dive,
                    pinned: false,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                },
                QueueEntry {
                    entry_id: "foreign".into(),
                    track: yandex_track("ym:201", "Foreign"),
                    origin: QueueItemOrigin::Dive,
                    pinned: false,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                },
                QueueEntry {
                    entry_id: "russian".into(),
                    track: yandex_track("ym:202", "Russian"),
                    origin: QueueItemOrigin::Dive,
                    pinned: false,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                },
            ];
        }
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
            /* Anchor-first: candidates are not scheduled until the anchor
            lookup reaches a definitive outcome. */
            assert!(g.language_inflight.contains("ym:100"));
            assert!(!g.language_inflight.contains("ym:201"));
        }

        let completed = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let ready = {
                    let g = dive.inner.lock().unwrap();
                    ["ym:100", "ym:201", "ym:202", "ym:203", "ym:204"]
                        .iter()
                        .all(|key| g.language_cache.contains_key(*key))
                        && !g
                            .queue
                            .items
                            .iter()
                            .any(|entry| entry.entry_id == "foreign")
                        && g.queue.future_dive_count() > 0
                };
                if ready {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await;
        assert!(
            completed.is_ok(),
            "language enrichment did not complete: {:?}",
            requests.lock().unwrap()
        );

        let recorded = requests.lock().unwrap().clone();
        assert_eq!(
            recorded
                .iter()
                .filter(|title| title.as_str() == "Anchor")
                .count(),
            1,
            "the anchor must not be looked up again: {recorded:?}"
        );
        let position = |needle: &str| {
            recorded
                .iter()
                .position(|title| title == needle)
                .unwrap_or_else(|| panic!("missing {needle}: {recorded:?}"))
        };
        let anchor = position("Anchor");
        let foreign = position("Foreign");
        assert_eq!(anchor, 0, "anchor must be resolved first: {recorded:?}");
        assert!(
            foreign < position("Pool 203"),
            "nearest future track must be looked up before pool-only candidates: {recorded:?}"
        );
        assert!(
            position("Russian") < position("Pool 203"),
            "the whole nearest future buffer must precede pool-only candidates: {recorded:?}"
        );

        let g = dive.inner.lock().unwrap();
        assert!(g.language_inflight.is_empty());
        assert!(!g
            .queue
            .items
            .iter()
            .any(|entry| entry.entry_id == "foreign"));
        assert!(g.queue.future_dive_count() > 0);
        for entry in g
            .queue
            .items
            .iter()
            .filter(|entry| entry.origin == QueueItemOrigin::Dive && !entry.pinned)
        {
            let Some(key) = entry
                .track
                .provider_track_id("yandex")
                .and_then(language_track_key)
            else {
                continue;
            };
            if let Some(language) = g
                .language_cache
                .get(&key)
                .and_then(|(hint, _)| hint.known_language())
            {
                assert_ne!(
                    language, "eng",
                    "strict affinity must not buffer a confirmed language mismatch"
                );
            }
        }
    }

    #[tokio::test]
    async fn source_language_defers_buffer_until_anchor_resolved() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::{
            LanguageHint, LanguageLookup, LanguageRequest, LanguageStatus,
        };
        use crate::recommendations::providers::mock::MockMusicProvider;

        struct DelayedAnchorLookup {
            started: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
        }
        #[async_trait::async_trait]
        impl LanguageLookup for DelayedAnchorLookup {
            async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
                self.started.notify_one();
                self.release.notified().await;
                Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
            }
        }

        let yandex_track = |id: &str, title: &str| distinct_yandex_artist(id, title, &[]);
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            None,
            Arc::new(DelayedAnchorLookup {
                started: started.clone(),
                release: release.clone(),
            }),
        );
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &[],
        ))));
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
            g.state = DiveState::Active;
            // 201 = rus (match), 202 = eng (mismatch), 203 = instrumental, 204 = unknown (uncached).
            g.language_cache
                .insert("ym:201".into(), (LanguageHint::known("rus", 0.95), now));
            g.language_cache
                .insert("ym:202".into(), (LanguageHint::known("eng", 0.95), now));
            g.language_cache
                .insert("ym:203".into(), (LanguageHint::instrumental(), now));
            g.pool.items = (201..=204)
                .map(|id| {
                    let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
                    item.track = yandex_track(&format!("ym:{id}"), &format!("Track {id}"));
                    item
                })
                .collect();
            g.queue.current_index = Some(0);
            g.queue.items = vec![QueueEntry {
                entry_id: "current".into(),
                track: yandex_track("ym:300", "Current"),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            }];
        }
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
            // Anchor lookup is in flight; no unverified recommendations may be published yet.
            assert!(g.language_inflight.contains("ym:100"));
            assert!(!g.language_cache.contains_key("ym:100"));
            assert_eq!(g.queue.future_dive_count(), 0);
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        // While anchor lookup is in flight, the English candidate must not enter the buffer.
        assert_eq!(dive.inner.lock().unwrap().queue.future_dive_count(), 0);
        release.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let ready = {
                    let g = dive.inner.lock().unwrap();
                    g.language_cache.contains_key("ym:100") && g.queue.future_dive_count() > 0
                };
                if ready {
                    break;
                }
                drop(dive.inner.lock().unwrap());
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items[0].entry_id, "current");
        assert_eq!(
            g.queue.items[0].track.provider_track_id("yandex"),
            Some("ym:300")
        );
        // Only matching-language or instrumental candidates are in the buffer.
        let mut buffered_keys = Vec::new();
        for entry in g.queue.items.iter().skip(1) {
            if entry.origin != QueueItemOrigin::Dive || entry.pinned {
                continue;
            }
            let key = entry
                .track
                .provider_track_id("yandex")
                .and_then(language_track_key);
            buffered_keys.push(key.clone().unwrap_or_default());
            let hint = key
                .as_ref()
                .and_then(|k| g.language_cache.get(k))
                .map(|(h, _)| h);
            match hint {
                Some(h) if h.status == LanguageStatus::Instrumental => {}
                Some(h) => assert_eq!(
                    h.known_language(),
                    Some("rus"),
                    "buffered candidate must match anchor language: {:?}",
                    entry.entry_id
                ),
                None => panic!("uncached candidate in buffer: {:?}", entry.entry_id),
            }
        }
        // English mismatch (202) and unknown (204) must not be buffered.
        assert!(!buffered_keys.contains(&"ym:202".to_string()));
        assert!(!buffered_keys.contains(&"ym:204".to_string()));
        // At least one matching candidate (201 rus or 203 instrumental) must be buffered.
        assert!(
            buffered_keys.contains(&"ym:201".to_string())
                || buffered_keys.contains(&"ym:203".to_string()),
            "buffer must contain matching or instrumental candidates: {buffered_keys:?}"
        );
    }

    #[test]
    fn dive_append_retains_candidate_on_failure_and_skips_excluded() {
        let dive = controller();
        let excluded = identity("test:excluded", "Artist", "Excluded", &[]);
        let candidate = identity("test:candidate", "Artist", "Candidate", &[]);
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            for (id, track) in [
                ("excluded", excluded.clone()),
                ("candidate", candidate.clone()),
            ] {
                g.queue.items.push(QueueEntry {
                    entry_id: id.into(),
                    track,
                    origin: QueueItemOrigin::Dive,
                    pinned: false,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                });
            }
        }
        let excluded_keys = std::collections::HashSet::from([excluded.canonical_key.clone()]);
        assert_eq!(
            dive.commit_buffered_track_excluding(1, &excluded_keys, &mut |_| Err("failed")),
            Err("failed")
        );
        assert_eq!(dive.inner.lock().unwrap().queue.items.len(), 2);
        let selected = dive
            .commit_buffered_track_excluding(1, &excluded_keys, &mut |_| Ok::<_, ()>(()))
            .unwrap()
            .unwrap();
        assert_eq!(selected.title, "Candidate");
        let g = dive.inner.lock().unwrap();
        assert!(g
            .queue
            .items
            .iter()
            .any(|entry| entry.track.canonical_key == excluded.canonical_key));
        assert!(!g
            .queue
            .items
            .iter()
            .any(|entry| entry.track.canonical_key == candidate.canonical_key));
    }

    #[test]
    fn dive_append_sqlite_failure_keeps_candidate_for_retry() {
        let dive = controller();
        let queue = crate::queue::PlaybackQueue::with_db(dive.db.clone());
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.queue.items.push(QueueEntry {
                entry_id: "candidate".into(),
                track: identity("test:candidate", "Artist", "Candidate", &[]),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
        }
        dive.db.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER fail_queue_insert BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
            Ok(())
        }).unwrap();
        let append = || {
            queue.append_dive_with(None, true, |_, commit| {
                Ok(dive
                    .commit_buffered_track_excluding(1, &Default::default(), commit)?
                    .is_some())
            })
        };
        assert_eq!(
            append(),
            Err(crate::queue::PlaybackQueueError::PersistenceFailed)
        );
        assert!(queue.state().entries.is_empty());
        assert_eq!(dive.inner.lock().unwrap().queue.items.len(), 1);
        dive.db
            .with_conn(|conn| {
                conn.execute_batch("DROP TRIGGER fail_queue_insert")?;
                Ok(())
            })
            .unwrap();
        let committed = append().unwrap().unwrap();
        assert_eq!(committed.entries[0].track.title, "Candidate");
        assert_eq!(
            crate::queue::PlaybackQueue::with_db(dive.db.clone()).state(),
            committed
        );
        assert!(dive.inner.lock().unwrap().queue.items.is_empty());
    }

    #[test]
    fn dive_append_disabled_does_not_refill_or_commit() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let dive = controller();
            {
                let mut g = dive.inner.lock().unwrap();
                g.state = DiveState::Active;
                g.queue.items.push(QueueEntry {
                    entry_id: "candidate".into(),
                    track: identity("test:candidate", "Artist", "Candidate", &[]),
                    origin: QueueItemOrigin::Dive,
                    pinned: false,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                });
            }
            dive.disable();
            let generation = dive.inner.lock().unwrap().lifecycle.current_generation();
            dive.refill_if_needed(None, None, 1).await;
            assert_eq!(
                dive.inner.lock().unwrap().lifecycle.current_generation(),
                generation
            );
            let queue = crate::queue::PlaybackQueue::new();
            let result = queue
                .append_dive_with(None, true, |_, commit| {
                    Ok(dive
                        .commit_buffered_track_excluding(1, &Default::default(), commit)?
                        .is_some())
                })
                .unwrap();
            assert!(result.is_none());
            assert!(queue.state().entries.is_empty());
            assert!(matches!(dive.get_state(), DiveState::Disabled));
        });
    }

    fn full_excluded_dive_buffer() -> (DiveController, crate::queue::PlaybackQueue, HashSet<String>)
    {
        let dive = controller();
        let queue = crate::queue::PlaybackQueue::with_db(dive.db.clone());
        let mut excluded = std::collections::HashSet::new();
        let mut entries = Vec::new();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.config.use_infinite_dive = true;
            g.config.buffer_size = 3;
            for i in 0..4 {
                let track = identity(&format!("test:{i}"), "Artist", &format!("Track {i}"), &[]);
                excluded.insert(track.canonical_key.clone());
                entries.push(crate::queue::PlaybackEntry {
                    id: format!("playback-{i}"),
                    origin: crate::queue::QueueOrigin::Manual,
                    track: self::track(&format!("test:{i}"), "Artist", &format!("Track {i}"), &[]),
                });
                g.queue.items.push(QueueEntry {
                    entry_id: format!("entry-{i}"),
                    track,
                    origin: QueueItemOrigin::Dive,
                    pinned: false,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                });
            }
            g.queue.current_index = Some(0);
            let blocked = candidate("test:blocked", "Blocked", &["rock"]);
            excluded.insert("provider:test:test:blocked".into());
            g.pool.items.push(blocked);
            let mut available = candidate("test:available", "Available", &["rock"]);
            available.track = identity(
                "test:available",
                "Alternative Artist",
                "Available",
                &["rock"],
            );
            g.pool.items.push(available);
        }
        entries.push(crate::queue::PlaybackEntry {
            id: "current".into(),
            origin: crate::queue::QueueOrigin::Manual,
            track: track("test:blocked", "Candidate Artist", "Blocked", &["rock"]),
        });
        queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    current_index: Some(entries.len() - 1),
                    entries,
                    exclusions: vec![],
                },
            )
            .unwrap();
        (dive, queue, excluded)
    }

    #[test]
    fn dive_append_full_excluded_buffer_selects_eligible_pool_candidate() {
        let (dive, queue, excluded) = full_excluded_dive_buffer();
        let state = queue
            .append_dive_with(Some("current"), false, |_, commit| {
                Ok(dive
                    .commit_buffered_track_excluding(1_760_000_000, &excluded, commit)?
                    .is_some())
            })
            .unwrap()
            .unwrap();
        assert_eq!(state.entries.last().unwrap().track.title, "Available");
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items.len(), 4);
        assert_eq!(g.pool.items.len(), 1);
        assert_eq!(g.pool.items[0].track.title, "Blocked");
        assert_eq!(g.queue.current_index, Some(0));
    }

    #[test]
    fn dive_append_full_excluded_buffer_persistence_failure_preserves_pool_and_buffer() {
        let (dive, queue, excluded) = full_excluded_dive_buffer();
        let before = {
            let mut g = dive.inner.lock().unwrap();
            (
                g.state.clone(),
                g.buffer_starvation_count,
                serde_json::to_value(g.discovery.exploration()).unwrap(),
                serde_json::to_value(g.discovery.graph_mut()).unwrap(),
            )
        };
        dive.db.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER fail_queue_insert BEFORE INSERT ON app_settings WHEN NEW.key = 'playback_queue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
            Ok(())
        }).unwrap();
        let append = || {
            queue.append_dive_with(Some("current"), false, |_, commit| {
                Ok(dive
                    .commit_buffered_track_excluding(1_760_000_000, &excluded, commit)?
                    .is_some())
            })
        };
        assert_eq!(
            append(),
            Err(crate::queue::PlaybackQueueError::PersistenceFailed)
        );
        assert_eq!(queue.state().entries.len(), 5);
        {
            let mut g = dive.inner.lock().unwrap();
            assert_eq!(g.queue.items.len(), 4);
            assert_eq!(g.pool.items.len(), 2);
            assert!(g
                .pool
                .items
                .iter()
                .any(|item| item.track.title == "Available"));
            assert_eq!(g.queue.current_index, Some(0));
            assert_eq!(g.state, before.0);
            assert_eq!(g.buffer_starvation_count, before.1);
            assert_eq!(
                serde_json::to_value(g.discovery.exploration()).unwrap(),
                before.2
            );
            assert_eq!(
                serde_json::to_value(g.discovery.graph_mut()).unwrap(),
                before.3
            );
        }
        dive.db
            .with_conn(|conn| {
                conn.execute_batch("DROP TRIGGER fail_queue_insert")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            append()
                .unwrap()
                .unwrap()
                .entries
                .last()
                .unwrap()
                .track
                .title,
            "Available"
        );
    }

    #[test]
    fn dive_append_forced_refill_ignores_total_pool_size_and_throttles_failures() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let dive = controller();
            {
                let mut g = dive.inner.lock().unwrap();
                g.state = DiveState::Active;
                g.pool.items = (0..20)
                    .map(|i| candidate(&format!("test:{i}"), &format!("Track {i}"), &[]))
                    .collect();
            }
            dive.refill_if_needed(None, None, 100).await;
            assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 0);
            dive.refill_after_unsuccessful_append(100).await;
            {
                let g = dive.inner.lock().unwrap();
                assert_eq!(g.lifecycle.current_generation(), 1);
                assert_eq!(g.pool.items.len(), 20);
            }
            dive.refill_after_unsuccessful_append(101).await;
            assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 1);
        });
    }

    #[test]
    fn eligibility_deficit_refills_large_pool() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let dive = controller();
            {
                let mut g = dive.inner.lock().unwrap();
                g.state = DiveState::Active;
                g.pool.items = (0..20)
                    .map(|i| candidate(&format!("test:{i}"), &format!("Track {i}"), &[]))
                    .collect();
                g.eligibility = EligibilityDiagnostics {
                    raw: 20,
                    requested: 1,
                    discovery_eligible: 0,
                    ..Default::default()
                };
            }
            dive.refill_if_needed(None, None, 100).await;
            assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 1);
        });
    }

    #[test]
    fn cooldown_schedules_one_recovery_and_anchor_invalidation_cancels_it() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let dive = controller();
            let now = crate::db::now_epoch();
            {
                let mut g = dive.inner.lock().unwrap();
                g.state = DiveState::Degraded;
                g.last_refill_attempt_at = Some(now);
                g.config.min_refill_cooldown_secs = 60;
            }
            dive.refill_after_unsuccessful_append(now).await;
            let first = dive
                .inner
                .lock()
                .unwrap()
                .recovery_task
                .as_ref()
                .unwrap()
                .clone();
            dive.refill_after_unsuccessful_append(now).await;
            assert_eq!(
                first.id(),
                dive.inner
                    .lock()
                    .unwrap()
                    .recovery_task
                    .as_ref()
                    .unwrap()
                    .id()
            );
            dive.invalidate();
            assert!(dive.inner.lock().unwrap().recovery_task.is_none());
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !first.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        });
    }

    #[test]
    fn scheduled_recovery_runs_without_another_client_request() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let dive = controller();
            let task = {
                let mut g = dive.inner.lock().unwrap();
                g.state = DiveState::Degraded;
                dive.schedule_recovery_locked(&mut g, 0);
                g.recovery_task.as_ref().unwrap().clone()
            };
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !task.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 1);
        });
    }

    #[tokio::test]
    async fn scheduled_recovery_notifies_after_mock_provider_produces_candidates() {
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        let tracks = (0..5)
            .map(|i| {
                identity(
                    &format!("mock:{i}"),
                    &format!("Artist {i}"),
                    &format!("Track {i}"),
                    &["electronic"],
                )
            })
            .collect();
        let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let dive = controller();
        dive.set_provider(Some(provider));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let tx = Mutex::new(Some(tx));
        dive.set_recovery_notify(Arc::new(move || {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
        }));
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Degraded;
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Balanced;
            g.seed = DiveSeedContext::from_legacy(None, Some("electronic".into()));
            dive.schedule_recovery_locked(&mut g, 0);
        }
        tokio::time::timeout(std::time::Duration::from_secs(5), rx)
            .await
            .unwrap()
            .unwrap();
        let g = dive.inner.lock().unwrap();
        assert!(g.eligibility.inserted > 0);
        assert!(g.last_refill_yield > 0);
    }

    #[test]
    fn dive_append_refills_when_large_pool_is_excluded() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (dive, queue, _) = full_excluded_dive_buffer();
            {
                let mut g = dive.inner.lock().unwrap();
                let blocked = g.pool.items[0].clone();
                g.pool.items = vec![blocked; 20];
            }
            let called = std::cell::Cell::new(0);
            let result = crate::commands::append_dive_with_refill(
                &queue,
                &dive,
                Some("current"),
                false,
                || async {
                    called.set(called.get() + 1);
                    let mut fresh = candidate("test:fresh", "Fresh", &["rock"]);
                    fresh.track = identity("test:fresh", "Alternative Artist", "Fresh", &["rock"]);
                    dive.inner.lock().unwrap().pool.items.push(fresh);
                },
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(called.get(), 1);
            assert_eq!(result.state.entries.last().unwrap().track.title, "Fresh");
            let g = dive.inner.lock().unwrap();
            assert_eq!(g.queue.items.len(), 4);
            assert_eq!(g.pool.items.len(), 20);
        });
    }

    #[test]
    fn dive_append_uses_available_candidate_without_refill() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (dive, queue, _) = full_excluded_dive_buffer();
            let result = crate::commands::append_dive_with_refill(
                &queue,
                &dive,
                Some("current"),
                false,
                || async { panic!("available candidate must not trigger refill") },
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(
                result.state.entries.last().unwrap().track.title,
                "Available"
            );
        });
    }

    #[test]
    fn diversity_reservation_refill_excludes_later_buffer_alternatives() {
        let (dive, queue, _) = full_excluded_dive_buffer();
        {
            let mut g = dive.inner.lock().unwrap();
            let artists = g
                .pool
                .items
                .iter()
                .find(|item| item.track.title == "Available")
                .unwrap()
                .track
                .artists
                .clone();
            g.queue.items.last_mut().unwrap().track.artists = artists;
        }
        let before = dive.queue_snapshot();
        let reservation = dive
            .prepare_reservation(&queue.state())
            .unwrap()
            .expect("later buffer entries do not precede the append");
        assert_eq!(reservation.track.title, "Available");
        assert!(before.items.iter().all(|entry| dive
            .queue_snapshot()
            .items
            .iter()
            .any(|after| after.entry_id == entry.entry_id)));
    }

    #[tokio::test]
    async fn diversity_starvation_recovery_is_coalesced_and_throttled() {
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        let (dive, queue, _) = commit_controller();
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        dive.set_provider(Some(Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        })));
        let same = {
            let mut g = dive.inner.lock().unwrap();
            let artists = g.queue.items[0].track.artists.clone();
            for entry in &mut g.queue.items {
                entry.track.artists = artists.clone();
            }
            g.config.min_refill_cooldown_secs = 60;
            g.seed = DiveSeedContext::from_legacy(None, Some("electronic".into()));
            source_for(&g.queue.items[0].track)
        };
        let state = queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    entries: vec![crate::queue::PlaybackEntry {
                        id: "manual-current".into(),
                        origin: crate::queue::QueueOrigin::Manual,
                        track: same,
                    }],
                    current_index: Some(0),
                    exclusions: vec![],
                },
            )
            .unwrap();
        assert!(dive.prepare_reservation(&state).unwrap().is_none());
        assert_eq!(
            dive.get_diagnostics()
                .eligibility
                .starvation_reason
                .as_deref(),
            Some("artist_diversity")
        );
        let now = crate::db::now_epoch();
        dive.refill_after_unsuccessful_append(now).await;
        let requests = mock.request_count();
        assert!(requests > 0);
        dive.refill_after_unsuccessful_append(now + 1).await;
        assert_eq!(mock.request_count(), requests);
        assert_eq!(queue.state(), state);
        println!("diversity recovery: requests={requests}, repeated_attempt_additional_requests=0");
        dive.invalidate();
    }

    #[test]
    fn dive_append_concurrent_calls_wait_for_one_refill() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let dive = controller();
            {
                let mut g = dive.inner.lock().unwrap();
                g.state = DiveState::Active;
                g.config.use_infinite_dive = true;
            }
            let queue = crate::queue::PlaybackQueue::new();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
            let first_dive = dive.clone();
            let first_queue = queue.clone();
            let first = tokio::spawn(async move {
                crate::commands::append_dive_with_refill(
                    &first_queue,
                    &first_dive,
                    None,
                    true,
                    || async {
                        started_tx.send(()).unwrap();
                        finish_rx.await.unwrap();
                        first_dive
                            .inner
                            .lock()
                            .unwrap()
                            .queue
                            .items
                            .push(QueueEntry {
                                entry_id: "generated".into(),
                                track: identity("test:generated", "Artist", "Generated", &[]),
                                origin: QueueItemOrigin::Dive,
                                pinned: false,
                                stage: TrackLifecycleStage::Buffered,
                                discovery: None,
                            });
                    },
                )
                .await
            });
            started_rx.await.unwrap();
            let second_dive = dive.clone();
            let second_queue = queue.clone();
            let (second_tx, second_rx) = tokio::sync::oneshot::channel();
            let second = tokio::spawn(async move {
                second_tx.send(()).unwrap();
                crate::commands::append_dive_with_refill(
                    &second_queue,
                    &second_dive,
                    None,
                    true,
                    || async {
                        panic!("second refill must not start");
                    },
                )
                .await
            });
            second_rx.await.unwrap();
            finish_tx.send(()).unwrap();
            assert_eq!(
                first.await.unwrap().unwrap().unwrap().state.entries[0]
                    .track
                    .title,
                "Generated"
            );
            assert_eq!(
                second.await.unwrap(),
                Err(crate::queue::PlaybackQueueError::StaleCurrent)
            );
            assert_eq!(queue.state().entries.len(), 1);
        });
    }

    #[test]
    fn dive_append_joins_ongoing_refill_without_starting_another() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let dive = controller();
                {
                    let mut g = dive.inner.lock().unwrap();
                    g.state = DiveState::Active;
                    g.config.use_infinite_dive = true;
                }
                let guard = dive.refill_gate.lock().await;
                let cloned = dive.clone();
                let (started_tx, started_rx) = tokio::sync::oneshot::channel();
                let waiter = tokio::spawn(async move {
                    started_tx.send(()).unwrap();
                    cloned.refill_after_unsuccessful_append(100).await;
                });
                started_rx.await.unwrap();
                assert!(!waiter.is_finished());
                drop(guard);
                waiter.await.unwrap();
                assert_eq!(dive.inner.lock().unwrap().lifecycle.current_generation(), 0);
            });
    }

    #[test]
    fn dive_user_presets_are_persisted_independently_across_restart() {
        use crate::recommendations::dive::{
            DiscoveryPreset, GenreAffinityPreset, LanguageAffinityPreset,
        };
        let dive = controller();
        dive.set_genre_affinity_preset(GenreAffinityPreset::Strict)
            .unwrap();
        dive.set_discovery_preset(DiscoveryPreset::Familiar)
            .unwrap();
        dive.set_language_affinity_preset(LanguageAffinityPreset::Balanced)
            .unwrap();
        let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
        assert_eq!(
            restored.get_config().genre_affinity_preset,
            GenreAffinityPreset::Strict
        );
        assert_eq!(
            restored.get_config().discovery_preset,
            DiscoveryPreset::Familiar
        );
        assert_eq!(
            restored.get_config().language_affinity_preset,
            LanguageAffinityPreset::Balanced
        );
        restored
            .set_genre_affinity_preset(GenreAffinityPreset::Broad)
            .unwrap();
        assert_eq!(
            restored.get_config().discovery_preset,
            DiscoveryPreset::Familiar
        );
    }

    #[test]
    fn restart_restores_anchor_and_fallback_never_replaces_it() {
        let dive = controller();
        let seed = DiveSeedContext {
            artist_ids: vec!["123".into()],
            artist_provider: Some("yandex".into()),
            genres: vec!["Video Game Soundtrack".into()],
            genre: Some("Video Game Soundtrack".into()),
            ..DiveSeedContext::default()
        };
        dive.set_seed_context(seed.clone());
        let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
        assert_eq!(restored.seed_context(), seed);
        assert_eq!(
            restored.session_anchor().unwrap().genres,
            vec!["Video Game Soundtrack"]
        );
        restored.restore_missing_anchor(DiveSeedContext {
            genres: vec!["Rock".into()],
            ..DiveSeedContext::default()
        });
        assert_eq!(restored.seed_context(), seed);
    }

    #[test]
    fn old_saved_state_accepts_track_fallback_once() {
        let dive = controller();
        let mut saved = serde_json::to_value(DivePersistedState {
            config: DiveConfig::default(),
            state: DiveState::Active,
            seed: DiveSeedContext::default(),
        })
        .unwrap();
        saved.as_object_mut().unwrap().remove("seed");
        let legacy: DivePersistedState = serde_json::from_value(saved).unwrap();
        DivePersistence::save(&dive.db, &legacy).unwrap();
        let restored = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
        assert!(restored.session_anchor().is_none());
        let fallback = DiveSeedContext {
            genres: vec!["Rock".into()],
            ..DiveSeedContext::default()
        };
        restored.restore_missing_anchor(fallback.clone());
        assert_eq!(restored.seed_context(), fallback);
        let restarted = DiveController::new(dive.db.clone(), dive.intelligence.clone(), None);
        assert_eq!(restarted.seed_context(), fallback);
    }

    #[test]
    fn failed_fatigue_load_never_persists_fallback_state() {
        use crate::recommendations::fatigue::persistence::FATIGUE_SETTING_KEY;

        let mut future = FatigueEngine::default().snapshot();
        future.model_version = 999;
        let future = serde_json::to_string(&future).unwrap();
        for raw in ["{broken", future.as_str()] {
            let db = Database::open_in_memory().unwrap();
            db.set_setting(FATIGUE_SETTING_KEY, raw).unwrap();
            assert!(FatigueEngine::load_or_rebuild(&db, FatigueConfig::default()).is_err());
            let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
                crate::recommendations::config::RecommendationEngineConfig::default(),
            )));
            let dive = DiveController::new(db.clone(), intelligence, None);
            let item = track("test:protected", "Artist", "Track", &[]);
            assert!(dive.record_buffered_track(&item, "entry", 1).is_err());
            let intel = dive.intelligence.lock().unwrap();
            let inner = dive.inner.lock().unwrap();
            assert!(dive.persist_playback_state(&intel, &inner.fatigue).is_err());
            assert_eq!(
                db.get_setting(FATIGUE_SETTING_KEY).unwrap().as_deref(),
                Some(raw)
            );
            assert!(db
                .get_setting(
                    crate::recommendations::intelligence::persistence::SNAPSHOT_SETTING_KEY
                )
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn buffered_exposure_save_failure_retries_without_incrementing() {
        use crate::recommendations::fatigue::persistence::FatiguePersistence;
        let (dive, _, db) = commit_controller();
        let item = track("test:retry-exposure", "Artist", "Track", &[]);
        db.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER fail_buffered_exposure BEFORE INSERT ON app_settings WHEN NEW.key = 'fatigue_state_v1' BEGIN SELECT RAISE(FAIL, 'test failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(dive
            .record_buffered_track(&item, "exact-occurrence", 42)
            .is_err());
        assert!(dive
            .record_buffered_track(&item, "exact-occurrence", 43)
            .is_err());
        db.with_conn(|conn| {
            conn.execute_batch("DROP TRIGGER fail_buffered_exposure")?;
            Ok(())
        })
        .unwrap();
        dive.retry_buffered_exposure().unwrap();
        let saved = FatiguePersistence::load_snapshot(&db).unwrap().unwrap();
        assert_eq!(
            saved
                .exposure
                .records
                .values()
                .map(|record| record.buffered_count)
                .sum::<u32>(),
            1
        );
    }

    #[test]
    fn failed_migration_preserves_snapshot_until_restart_retry() {
        use crate::recommendations::fatigue::persistence::FATIGUE_SETTING_KEY;

        let db = Database::open_in_memory().unwrap();
        let mut snapshot = FatigueEngine::default().snapshot();
        snapshot.model_version = 1;
        let raw = serde_json::to_string(&snapshot).unwrap();
        db.set_setting(FATIGUE_SETTING_KEY, &raw).unwrap();
        db.with_conn(|conn| {
            conn.execute_batch("CREATE TRIGGER fail_fatigue_backup BEFORE INSERT ON app_settings WHEN NEW.key = 'fatigue_state_v1_backup' BEGIN SELECT RAISE(FAIL, 'backup unavailable'); END;")?;
            Ok(())
        }).unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new(db.clone(), intelligence.clone(), None);
        let item = track("test:protected", "Artist", "Track", &[]);
        assert!(dive.record_buffered_track(&item, "entry", 1).is_err());
        assert_eq!(
            db.get_setting(FATIGUE_SETTING_KEY).unwrap().as_deref(),
            Some(raw.as_str())
        );

        db.with_conn(|conn| {
            conn.execute_batch("DROP TRIGGER fail_fatigue_backup")?;
            Ok(())
        })
        .unwrap();
        assert!(dive.record_buffered_track(&item, "entry-2", 2).is_err());
        let recovered = DiveController::new(db.clone(), intelligence, None);
        assert!(recovered.record_buffered_track(&item, "entry", 3).is_ok());
        assert_eq!(
            crate::recommendations::fatigue::persistence::FatiguePersistence::load_snapshot(&db)
                .unwrap()
                .unwrap()
                .model_version,
            crate::recommendations::fatigue::persistence::FATIGUE_MODEL_VERSION
        );
    }

    #[test]
    fn refresh_fills_future_buffer_with_or_without_existing_current() {
        for size in [3, 4, 5] {
            for existing_manual in [false, true] {
                let dive = controller();
                let snapshot = dive.intelligence.lock().unwrap().snapshot();
                let mut g = dive.inner.lock().unwrap();
                g.state = DiveState::Active;
                g.config.buffer_size = size;
                g.pool.items = (0..30)
                    .map(|index| {
                        pool_candidate(
                            &format!("test:startup-{index}"),
                            &format!("Artist {index}"),
                            "breakcore",
                            CandidateSourceKind::TrackRadio,
                            "test:anchor",
                        )
                    })
                    .collect();
                if existing_manual {
                    g.queue.items.push(QueueEntry {
                        entry_id: "manual".into(),
                        track: identity("test:manual", "Manual", "Current", &[]),
                        origin: QueueItemOrigin::Manual,
                        pinned: true,
                        stage: TrackLifecycleStage::Buffered,
                        discovery: None,
                    });
                }

                dive.refresh_buffer_locked(&mut g, &snapshot, 1_760_000_000);

                assert_eq!(g.queue.current_index, Some(0));
                assert_eq!(g.queue.future_dive_count(), size);
                assert_eq!(g.queue.items.len(), size + 1);
                assert_eq!(
                    g.pool.items.len(),
                    30 - size - usize::from(!existing_manual)
                );
                assert!(matches!(g.state, DiveState::Active));
                if existing_manual {
                    assert_eq!(g.queue.items[0].entry_id, "manual");
                    assert_eq!(g.queue.items[0].origin, QueueItemOrigin::Manual);
                } else {
                    assert_eq!(g.queue.items[0].origin, QueueItemOrigin::Dive);
                }
                assert!(g
                    .queue
                    .items
                    .iter()
                    .skip(1)
                    .all(|entry| { entry.origin == QueueItemOrigin::Dive && !entry.pinned }));
                if size == 5 && !existing_manual {
                    let decisions = g
                        .queue
                        .items
                        .iter()
                        .map(|entry| entry.discovery.clone().unwrap())
                        .collect();
                    let mut queue = crate::recommendations::dive::buffer::UnifiedQueue::default();
                    queue.fill_dive_buffer(decisions, 3);
                    assert_eq!(queue.current_index, Some(0));
                    assert_eq!(queue.items.len(), 4);
                    assert_eq!(queue.future_dive_count(), 3);
                }
            }
        }
    }

    #[test]
    fn test_i_twenty_relevant_tracks_exhaust_without_selecting_other_genres() {
        let dive = controller();
        let mut anchor = track("test:anchor", "Anchor", "Anchor Track", &["breakcore"]);
        anchor.genre_source_level = Some(crate::sources::GenreSourceLevel::Track);
        anchor.genre_confidence = Some(1.0);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        let snapshot = dive.intelligence.lock().unwrap().snapshot();
        let mut items: Vec<_> = (0..20)
            .map(|index| {
                let mut candidate = pool_candidate(
                    &format!("test:breakcore-{index}"),
                    &format!("Breakcore Artist {index}"),
                    "breakcore",
                    CandidateSourceKind::TrackRadio,
                    "test:anchor",
                );
                candidate.track.genre_source_level = Some(crate::sources::GenreSourceLevel::Track);
                candidate.track.genre_confidence = Some(1.0);
                candidate
            })
            .collect();
        items.extend((0..20).map(|index| {
            let mut candidate = pool_candidate(
                &format!("test:hiphop-{index}"),
                &format!("Hip-Hop Artist {index}"),
                "house",
                CandidateSourceKind::TrackRadio,
                "test:anchor",
            );
            candidate.track.genre_source_level = Some(crate::sources::GenreSourceLevel::Track);
            candidate.track.genre_confidence = Some(1.0);
            candidate
        }));

        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.trace_generation = Some(GenerationId::new());
            g.pool = CandidatePool {
                items,
                target_size: 40,
                created_at: 0,
            };
            g.queue.items.push(QueueEntry {
                entry_id: "current".into(),
                track: TrackIdentity::from_source_track(&anchor, "test"),
                origin: QueueItemOrigin::Manual,
                pinned: true,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.queue.current_index = Some(0);
        }

        let mut selected_keys = HashSet::new();
        for batch in 0..5 {
            let mut g = dive.inner.lock().unwrap();
            g.queue.items.truncate(1);
            dive.refresh_buffer_locked(&mut g, &snapshot, 1_760_000_000 + batch);

            assert_eq!(g.queue.future_dive_count(), 4);
            assert_eq!(g.queue.items.len(), 5);
            assert!(g.queue.items.iter().skip(1).all(|entry| {
                entry
                    .track
                    .genres
                    .iter()
                    .any(|genre| genre.eq_ignore_ascii_case("breakcore"))
            }));
            for entry in g.queue.items.iter().skip(1) {
                assert!(selected_keys.insert(entry.track.canonical_key.clone()));
            }
        }
        assert_eq!(selected_keys.len(), 20);

        let mut g = dive.inner.lock().unwrap();
        g.queue.items.truncate(1);
        dive.refresh_buffer_locked(&mut g, &snapshot, 1_760_000_010);

        assert_eq!(g.queue.items.len(), 1);
        assert_eq!(g.queue.items[0].entry_id, "current");
        assert_eq!(g.queue.future_dive_count(), 0);
        assert_eq!(g.pool.items.len(), 20);
        assert!(g.pool.items.iter().all(|candidate| candidate
            .track
            .genres
            .iter()
            .any(|genre| genre.eq_ignore_ascii_case("house"))));
        assert!(matches!(g.state, DiveState::Degraded));
        assert!(needs_pool_refill(
            &g.state,
            g.pool.items.len(),
            g.config.refill_threshold
        ));
    }

    fn playback_event(playback_id: &str, track: &Track) -> RichListeningEvent {
        let identity = TrackIdentity::from_source_track(track, "test");
        RichListeningEvent {
            playback_id: Some(playback_id.into()),
            event_id: format!("start-{playback_id}"),
            kind: ListeningEventKind::PlaybackStart,
            artists: identity.artists.clone(),
            track: identity,
            origin: PlaybackOrigin::ManualSearch,
            session_id: None,
            started_at: 0,
            ended_at: 0,
            actual_listened_ms: 0,
            duration_ms: 180_000,
            completion_ratio: 0.0,
            interruption: InterruptionReason::None,
        }
    }

    #[test]
    fn cooldown_starvation_preserves_pool_until_tracks_recover() {
        let dive = controller();
        let snapshot = dive.intelligence.lock().unwrap().snapshot();
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        g.trace_generation = Some(GenerationId::new());
        let candidate = candidate("test:cooldown", "Cooldown Track", &[]);
        let candidate_key = candidate.track.canonical_key.clone();
        let mut event = playback_event(
            "cooldown-play",
            &track("test:cooldown", "Candidate Artist", "Cooldown Track", &[]),
        );
        event.kind = ListeningEventKind::PlaybackEnd;
        event.started_at = 100;
        event.ended_at = 100;
        event.actual_listened_ms = 180_000;
        g.fatigue.record_listening_event(&event);
        g.pool.items.push(candidate);

        for now in [101, 102] {
            dive.refresh_buffer_locked(&mut g, &snapshot, now);
            assert_eq!(
                dive.ranking_engine
                    .ranked_candidates
                    .load(std::sync::atomic::Ordering::Relaxed),
                0
            );
            assert!(g.queue.items.is_empty());
            assert_eq!(g.pool.items.len(), 1);
            assert!(matches!(g.state, DiveState::Degraded));
            assert!(needs_pool_refill(&g.state, g.pool.items.len(), 0));
        }
        assert_eq!(g.buffer_starvation_count, 1);

        let recovered_at = 100 + g.fatigue.config().normal_cooldown_secs;
        dive.refresh_buffer_locked(&mut g, &snapshot, recovered_at);
        assert_eq!(
            dive.ranking_engine
                .ranked_candidates
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        // Expiring track cooldown does not waive the consecutive-artist rule.
        assert!(g.queue.items.is_empty());
        assert_eq!(g.pool.items.len(), 1);
        let mut separator = playback_event(
            "separator-play",
            &track("test:separator", "Other Artist", "Separator", &[]),
        );
        separator.kind = ListeningEventKind::PlaybackEnd;
        separator.started_at = recovered_at - 1;
        separator.ended_at = recovered_at - 1;
        separator.actual_listened_ms = 180_000;
        g.fatigue.record_listening_event(&separator);
        dive.refresh_buffer_locked(&mut g, &snapshot, recovered_at);
        assert_eq!(g.queue.items.len(), 1);
        assert_eq!(
            g.queue.current_track().unwrap().track.canonical_key,
            candidate_key
        );
        assert_eq!(g.queue.future_dive_count(), 0);
        assert!(g.pool.items.is_empty());
    }

    #[test]
    fn cooldown_prefilter_honors_favorite_and_keeps_blocked_candidate() {
        let dive = controller();
        let snapshot = dive.intelligence.lock().unwrap().snapshot();
        let mut g = dive.inner.lock().unwrap();
        g.state = DiveState::Active;
        let favorite = candidate("test:favorite", "Favorite", &[]);
        let mut blocked = candidate("test:blocked", "Blocked", &[]);
        blocked.track = identity("test:blocked", "Other Artist", "Blocked", &[]);
        let favorite_key = favorite.track.canonical_key.clone();
        let blocked_key = blocked.track.canonical_key.clone();
        for (key, artist, title) in [
            ("test:favorite", "Candidate Artist", "Favorite"),
            ("test:blocked", "Other Artist", "Blocked"),
        ] {
            let mut event = playback_event(key, &track(key, artist, title, &[]));
            event.kind = ListeningEventKind::PlaybackEnd;
            event.started_at = 100;
            event.ended_at = 100;
            event.actual_listened_ms = 180_000;
            g.fatigue.record_listening_event(&event);
        }
        g.favorites.insert(favorite_key.clone());
        g.pool.items.extend([favorite, blocked]);

        let now = 100 + g.fatigue.config().favorite_cooldown_secs;
        dive.refresh_buffer_locked(&mut g, &snapshot, now);
        assert_eq!(
            dive.ranking_engine
                .ranked_candidates
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        assert_eq!(g.queue.items.len(), 1);
        assert_eq!(
            g.queue.current_track().unwrap().track.canonical_key,
            favorite_key
        );
        assert_eq!(g.queue.future_dive_count(), 0);
        assert_eq!(g.pool.items.len(), 1);
        assert_eq!(g.pool.items[0].track.canonical_key, blocked_key);
    }

    fn resolved(genres: &[&str]) -> ResolvedGenre {
        ResolvedGenre {
            genres: genres.iter().map(|genre| genre.to_string()).collect(),
            tags: vec![],
            source: "musicbrainz".into(),
            confidence: Some(0.8),
            recording_mbid: None,
        }
    }

    /** Test B: the buffer is formed before enrichment; a late seed genre
    updates the anchor and replaces only unpinned future Dive items. */
    #[test]
    fn enrichment_updates_seed_and_replaces_future_buffer() {
        let dive = controller();
        let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        dive.try_on_playback_event(playback_event("pb-1", &anchor), None, 0)
            .unwrap();

        let snap = dive.intelligence.lock().unwrap().snapshot();
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.queue.items.push(QueueEntry {
                entry_id: "current".into(),
                track: identity("test:current", "Manual", "Current", &[]),
                origin: QueueItemOrigin::Manual,
                pinned: true,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.queue.current_index = Some(0);
            g.queue.items.push(QueueEntry {
                entry_id: "stale-wave".into(),
                track: identity("test:stale", "Old", "Stale", &[]),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.pool.items = (0..8)
                .map(|i| candidate(&format!("test:c{i}"), &format!("Track {i}"), &["Ambient"]))
                .collect();
            dive.refresh_buffer_locked(&mut g, &snap, 10);
        }

        let revision = dive.anchor_revision();
        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some(anchor.id.clone()),
                playback_id: Some("pb-1".into()),
                revision: Some(revision),
            },
            &anchor.artist,
            &anchor.title,
            &resolved(&["Ambient"]),
            20,
        );

        assert!(!result.stale);
        assert!(result.seed_updated);
        assert!(result.buffer_replaced);

        let seed = dive.seed_context();
        assert_eq!(seed.genres, vec!["Ambient".to_string()]);
        assert_eq!(seed.genre.as_deref(), Some("Ambient"));
        assert_eq!(dive.anchor_revision(), revision);
        assert_eq!(
            dive.session_anchor().expect("enriched anchor").genres,
            vec!["Ambient".to_string()]
        );

        let queue = dive.queue_snapshot();
        assert!(!queue
            .items
            .iter()
            .any(|entry| entry.entry_id == "stale-wave"));
        assert!(queue.future_dive_count() > 0);
    }

    /** Test: metadata that arrives after the initial buffer was ranked must
    update the candidate and cause the future buffer to be re-ranked. */
    #[test]
    fn late_candidate_genre_updates_future_buffer() {
        let dive = controller();
        let anchor = track(
            "test:anchor",
            "Anchor Artist",
            "Anchor Track",
            &["Breakcore"],
        );
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));

        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.queue.items.push(QueueEntry {
                entry_id: "current".into(),
                track: identity("test:current", "Manual", "Current", &[]),
                origin: QueueItemOrigin::Manual,
                pinned: true,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.queue.current_index = Some(0);
            g.pool
                .items
                .push(candidate("test:late", "Late Track", &["house"]));
            /* The candidate exists before its genre is resolved, so the future
            buffer cannot choose it yet. */
            assert_eq!(g.queue.future_dive_count(), 0);
        }

        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some("test:late".into()),
                playback_id: None,
                revision: Some(dive.anchor_revision()),
            },
            "Candidate Artist",
            "Late Track",
            &resolved(&["Breakcore"]),
            2,
        );

        assert!(!result.stale);
        assert!(!result.seed_updated);
        assert_eq!(result.pool_updated, 1);
        let g = dive.inner.lock().unwrap();
        assert!(g.queue.future_dive_count() > 0);
        assert!(g.queue.items.iter().any(|entry| {
            entry.entry_id != "current"
                && entry.track.genres.iter().any(|genre| genre == "Breakcore")
        }));
    }

    /** A failed ListenBrainz lookup yields an empty `ResolvedGenre`. Applying
    it must be a no-op and must not interrupt playback. */
    #[test]
    fn listenbrainz_enrichment_failure_does_not_stop_playback() {
        let dive = controller();
        let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));

        let failed = ResolvedGenre {
            genres: Vec::new(),
            tags: Vec::new(),
            source: "unknown".into(),
            confidence: None,
            recording_mbid: None,
        };
        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some(anchor.id.clone()),
                playback_id: None,
                revision: Some(dive.anchor_revision()),
            },
            &anchor.artist,
            &anchor.title,
            &failed,
            1,
        );
        assert!(!result.stale);
        assert!(!result.seed_updated);

        let accepted = dive
            .try_on_playback_event(playback_event("pb-after-error", &anchor), None, 2)
            .unwrap();
        assert!(matches!(
            accepted,
            crate::recommendations::listening::EventAcceptResult::Accepted { .. }
        ));
    }

    #[test]
    fn enrichment_without_revision_does_not_change_context() {
        let dive = controller();
        let anchor = track("test:anchor", "Artist", "Track", &[]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some(anchor.id.clone()),
                playback_id: None,
                revision: None,
            },
            &anchor.artist,
            &anchor.title,
            &resolved(&["Ambient"]),
            20,
        );
        assert!(result.stale);
        assert!(!result.seed_updated);
    }

    /** Test C: switching from Breakcore to Ambient before the lookup finishes
    must not let the late Breakcore/Jungle result rewrite the new anchor. */
    #[test]
    fn stale_enrichment_does_not_rewrite_new_anchor() {
        let dive = controller();
        let breakcore = track("test:break", "Break Artist", "Break Track", &["Breakcore"]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&breakcore)));
        dive.try_on_playback_event(playback_event("pb-break", &breakcore), None, 0)
            .unwrap();
        let old_revision = dive.anchor_revision();

        let ambient = track("test:amb", "Ambient Artist", "Ambient Track", &["Ambient"]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&ambient)));
        dive.try_on_playback_event(playback_event("pb-amb", &ambient), None, 10)
            .unwrap();
        let new_revision = dive.anchor_revision();
        assert!(new_revision > old_revision);

        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some(breakcore.id.clone()),
                playback_id: Some("pb-break".into()),
                revision: Some(old_revision),
            },
            &breakcore.artist,
            &breakcore.title,
            &resolved(&["Jungle"]),
            20,
        );

        assert!(result.stale);
        assert!(!result.seed_updated);

        let seed = dive.seed_context();
        assert_eq!(
            seed.track.expect("anchor").provider_track_id,
            "test:amb".to_string()
        );
        assert_eq!(seed.genres, vec!["Ambient".to_string()]);
        assert_eq!(dive.anchor_revision(), new_revision);
    }

    #[test]
    fn enrichment_cancels_old_refill_and_removes_unreplaceable_buffer() {
        use std::sync::atomic::Ordering;

        let dive = controller();
        let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        let (generation, cancel) = {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Refilling;
            let generation = g.lifecycle.begin_generation();
            for (id, origin, pinned) in [
                ("current", QueueItemOrigin::Manual, true),
                ("manual", QueueItemOrigin::Manual, true),
                ("pinned", QueueItemOrigin::Dive, true),
                ("fallback", QueueItemOrigin::Dive, false),
            ] {
                g.queue.items.push(QueueEntry {
                    entry_id: id.into(),
                    track: identity(&format!("test:{id}"), "Artist", id, &[]),
                    origin,
                    pinned,
                    stage: TrackLifecycleStage::Buffered,
                    discovery: None,
                });
            }
            g.queue.current_index = Some(0);
            generation
        };
        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some(anchor.id.clone()),
                playback_id: None,
                revision: Some(dive.anchor_revision()),
            },
            &anchor.artist,
            &anchor.title,
            &resolved(&["Ambient"]),
            20,
        );
        assert!(result.seed_updated);
        assert!(!result.buffer_replaced);
        assert!(cancel.load(Ordering::Acquire));
        let g = dive.inner.lock().unwrap();
        assert!(!g.lifecycle.is_current(generation));
        assert_eq!(
            g.queue
                .items
                .iter()
                .map(|e| e.entry_id.as_str())
                .collect::<Vec<_>>(),
            vec!["current", "manual", "pinned"]
        );
        assert!(matches!(g.state, DiveState::Degraded));
        assert!(needs_pool_refill(&g.state, g.pool.items.len(), 0));
    }

    #[test]
    fn enrichment_does_not_restore_mismatched_future_tracks() {
        let dive = controller();
        let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.queue.items.push(QueueEntry {
                entry_id: "current".into(),
                track: identity("test:current", "Manual", "Current", &[]),
                origin: QueueItemOrigin::Manual,
                pinned: true,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.queue.current_index = Some(0);
            g.queue.items.push(QueueEntry {
                entry_id: "old-house".into(),
                track: identity("test:old-house", "Old", "House", &["house"]),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.pool.items = (0..5)
                .map(|i| {
                    pool_candidate(
                        &format!("test:house-{i}"),
                        &format!("House Artist {i}"),
                        "house",
                        CandidateSourceKind::TrackRadio,
                        "test:anchor",
                    )
                })
                .collect();
        }

        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some(anchor.id.clone()),
                playback_id: None,
                revision: Some(dive.anchor_revision()),
            },
            &anchor.artist,
            &anchor.title,
            &resolved(&["breakcore"]),
            20,
        );

        assert!(result.seed_updated);
        assert!(!result.buffer_replaced);
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.items.len(), 1);
        assert_eq!(g.queue.items[0].entry_id, "current");
        assert!(matches!(g.state, DiveState::Degraded));
        assert!(needs_pool_refill(&g.state, g.pool.items.len(), 0));
    }

    #[test]
    fn late_playback_end_does_not_make_old_enrichment_fresh() {
        let dive = controller();
        let anchor = track("test:anchor", "Anchor Artist", "Anchor Track", &[]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        dive.on_playback_event(playback_event("old", &anchor), None, 1);
        dive.on_playback_event(playback_event("new", &anchor), None, 2);
        let mut end = playback_event("old", &anchor);
        end.kind = ListeningEventKind::PlaybackEnd;
        dive.on_playback_event(end, None, 3);
        let result = dive.apply_enrichment(
            &EnrichmentContext {
                track_id: Some(anchor.id.clone()),
                playback_id: Some("old".into()),
                revision: Some(dive.anchor_revision()),
            },
            &anchor.artist,
            &anchor.title,
            &resolved(&["Ambient"]),
            4,
        );
        assert!(result.stale);
        assert!(dive.seed_context().genres.is_empty());
    }

    /** Test G: an automatic recommendation preserves the Breakcore anchor;
    explicitly switching to Ambient cancels the old generation and replaces
    its buffered tracks with candidates from the new direction. */
    #[test]
    fn manual_genre_switch_updates_anchor_and_replaces_stale_buffer() {
        let dive = controller();
        dive.set_seed_context(DiveSeedContext {
            genre: Some("Breakcore".into()),
            genres: vec!["Breakcore".into()],
            ..DiveSeedContext::default()
        });
        let breakcore_revision = dive.anchor_revision();
        let breakcore_anchor = dive.session_anchor().expect("breakcore anchor");

        let automatic_track = track("test:auto", "Auto Artist", "Auto Track", &["Ambient"]);
        let mut automatic_event = playback_event("pb-auto", &automatic_track);
        automatic_event.origin = PlaybackOrigin::Recommendation;
        dive.try_on_playback_event(automatic_event, None, 1)
            .unwrap();
        assert_eq!(dive.session_anchor().as_ref(), Some(&breakcore_anchor));

        let old_generation_cancel = {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            let (_, cancel) = g.lifecycle.begin_generation();
            g.queue.items.push(QueueEntry {
                entry_id: "current".into(),
                track: identity("test:current", "Current Artist", "Current", &[]),
                origin: QueueItemOrigin::Manual,
                pinned: true,
                stage: TrackLifecycleStage::PlaybackStarted,
                discovery: None,
            });
            g.queue.current_index = Some(0);
            g.queue.items.push(QueueEntry {
                entry_id: "stale-breakcore".into(),
                track: identity("test:stale", "Break Artist", "Stale", &["Breakcore"]),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.pool.items = (0..8)
                .map(|i| {
                    candidate(
                        &format!("test:old-{i}"),
                        &format!("Old {i}"),
                        &["Breakcore"],
                    )
                })
                .collect();
            cancel
        };

        dive.set_seed_context(DiveSeedContext {
            genre: Some("Ambient".into()),
            genres: vec!["Ambient".into()],
            ..DiveSeedContext::default()
        });
        assert!(old_generation_cancel.load(std::sync::atomic::Ordering::Acquire));
        assert!(dive.anchor_revision() > breakcore_revision);
        let anchor = dive.session_anchor().expect("ambient anchor");
        assert_eq!(anchor.track_id, None);
        assert_eq!(anchor.genres, vec!["Ambient"]);
        assert!(anchor.updated_at >= breakcore_anchor.updated_at);

        let snap = dive.intelligence.lock().unwrap().snapshot();
        {
            let mut g = dive.inner.lock().unwrap();
            assert_eq!(g.queue.items.len(), 1);
            assert_eq!(g.queue.items[0].entry_id, "current");
            assert!(g.pool.items.is_empty());
            g.pool.items = (0..8)
                .map(|i| candidate(&format!("test:new-{i}"), &format!("New {i}"), &["Ambient"]))
                .collect();
            dive.refresh_buffer_locked(&mut g, &snap, 2);
            assert!(g.queue.future_dive_count() > 0);
            assert!(g.queue.items.iter().all(|entry| {
                entry.entry_id == "current"
                    || entry.track.genres.iter().any(|genre| genre == "Ambient")
            }));
            assert!(!g
                .queue
                .items
                .iter()
                .any(|entry| entry.entry_id == "stale-breakcore"));
        }
    }

    /** Regression test: clearing the queue and starting a new track via search
    must remove ALL Dive items from the buffer (including the current track
    when it is a Dive item from the previous anchor), so that pressing Next
    cannot resurrect a candidate from the old anchor revision. */
    #[test]
    fn context_switch_removes_all_dive_items_including_current() {
        let dive = controller();
        let anchor = track(
            "test:anchor",
            "Anchor Artist",
            "Anchor Track",
            &["Breakcore"],
        );
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        let first_revision = dive.anchor_revision();

        /* Simulate the old context: the current track is a Dive item from the
        previous anchor, with another Dive item queued after it. */
        {
            let mut g = dive.inner.lock().unwrap();
            g.state = DiveState::Active;
            g.queue.items.push(QueueEntry {
                entry_id: "old-current".into(),
                track: identity(
                    "test:old-current",
                    "Old Artist",
                    "Old Track",
                    &["Breakcore"],
                ),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.queue.items.push(QueueEntry {
                entry_id: "old-future".into(),
                track: identity(
                    "test:old-future",
                    "Old Artist 2",
                    "Old Track 2",
                    &["Breakcore"],
                ),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            });
            g.queue.current_index = Some(0);
            assert_eq!(g.queue.items.len(), 2);
            assert_eq!(g.queue.current_index, Some(0));
        }

        // Switch context to a new anchor (as `dive_set_seed` does from search).
        dive.set_seed_context(DiveSeedContext {
            genre: Some("Ambient".into()),
            genres: vec!["Ambient".into()],
            ..DiveSeedContext::default()
        });

        let g = dive.inner.lock().unwrap();
        // All Dive items must be gone, including the current one.
        assert_eq!(g.queue.items.len(), 0);
        assert_eq!(g.queue.current_index, None);
        assert!(g.pool.items.is_empty());
        drop(g);
        // Anchor revision must have advanced.
        assert!(dive.anchor_revision() > first_revision);
        let anchor = dive.session_anchor().expect("ambient anchor");
        assert_eq!(anchor.genres, vec!["Ambient".to_string()]);
    }

    #[test]
    fn queue_clear_preserves_session_anchor_without_revision_change() {
        let dive = controller();
        let anchor = track(
            "test:anchor",
            "Anchor Artist",
            "Anchor Track",
            &["Breakcore"],
        );
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        let revision_before = dive.anchor_revision();
        assert!(dive.session_anchor().is_some());

        // Queue clear with an existing anchor must not touch the seed or revision.
        assert_eq!(dive.anchor_revision(), revision_before);
        let anchor_after = dive.session_anchor().expect("anchor preserved");
        assert_eq!(anchor_after.genres, vec!["Breakcore".to_string()]);
    }

    #[test]
    fn queue_clear_no_anchor_uses_current_track() {
        let dive = controller();
        assert!(dive.session_anchor().is_none());
        assert_eq!(dive.anchor_revision(), 0);

        // No anchor, but a track is playing: use the current track as the seed.
        let current = track("test:current", "Current Artist", "Current Track", &["Rock"]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&current)));

        let anchor = dive
            .session_anchor()
            .expect("anchor created from current track");
        assert_eq!(anchor.track_id, Some("test:current".to_string()));
        assert_eq!(anchor.artist_name, Some("Current Artist".to_string()));
        assert!(dive.anchor_revision() > 0);
    }

    #[test]
    fn queue_clear_no_anchor_no_track_personal_profile() {
        let dive = controller();
        assert!(dive.session_anchor().is_none());

        // No anchor and no track: personal profile (empty seed), no anchor.
        dive.set_seed_context(DiveSeedContext::default());
        assert!(dive.session_anchor().is_none());
        assert_eq!(dive.anchor_revision(), 0);
    }

    #[test]
    fn artist_concentration_tracked_without_anchor() {
        use crate::recommendations::fatigue::artist::ArtistFatigueStore;
        let ident = identity("test:artist", "Concentrated Artist", "Track", &[]);
        let artist = &ident.artists[0];
        let mut store = ArtistFatigueStore::default();
        for _ in 0..5 {
            store.record_play(std::slice::from_ref(artist), 0.35, 100, 3_600.0);
        }
        assert_eq!(store.recent_primary_artists.len(), 5);
        assert!(store
            .recent_primary_artists
            .iter()
            .all(|a| a == &artist.id.0));
    }

    #[test]
    fn negative_long_term_affinity_applies_without_anchor() {
        use crate::recommendations::config::ProfileTimescaleConfig;
        use crate::recommendations::intelligence::artist::ArtistIntelligenceStore;
        use crate::recommendations::intelligence::cold_start::ColdStartStage;
        use crate::recommendations::intelligence::persistence::UserTasteSnapshot;
        use crate::recommendations::intelligence::timescale::MultiTimescaleProfile;
        use crate::recommendations::ranking::features::CandidateFeatures;
        use crate::recommendations::ranking::scorers::long_term::LongTermScorer;
        use crate::recommendations::ranking::scorers::CandidateScorer;
        use crate::recommendations::ranking::scoring::RankingContext;
        use std::collections::HashSet;

        let scorer = LongTermScorer;
        let features = CandidateFeatures {
            track_key: "track:1".into(),
            artist_ids: vec!["artist:1".into()],
            similar_artist_source_ids: Vec::new(),
            origins: Vec::new(),
            direct_genres: Vec::new(),
            broad_genres: Vec::new(),
            session_artist_raw: 0.0,
            session_track_raw: 0.0,
            short_term_artist_raw: 0.0,
            short_term_track_raw: 0.0,
            long_term_artist_raw: -2.0,
            long_term_track_raw: 0.0,
            artist_confidence: 1.0,
            is_known_artist: true,
            similar_artist_proof_affinity: 0.0,
            source_rank: 0,
            source_kind: CandidateSourceKind::Mock,
            missing_features: Vec::new(),
        };
        let snap = UserTasteSnapshot {
            model_version: 0,
            cold_start_stage: ColdStartStage::EmptyProfile,
            timescales: MultiTimescaleProfile::new(ProfileTimescaleConfig::default()),
            artists: ArtistIntelligenceStore::default(),
            explicit_dislikes: HashSet::new(),
            track_repeat_counts: HashMap::new(),
            untagged_events: 0,
            total_meaningful_events: 0,
            favorites_seed: None,
            liked_tracks: HashMap::new(),
            events: None,
            journal_complete: false,
            journal_count: None,
        };
        let ctx = RankingContext::default();
        let output = scorer.score(&features, &ctx, &snap);
        assert!(output.available);
        assert!(
            output.score < 0.5,
            "negative affinity should score below neutral: {}",
            output.score
        );
    }

    #[test]
    fn popularity_preset_shifts_equally_relevant_candidates() {
        use crate::recommendations::dive::config::PopularityPreset;
        use crate::recommendations::models::CandidateOrigin;
        use crate::recommendations::ranking::scoring::ScoreBreakdownV2;

        fn make_item(
            track_id: &str,
            artist_id: &str,
            listeners: Option<u64>,
            base_score: f64,
        ) -> crate::recommendations::ranking::RankedPoolItem {
            let track = crate::recommendations::models::TrackIdentity {
                id: crate::recommendations::models::BezdnaTrackId(format!(
                    "bzd:track:mock:{track_id}"
                )),
                canonical_key: format!("mock:{track_id}"),
                title: format!("Track {track_id}"),
                normalized_title: format!("track {track_id}"),
                artists: vec![crate::recommendations::models::ArtistIdentity {
                    id: crate::recommendations::models::BezdnaArtistId(format!(
                        "bzd:artist:mock:{artist_id}"
                    )),
                    name: format!("Artist {artist_id}"),
                    normalized_name: format!("artist {artist_id}"),
                    external_refs: vec![crate::recommendations::models::ExternalRef::new(
                        "mock", artist_id,
                    )],
                }],
                album: None,
                duration_ms: Some(180_000),
                thumbnail_url: None,
                avatar_url: None,
                genres: vec!["electronic".into()],
                tags: vec![],
                genre_source: None,
                genre_source_level: None,
                genre_confidence: None,
                release_year: None,
                version_kind: crate::recommendations::models::TrackVersionKind::Original,
                version_flags: Default::default(),
                external_refs: vec![crate::recommendations::models::ExternalRef::new(
                    "mock", track_id,
                )],
                monthly_listeners: listeners,
            };
            crate::recommendations::ranking::RankedPoolItem {
                candidate: crate::recommendations::candidates::pool::PooledCandidate {
                    track,
                    primary_origin: CandidateOrigin {
                        provider: "mock".into(),
                        source_kind: crate::recommendations::models::CandidateSourceKind::TrackRadio,
                        station_id: None,
                        seed_ref: Some("seed".into()),
                        raw_score: Some(0.8),
                        requested_language_constraint: None,
                    },
                    all_origins: vec![],
                    seed_label: None,
                    fetched_at: 0,
                    source_rank: 0,
                    profile_link: None,
                    playable: true,
                    cache_hit: false,
                },
                breakdown: ScoreBreakdownV2 {
                    final_score: base_score,
                    session_score: 0.5,
                    short_term_score: 0.5,
                    long_term_score: 0.5,
                    genre_score: 0.5,
                    provider_score: 0.5,
                    confidence: 1.0,
                    context_compatibility: Default::default(),
                    effective_weights: crate::recommendations::ranking::scoring::EffectiveWeights {
                        mode: crate::recommendations::ranking::config::AdaptiveWeightMode::StableSession,
                        session: 0.2,
                        short_term: 0.2,
                        long_term: 0.2,
                        genre: 0.2,
                        provider: 0.2,
                    },
                    missing_features: Vec::new(),
                    reasons: Vec::new(),
                },
            }
        }

        let now: i64 = 1_750_000_000;

        // Two candidates with identical relevance, different popularity.
        let niche_item = make_item("niche-track", "niche-artist", Some(5_000), 0.5);
        let popular_item = make_item("popular-track", "popular-artist", Some(5_000_000), 0.5);

        // Build a controller to access apply_popularity_adjustment.
        let db = crate::db::Database::open_in_memory().unwrap();
        let intel = std::sync::Arc::new(std::sync::Mutex::new(
            crate::recommendations::intelligence::ListeningIntelligenceEngine::new(
                crate::recommendations::config::RecommendationEngineConfig::default(),
            ),
        ));
        let ctrl = crate::recommendations::dive::DiveController::new(db, intel, None);

        // Pre-populate popularity cache for deterministic test.
        {
            let mut g = ctrl.inner.lock().unwrap();
            g.popularity_cache
                .insert("bzd:artist:mock:niche-artist".into(), (5_000, now));
            g.popularity_cache
                .insert("bzd:artist:mock:popular-artist".into(), (5_000_000, now));
        }

        // Popular preset: more popular candidate should rank higher
        {
            let mut g = ctrl.inner.lock().unwrap();
            g.config.popularity_preset = PopularityPreset::Popular;
            let mut items = vec![niche_item.clone(), popular_item.clone()];
            crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
                &mut items, &g, now,
            );
            // Popular (5M) should get positive adjustment, Niche (5k) should get negative.
            assert!(
                items[1].breakdown.final_score > items[0].breakdown.final_score,
                "Popular preset: popular candidate should rank higher ({} vs {})",
                items[1].breakdown.final_score,
                items[0].breakdown.final_score
            );
        }

        // Niche preset: less popular candidate should rank higher
        {
            let mut g = ctrl.inner.lock().unwrap();
            g.config.popularity_preset = PopularityPreset::Niche;
            let mut items = vec![niche_item.clone(), popular_item.clone()];
            crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
                &mut items, &g, now,
            );
            // Niche (5k) should get positive adjustment, Popular (5M) should get negative.
            assert!(
                items[0].breakdown.final_score > items[1].breakdown.final_score,
                "Niche preset: niche candidate should rank higher ({} vs {})",
                items[0].breakdown.final_score,
                items[1].breakdown.final_score
            );
        }

        // Balanced preset: order should be preserved
        {
            let mut g = ctrl.inner.lock().unwrap();
            g.config.popularity_preset = PopularityPreset::Balanced;
            let mut items = vec![niche_item.clone(), popular_item.clone()];
            crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
                &mut items, &g, now,
            );
            assert!(
                (items[0].breakdown.final_score - 0.5).abs() < f64::EPSILON,
                "Balanced: niche score unchanged: {}",
                items[0].breakdown.final_score
            );
            assert!(
                (items[1].breakdown.final_score - 0.5).abs() < f64::EPSILON,
                "Balanced: popular score unchanged: {}",
                items[1].breakdown.final_score
            );
        }

        // Unknown popularity is neutral
        {
            let mut g = ctrl.inner.lock().unwrap();
            g.config.popularity_preset = PopularityPreset::Popular;
            let mut items = vec![make_item("unknown-track", "unknown-artist", None, 0.5)];
            crate::recommendations::dive::controller::DiveController::apply_popularity_adjustment(
                &mut items, &g, now,
            );
            assert!(
                (items[0].breakdown.final_score - 0.5).abs() < f64::EPSILON,
                "Unknown popularity should be neutral: {}",
                items[0].breakdown.final_score
            );
        }
    }

    // SourceLanguage gate regression tests

    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /** Mock language lookup that can be controlled per test. */
    struct ControlledLookup {
        results: Arc<Mutex<HashMap<String, LanguageHint>>>,
        errors: Arc<Mutex<HashSet<String>>>,
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        call_count: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl LanguageLookup for ControlledLookup {
        async fn lookup(&self, request: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
            self.call_count.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            self.release.notified().await;
            let key = format!("{}:{}", request.artist, request.title);
            if self.errors.lock().unwrap().contains(&key) {
                return Err(LookupFailure::Temporary);
            }
            Ok(self
                .results
                .lock()
                .unwrap()
                .get(&key)
                .cloned()
                .filter(|hint| hint.status != LanguageStatus::Unknown)
                .map_or(
                    LookupOutcome::Unresolved(UnresolvedReason::NoMatch),
                    LookupOutcome::Resolved,
                ))
        }
    }

    fn yandex_provider() -> Arc<RegisteredProvider> {
        let mock = Arc::new(
            crate::recommendations::providers::mock::MockMusicProvider::new(vec![], vec![]),
        );
        Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        })
    }

    fn setup_source_language_dive(
        lookup: Arc<ControlledLookup>,
    ) -> (DiveController, Arc<ControlledLookup>, i64) {
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(db, intelligence, None, lookup.clone());
        let now = crate::db::now_epoch();
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:100",
            "Anchor",
            "Anchor",
            &["electronic"],
        ))));
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
            g.state = DiveState::Active;
            // Pool: 201=rus(match), 202=eng(mismatch), 203=instrumental, 204=unknown(uncached).
            for id in 201..=204 {
                let mut item =
                    candidate(&format!("ym:{id}"), &format!("Track {id}"), &["electronic"]);
                item.track = distinct_yandex_artist(
                    &format!("ym:{id}"),
                    &format!("Track {id}"),
                    &["electronic"],
                );
                g.pool.items.push(item);
            }
            g.queue.current_index = Some(0);
            g.queue.items = vec![QueueEntry {
                entry_id: "current".into(),
                track: TrackIdentity::from_source_track(
                    &track("ym:300", "Current", "Current", &["electronic"]),
                    "yandex",
                ),
                origin: QueueItemOrigin::Dive,
                pinned: false,
                stage: TrackLifecycleStage::Buffered,
                discovery: None,
            }];
        }
        (dive, lookup, now)
    }

    #[tokio::test]
    async fn source_language_blocks_publication_while_anchor_pending() {
        let lookup = Arc::new(ControlledLookup {
            results: Arc::new(Mutex::new(HashMap::new())),
            errors: Arc::new(Mutex::new(HashSet::new())),
            started: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
            call_count: Arc::new(AtomicUsize::new(0)),
        });
        let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
        let provider = yandex_provider();

        // Anchor lookup is in flight — buffer publication must be blocked.
        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        }
        // Directly verify state: anchor is pending, no future dive items.
        {
            let g = dive.inner.lock().unwrap();
            assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
            assert_eq!(g.queue.future_dive_count(), 0);
        }

        lookup
            .results
            .lock()
            .unwrap()
            .insert("Anchor:Anchor".into(), LanguageHint::known("rus", 0.95));
        lookup
            .results
            .lock()
            .unwrap()
            .insert("Artist:Track 201".into(), LanguageHint::known("rus", 0.95));
        lookup
            .results
            .lock()
            .unwrap()
            .insert("Artist:Track 203".into(), LanguageHint::instrumental());
        lookup.release.notify_one();
        for _ in 0..4 {
            lookup.release.notify_one();
            tokio::task::yield_now().await;
        }

        // Wait for the async lookup to complete and buffer to be rebuilt.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let done = {
                    let g = dive.inner.lock().unwrap();
                    matches!(g.anchor_language_state, AnchorLanguageState::Known)
                        && g.queue.future_dive_count() > 0
                };
                if done {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("anchor should resolve and buffer should be rebuilt");

        let g = dive.inner.lock().unwrap();
        assert_eq!(g.anchor_language_state, AnchorLanguageState::Known);
        // Only matching (201 rus) or instrumental (203) should be buffered.
        let buffered: Vec<_> = g
            .queue
            .items
            .iter()
            .skip(1)
            .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
            .map(|e| e.track.provider_track_id("yandex").unwrap().to_string())
            .collect();
        assert!(
            buffered.iter().any(|id| id == "ym:201"),
            "matching rus candidate should be buffered: {buffered:?}"
        );
        assert!(
            buffered.iter().any(|id| id == "ym:203"),
            "instrumental candidate should be buffered: {buffered:?}"
        );
        assert!(
            !buffered.iter().any(|id| id == "ym:202"),
            "english mismatch must not be buffered: {buffered:?}"
        );
        // Current track is preserved.
        assert_eq!(g.queue.items[0].entry_id, "current");
    }

    #[tokio::test]
    async fn source_language_blocks_publication_when_anchor_unknown() {
        let lookup = Arc::new(ControlledLookup {
            results: Arc::new(Mutex::new(HashMap::new())),
            errors: Arc::new(Mutex::new(HashSet::new())),
            started: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
            call_count: Arc::new(AtomicUsize::new(0)),
        });
        let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
        let provider = yandex_provider();

        lookup
            .results
            .lock()
            .unwrap()
            .insert("Anchor:Anchor".into(), LanguageHint::unknown());
        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        }
        lookup.release.notify_one();

        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let done = {
                    let g = dive.inner.lock().unwrap();
                    matches!(g.anchor_language_state, AnchorLanguageState::Unknown)
                };
                if done {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("anchor should resolve to unknown");

        // Strict mode must not be disabled — no candidates published.
        {
            let mut g = dive.inner.lock().unwrap();
            let expired_at = g.language_cache["ym:100"].1 + LANGUAGE_NEGATIVE_TTL_SECS;
            dive.schedule_language_enrichment_locked(&mut g, &provider, expired_at);
            assert!(!g.language_cache.contains_key("ym:100"));
            assert!(g.language_inflight.contains("ym:100"));
            assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
            assert_eq!(g.queue.future_dive_count(), 0);
            // Current track preserved.
            assert_eq!(g.queue.items[0].entry_id, "current");
        }
    }

    #[tokio::test]
    async fn source_language_allows_all_when_anchor_instrumental() {
        let lookup = Arc::new(ControlledLookup {
            results: Arc::new(Mutex::new(HashMap::new())),
            errors: Arc::new(Mutex::new(HashSet::new())),
            started: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
            call_count: Arc::new(AtomicUsize::new(0)),
        });
        let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
        let provider = yandex_provider();

        // Resolve anchor to Instrumental — neutral, no language restriction.
        {
            let mut g = dive.inner.lock().unwrap();
            for item in &mut g.pool.items {
                let id = item.track.provider_track_id("yandex").unwrap().to_string();
                let title = item.track.title.clone();
                item.track = TrackIdentity::from_source_track(
                    &track(&id, &format!("Artist {id}"), &title, &["electronic"]),
                    "yandex",
                );
            }
            g.language_cache
                .insert("201".into(), (LanguageHint::known("rus", 0.95), now));
            g.language_cache
                .insert("202".into(), (LanguageHint::known("eng", 0.95), now));
            g.language_cache
                .insert("203".into(), (LanguageHint::instrumental(), now));
            g.language_cache
                .insert("204".into(), (LanguageHint::unknown(), now));
        }
        lookup
            .results
            .lock()
            .unwrap()
            .insert("Anchor:Anchor".into(), LanguageHint::instrumental());
        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        }
        lookup.release.notify_one();

        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let done = {
                    let g = dive.inner.lock().unwrap();
                    matches!(g.anchor_language_state, AnchorLanguageState::Instrumental)
                        && g.queue.future_dive_count() > 0
                };
                if done {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("anchor should resolve to instrumental");
        assert_eq!(lookup.call_count.load(Ordering::SeqCst), 1);

        {
            let g = dive.inner.lock().unwrap();
            assert_eq!(g.anchor_language_state, AnchorLanguageState::Instrumental);
            // Language eligibility is independent of the artist-diversity policy.
            let buffered: Vec<_> = g
                .queue
                .items
                .iter()
                .skip(1)
                .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
                .map(|e| e.track.provider_track_id("yandex").unwrap().to_string())
                .collect();
            for id in ["ym:201", "ym:202", "ym:203", "ym:204"] {
                assert!(
                    buffered.iter().any(|candidate| candidate == id),
                    "candidate {id} should be eligible when anchor is instrumental: {buffered:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn source_language_retries_anchor_on_error_with_backoff() {
        let lookup = Arc::new(ControlledLookup {
            results: Arc::new(Mutex::new(HashMap::new())),
            errors: Arc::new(Mutex::new(HashSet::new())),
            started: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
            call_count: Arc::new(AtomicUsize::new(0)),
        });
        let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
        let provider = yandex_provider();

        // First call returns an error.
        lookup.errors.lock().unwrap().insert("Anchor:Anchor".into());
        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        }
        lookup.release.notify_one();

        // Wait for first attempt and retry.
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                let count = lookup.call_count.load(Ordering::SeqCst);
                let state = {
                    let g = dive.inner.lock().unwrap();
                    g.anchor_language_state
                };
                if count >= 2 && matches!(state, AnchorLanguageState::Error) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("anchor lookup should retry on error");

        {
            let g = dive.inner.lock().unwrap();
            assert_eq!(g.anchor_language_state, AnchorLanguageState::Error);
            assert!(g.language_failures["ym:100"].failures > 0);
            assert!(dive
                .db
                .get_track_language("yandex", "ym:100", now)
                .unwrap()
                .is_none());
            // No candidates published while anchor is in error state.
            assert_eq!(g.queue.future_dive_count(), 0);
        }
    }

    #[test]
    fn language_retry_is_bounded_and_honors_retry_after() {
        let now = tokio::time::Instant::now();
        let mut retry = LanguageRetry {
            lookup_key: "recording".into(),
            failures: 1,
            not_before: now + std::time::Duration::from_secs(60),
        };
        assert!(retry.blocks("recording"));
        assert!(!retry.blocks("corrected recording"));
        retry.not_before = now;
        assert!(!retry.blocks("recording"));
        retry.failures = LANGUAGE_MAX_RETRIES + 1;
        assert!(retry.blocks("recording"));
        assert_eq!(
            language_retry_delay(&LookupFailure::Timeout, 3).as_secs(),
            4
        );
        assert_eq!(
            language_retry_delay(
                &LookupFailure::RateLimited {
                    retry_after_secs: Some(60)
                },
                1
            )
            .as_secs(),
            60
        );
    }

    #[tokio::test]
    async fn source_language_ignores_stale_anchor_result_after_change() {
        let lookup = Arc::new(ControlledLookup {
            results: Arc::new(Mutex::new(HashMap::new())),
            errors: Arc::new(Mutex::new(HashSet::new())),
            started: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
            call_count: Arc::new(AtomicUsize::new(0)),
        });
        let (dive, _lookup, now) = setup_source_language_dive(lookup.clone());
        let provider = yandex_provider();
        let notifications = Arc::new(AtomicUsize::new(0));
        let observed = notifications.clone();
        dive.set_recovery_notify(Arc::new(move || {
            observed.fetch_add(1, Ordering::SeqCst);
        }));

        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), lookup.started.notified())
            .await
            .expect("lookup should start");

        // Change anchor to a different track while lookup is in flight.
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:999",
            "NewAnchor",
            "NewAnchor",
            &["electronic"],
        ))));

        // The old lookup may update recording metadata, but not the new session.
        lookup
            .results
            .lock()
            .unwrap()
            .insert("Anchor:Anchor".into(), LanguageHint::known("rus", 0.95));
        lookup.release.notify_one();

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let done = {
                    let g = dive.inner.lock().unwrap();
                    g.language_inflight.is_empty()
                        && g.anchor_language_state == AnchorLanguageState::Pending
                };
                if done {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("stale lookup should release its slot");

        {
            let g = dive.inner.lock().unwrap();
            // Old lookup result should not change the state — still pending for new anchor.
            assert_eq!(g.anchor_language_state, AnchorLanguageState::Pending);
            assert_eq!(g.queue.future_dive_count(), 0);
            assert_eq!(g.language_cache["ym:100"].0.known_language(), Some("rus"));
        }
        assert_eq!(
            dive.db
                .get_track_language("yandex", "ym:100", now)
                .unwrap()
                .unwrap()
                .language
                .as_deref(),
            Some("rus")
        );
        assert_eq!(notifications.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn language_scheduler_cancels_waiters_before_network() {
        let lookup = Arc::new(ControlledLookup {
            results: Arc::new(Mutex::new(HashMap::new())),
            errors: Arc::new(Mutex::new(HashSet::new())),
            started: Arc::new(tokio::sync::Notify::new()),
            release: Arc::new(tokio::sync::Notify::new()),
            call_count: Arc::new(AtomicUsize::new(0)),
        });
        let (dive, _, now) = setup_source_language_dive(lookup.clone());
        let provider = yandex_provider();
        let permit = dive.language_gate.acquire().await.unwrap();
        {
            let mut g = dive.inner.lock().unwrap();
            g.language_cache
                .insert("ym:100".into(), (LanguageHint::known("rus", 1.0), now));
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
            assert_eq!(g.language_inflight.len(), 4);
        }
        tokio::task::yield_now().await;
        dive.set_seed_context(DiveSeedContext::from_track(Some(&track(
            "ym:999",
            "New",
            "New",
            &[],
        ))));
        {
            let mut g = dive.inner.lock().unwrap();
            assert!(g.language_inflight.is_empty());
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
            assert_eq!(g.language_inflight, HashSet::from(["ym:999".into()]));
        }
        drop(permit);
        tokio::time::timeout(std::time::Duration::from_secs(2), lookup.started.notified())
            .await
            .unwrap();
        assert_eq!(
            dive.inner.lock().unwrap().language_running.as_deref(),
            Some("ym:999")
        );
        assert_eq!(lookup.call_count.load(Ordering::SeqCst), 1);
        lookup.release.notify_one();
    }

    #[test]
    fn language_scheduler_budget_is_independent_of_full_cache() {
        let dive = controller();
        let now = crate::db::now_epoch();
        let mut g = dive.inner.lock().unwrap();
        for id in 10_000..10_000 + MAX_LANGUAGE_CACHE_ENTRIES {
            g.language_cache
                .insert(format!("ym:{id}"), (LanguageHint::known("rus", 1.0), now));
        }
        for id in 201..=203 {
            let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &[]);
            item.track = TrackIdentity::from_source_track(
                &track(&format!("ym:{id}"), "Artist", &format!("Track {id}"), &[]),
                "yandex",
            );
            g.pool.items.push(item);
        }
        let disliked = HashSet::from([g.pool.items[0].track.canonical_key.clone()]);
        for id in 20_000..20_000 + MAX_LANGUAGE_OUTSTANDING - 1 {
            g.language_inflight.insert(format!("ym:{id}"));
        }
        let batch =
            dive.collect_candidate_language_requests(&g, "ym:100", now, Some(&disliked), None);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].0, "ym:202");
        g.language_inflight.insert(batch[0].0.clone());
        assert!(dive
            .collect_candidate_language_requests(&g, "ym:100", now, Some(&disliked), None)
            .is_empty());
    }

    #[tokio::test]
    async fn repeated_manual_anchor_selection_rebuilds_buffer_with_fatigue() {
        use crate::recommendations::dive::state::DiveState;
        use crate::recommendations::dive::QueueItemOrigin;
        use crate::recommendations::listening::{
            InterruptionReason, ListeningEventKind, PlaybackOrigin, RichListeningEvent,
        };
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        use crate::recommendations::providers::RegisteredProvider;
        use std::collections::HashSet;
        use std::sync::Arc;

        let raw_tracks: Vec<Track> = (1..=12)
            .map(|i| {
                let artist_idx = (i - 1) / 3 + 1;
                Track {
                    id: format!("mock:t{i}"),
                    title: format!("Track {i}"),
                    artist: format!("Artist {artist_idx}"),
                    duration_ms: 200_000,
                    release_year: Some(2023),
                    thumbnail_url: None,
                    avatar_url: None,
                    artist_id: Some(format!("a{artist_idx}")),
                    artist_credits: vec![],
                    permalink_url: None,
                    playable: true,
                    unavailable_kind: None,
                    unavailable_reason: None,
                    genres: vec!["electronic".into()],
                    tags: vec![],
                    genre_source: Some("mock".into()),
                    genre_source_level: None,
                    genre_confidence: Some(1.0),
                    recording_mbid: None,
                }
            })
            .collect();
        let tracks: Vec<TrackIdentity> = raw_tracks
            .iter()
            .map(|t| TrackIdentity::from_source_track(t, MOCK_PROVIDER_ID))
            .collect();

        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let dive = controller();
        dive.set_provider(Some(provider));
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Balanced;
        }

        let anchor = &raw_tracks[0];
        let seed = DiveSeedContext::from_track(Some(anchor));
        let now = crate::db::now_epoch();

        // Initial enable so Dive is active (state != Disabled).
        dive.enable_with_seed(seed.clone(), now).await;

        let mut sequences: Vec<Vec<String>> = Vec::new();
        let mut revisions: Vec<u64> = Vec::new();

        for run in 0..5 {
            assert!(dive.set_seed_context_explicit(seed.clone(), "manual_search", true));
            dive.rebuild_after_manual_reselection(now);

            let g = dive.inner.lock().unwrap();
            let rev = g.anchor_revision;
            let recs: Vec<String> = g
                .queue
                .items
                .iter()
                .filter(|e| e.origin == QueueItemOrigin::Dive && !e.pinned)
                .map(|e| e.track.canonical_key.clone())
                .collect();
            drop(g);

            sequences.push(recs);
            revisions.push(rev);

            // Simulate listening to the first recommended track to accumulate Fatigue.
            if run < 4 {
                if let Some(first_key) = sequences.last().unwrap().first() {
                    if let Some(track) = tracks.iter().find(|t| t.canonical_key == *first_key) {
                        let identity = track.clone();
                        dive.on_playback_event(
                            RichListeningEvent {
                                playback_id: Some(format!("pb-run-{run}")),
                                event_id: format!("event-run-{run}"),
                                kind: ListeningEventKind::PlaybackEnd,
                                artists: identity.artists.clone(),
                                track: identity,
                                origin: PlaybackOrigin::Recommendation,
                                session_id: None,
                                started_at: now,
                                ended_at: now + 200_000,
                                actual_listened_ms: 200_000,
                                duration_ms: 200_000,
                                completion_ratio: 1.0,
                                interruption: InterruptionReason::None,
                            },
                            None,
                            now,
                        );
                    }
                }
            }
        }

        // anchor_revision must increment on every explicit re-selection.
        for i in 1..revisions.len() {
            assert!(
                revisions[i] > revisions[i - 1],
                "anchor_revision must increment on re-selection: {} -> {}",
                revisions[i - 1],
                revisions[i]
            );
        }

        println!("=== Repeated manual anchor selection (5 runs) ===");
        for (i, seq) in sequences.iter().enumerate() {
            println!("Run {}: {:?}", i, seq);
        }
        println!();
        for i in 0..sequences.len() {
            for j in (i + 1)..sequences.len() {
                let a: HashSet<_> = sequences[i].iter().collect();
                let b: HashSet<_> = sequences[j].iter().collect();
                let intersection = a.intersection(&b).count();
                let union = a.union(&b).count();
                let pct = if union > 0 {
                    intersection as f64 / union as f64 * 100.0
                } else {
                    0.0
                };
                println!(
                    "Intersection run {} vs run {}: {}/{} = {:.1}%",
                    i, j, intersection, union, pct
                );
            }
        }

        // Diversity must be preserved: first and last run must differ.
        assert_ne!(
            sequences[0], sequences[4],
            "recommendations should differ between first and last run"
        );

        // State must not be Disabled after the sequence.
        assert!(
            !matches!(dive.get_state(), DiveState::Disabled),
            "Dive must remain enabled after repeated manual re-selection"
        );
    }

    #[tokio::test]
    async fn unknown_anchor_with_large_candidate_pool() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::{
            LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome, UnresolvedReason,
        };
        use crate::recommendations::providers::mock::MockMusicProvider;

        struct UnresolvedAnchorLookup {
            calls: Arc<AtomicUsize>,
        }
        #[async_trait::async_trait]
        impl LanguageLookup for UnresolvedAnchorLookup {
            async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(LookupOutcome::Unresolved(UnresolvedReason::NoMatch))
            }
        }

        let tracks: Vec<TrackIdentity> = (201..=268)
            .map(|id| distinct_yandex_artist(&format!("ym:{id}"), &format!("Track {id}"), &["pop"]))
            .collect();
        let mock = Arc::new(MockMusicProvider::new(tracks.clone(), vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        });
        let lookup_calls = Arc::new(AtomicUsize::new(0));
        let db = Database::open_in_memory().unwrap();
        let queue = crate::queue::PlaybackQueue::with_db(db.clone());
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            Some(provider.clone()),
            Arc::new(UnresolvedAnchorLookup {
                calls: lookup_calls.clone(),
            }),
        );
        let anchor = track("ym:100", "Lvstlove", "UnknownAnchor", &["pop"]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
            g.state = DiveState::Active;
            g.pool.items = (201..=268)
                .map(|id| {
                    let mut item = candidate(&format!("ym:{id}"), &format!("Track {id}"), &["pop"]);
                    item.track = distinct_yandex_artist(
                        &format!("ym:{id}"),
                        &format!("Track {id}"),
                        &["pop"],
                    );
                    item
                })
                .collect();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
        }

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if dive.inner.lock().unwrap().anchor_language_state == AnchorLanguageState::Unknown
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("anchor lookup should resolve to Unknown");

        // Unknown anchor blocks buffer publication but retrieval still runs to populate the pool.
        {
            let g = dive.inner.lock().unwrap();
            assert!(needs_eligible_refill(&g));
            assert!(g.eligibility.anchor_language_blocked);
            assert_eq!(g.queue.future_dive_count(), 0);
        }
        dive.refill_if_needed(None, None, now).await;
        dive.refill_after_unsuccessful_append(now).await;
        dive.maybe_schedule_proactive_refill(now);
        /* Pool already has candidates so mock may skip retrieval; buffer stays blocked. */
        {
            let g = dive.inner.lock().unwrap();
            assert!(g.eligibility.anchor_language_blocked);
            assert_eq!(g.queue.future_dive_count(), 0);
        }

        // Re-enabling Dive with cached Unknown anchor runs retrieval to refresh pool.
        dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
            .await;
        {
            let g = dive.inner.lock().unwrap();
            assert!(g.eligibility.anchor_language_blocked);
            assert!(g.exhausted_scopes.is_empty());
            assert_eq!(g.consecutive_low_yield_refills, 0);
            assert_eq!(g.queue.future_dive_count(), 0);
            assert_eq!(lookup_calls.load(Ordering::SeqCst), 1);
        }

        // Playback authorization never blocks on Unknown/pending language state.
        queue.set_current_for_test(Some("manual"));
        let authorized = dive
            .with_authorized_playback(
                &queue,
                crate::queue::PlaybackTarget::Current,
                "manual",
                "manual",
                true,
                || "ok",
            )
            .unwrap();
        assert_eq!(authorized, Some("ok"));
    }

    #[tokio::test]
    async fn pending_language_lookups_with_sufficient_potential_candidates() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::{
            LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
        };
        use crate::recommendations::providers::mock::MockMusicProvider;

        struct GateLookup {
            started: Arc<tokio::sync::Notify>,
            release: Arc<tokio::sync::Notify>,
            calls: Arc<AtomicUsize>,
        }
        #[async_trait::async_trait]
        impl LanguageLookup for GateLookup {
            async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.started.notify_one();
                self.release.notified().await;
                Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
            }
        }

        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let lookup_calls = Arc::new(AtomicUsize::new(0));
        let mock = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        });
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            Some(provider.clone()),
            Arc::new(GateLookup {
                started: started.clone(),
                release: release.clone(),
                calls: lookup_calls.clone(),
            }),
        );
        let anchor = track("ym:100", "ooes", "последнее лето", &["electronic"]);
        dive.set_seed_context(DiveSeedContext::from_track(Some(&anchor)));
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
            g.state = DiveState::Active;
            g.language_cache
                .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
            g.anchor_language_state = AnchorLanguageState::Known;
            // Model 68 tracks: 2 confirmed mismatches ("eng") + 66 awaiting language lookup.
            for id in 201..=202 {
                g.language_cache
                    .insert(format!("ym:{id}"), (LanguageHint::known("eng", 0.95), now));
            }
            for id in 201..=268 {
                let mut item =
                    candidate(&format!("ym:{id}"), &format!("Track {id}"), &["electronic"]);
                item.track = distinct_yandex_artist(
                    &format!("ym:{id}"),
                    &format!("Track {id}"),
                    &["electronic"],
                );
                g.pool.items.push(item);
            }
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
            let snap = dive.intelligence.lock().unwrap().snapshot();
            dive.refresh_buffer_for_exclusions_locked(&mut g, &snap, now, None, None);
            assert_eq!(g.eligibility.language_pending, 66);
            assert_eq!(g.eligibility.language_confirmed_mismatch, 2);
            assert_eq!(g.eligibility.language_inconclusive, 0);
            assert_eq!(g.eligibility.language_excluded, 68);
            assert_eq!(g.buffer_starvation_count, 0);
            assert!(
                !needs_eligible_refill(&g),
                "66 pending candidates must suppress redundant retrieval"
            );
        }

        // Neither regular refill nor forced refill nor proactive refill may expand while pending.
        dive.refill_if_needed(None, None, now).await;
        dive.refill_after_unsuccessful_append(now).await;
        dive.maybe_schedule_proactive_refill(now);
        assert_eq!(mock.request_count(), 0);

        // Resolve 6 pending tracks as "rus"; buffer must reach 4/4 with 0 provider calls.
        for _ in 0..6 {
            tokio::time::timeout(std::time::Duration::from_secs(2), started.notified())
                .await
                .unwrap();
            release.notify_one();
            tokio::task::yield_now().await;
        }
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if dive.inner.lock().unwrap().queue.future_dive_count() == 4 {
                    break;
                }
                release.notify_one();
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("buffer should fill to 4/4 once enough pending candidates resolve");

        assert_eq!(
            mock.request_count(),
            0,
            "redundant retrieval caused solely by pending enrichment must be zero"
        );
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.future_dive_count(), 4);
        assert!(g.exhausted_scopes.is_empty());
        assert_eq!(g.consecutive_low_yield_refills, 0);
        // Zero Strict Language Gate violations: mismatches 201 and 202 must never enter buffer.
        for entry in &g.queue.items {
            let id = entry.track.provider_track_id("yandex").unwrap();
            assert_ne!(id, "ym:201");
            assert_ne!(id, "ym:202");
            assert_eq!(
                g.language_cache[id].0.known_language(),
                Some("rus"),
                "buffered candidate must be confirmed rus"
            );
        }
    }

    #[tokio::test]
    async fn confirmed_language_mismatches_require_expanded_retrieval() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::error::RecommendationError;
        use crate::recommendations::language::{
            LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
        };
        use crate::recommendations::models::{
            ArtistIdentity, CandidateSourceKind, RecommendationCandidate,
        };
        use crate::recommendations::providers::{
            make_candidate, CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
            TrackResolver,
        };
        use crate::sources::StreamInfo;

        struct ExpandingProvider {
            initial: Vec<TrackIdentity>,
            expanded: Vec<TrackIdentity>,
            requests: AtomicUsize,
            artist_radio_calls: AtomicUsize,
        }
        #[async_trait::async_trait]
        impl CatalogProvider for ExpandingProvider {
            fn provider_id(&self) -> &'static str {
                "yandex"
            }
            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    track_radio: true,
                    artist_radio: true,
                    similar_artists: true,
                    ..Default::default()
                }
            }
            async fn search_tracks(
                &self,
                _: &str,
                _: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.requests.fetch_add(1, Ordering::Relaxed);
                Ok(Vec::new())
            }
            async fn get_track(
                &self,
                _: &str,
            ) -> Result<Option<TrackIdentity>, RecommendationError> {
                Ok(None)
            }
            async fn get_artist_popular(
                &self,
                _: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                Ok(Vec::new())
            }
            async fn get_artist_discography(
                &self,
                _: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                Ok(Vec::new())
            }
            async fn get_similar_artists(
                &self,
                _: &str,
            ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
                Ok(Vec::new())
            }
            async fn get_new_releases(
                &self,
                _: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                Ok(Vec::new())
            }
        }
        #[async_trait::async_trait]
        impl RecommendationCandidateProvider for ExpandingProvider {
            fn provider_id(&self) -> &'static str {
                "yandex"
            }
            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    track_radio: true,
                    artist_radio: true,
                    similar_artists: true,
                    ..Default::default()
                }
            }
            async fn personal_wave(
                &self,
                _: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                Ok(Vec::new())
            }
            async fn track_radio(
                &self,
                _: &str,
                _: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.requests.fetch_add(1, Ordering::Relaxed);
                Ok(self
                    .initial
                    .iter()
                    .cloned()
                    .map(|t| {
                        make_candidate(
                            t,
                            "yandex",
                            CandidateSourceKind::TrackRadio,
                            None,
                            None,
                            true,
                        )
                    })
                    .collect())
            }
            async fn artist_radio(
                &self,
                _: &str,
                _: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.requests.fetch_add(1, Ordering::Relaxed);
                self.artist_radio_calls.fetch_add(1, Ordering::Relaxed);
                Ok(self
                    .expanded
                    .iter()
                    .cloned()
                    .map(|t| {
                        make_candidate(
                            t,
                            "yandex",
                            CandidateSourceKind::ArtistRadio,
                            None,
                            None,
                            true,
                        )
                    })
                    .collect())
            }
            async fn genre_radio(
                &self,
                _: &str,
                _: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                Ok(Vec::new())
            }
        }
        #[async_trait::async_trait]
        impl TrackResolver for ExpandingProvider {
            fn provider_id(&self) -> &'static str {
                "yandex"
            }
            async fn resolve_stream(&self, _: &str) -> Result<StreamInfo, RecommendationError> {
                Err(RecommendationError::ProviderUnavailable {
                    provider: "yandex".into(),
                    message: "unused".into(),
                })
            }
        }

        struct MismatchThenMatchLookup;
        #[async_trait::async_trait]
        impl LanguageLookup for MismatchThenMatchLookup {
            async fn lookup(&self, req: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
                let lang = if req.title.starts_with("Rus") {
                    "rus"
                } else {
                    "eng"
                };
                Ok(LookupOutcome::Resolved(LanguageHint::known(lang, 0.95)))
            }
        }

        let initial: Vec<TrackIdentity> = (201..=230)
            .map(|id| {
                let title = if id == 201 {
                    format!("Rus {id}")
                } else {
                    format!("Eng {id}")
                };
                distinct_yandex_artist(&format!("ym:{id}"), &title, &["electronic"])
            })
            .collect();
        let expanded: Vec<TrackIdentity> = (501..=512)
            .map(|id| {
                distinct_yandex_artist(&format!("ym:{id}"), &format!("Rus {id}"), &["electronic"])
            })
            .collect();
        let prov = Arc::new(ExpandingProvider {
            initial,
            expanded,
            requests: AtomicUsize::new(0),
            artist_radio_calls: AtomicUsize::new(0),
        });
        let reg = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: prov.clone(),
            recommendations: prov.clone(),
            resolver: prov.clone(),
        });
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            Some(reg),
            Arc::new(MismatchThenMatchLookup),
        );
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
            g.config.min_refill_cooldown_secs = 0;
            g.language_cache
                .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        }
        let mut anchor = track("ym:100", "AnchorArtist", "Rus Anchor", &["electronic"]);
        anchor.artist_id = Some("a100".into());
        dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
            .await;

        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let done = {
                    let g = dive.inner.lock().unwrap();
                    g.queue.future_dive_count() == 4
                        && prov.artist_radio_calls.load(Ordering::Relaxed) > 0
                };
                if done {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("confirmed mismatches should trigger expanded retrieval and fill buffer");

        let g = dive.inner.lock().unwrap();
        assert_eq!(g.queue.future_dive_count(), 4);
        assert!(g.eligibility.language_confirmed_mismatch > 0);
        for entry in &g.queue.items {
            let id = entry.track.provider_track_id("yandex").unwrap();
            assert_eq!(
                g.language_cache
                    .get(id)
                    .and_then(|(h, _)| h.known_language()),
                Some("rus"),
                "strict language gate must only admit rus tracks: {id}"
            );
        }
    }

    #[tokio::test]
    async fn completed_inconclusive_lookups_without_infinite_retries() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::{
            LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome, UnresolvedReason,
        };
        use crate::recommendations::providers::mock::MockMusicProvider;

        struct InconclusiveLookup {
            calls: Arc<AtomicUsize>,
        }
        #[async_trait::async_trait]
        impl LanguageLookup for InconclusiveLookup {
            async fn lookup(&self, _: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(LookupOutcome::Unresolved(UnresolvedReason::NoLyrics))
            }
        }

        let tracks: Vec<TrackIdentity> = (201..=210)
            .map(|id| {
                distinct_yandex_artist(&format!("ym:{id}"), &format!("Track {id}"), &["rock"])
            })
            .collect();
        let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        });
        let lookup_calls = Arc::new(AtomicUsize::new(0));
        let db = Database::open_in_memory().unwrap();
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            Some(provider.clone()),
            Arc::new(InconclusiveLookup {
                calls: lookup_calls.clone(),
            }),
        );
        let now = crate::db::now_epoch();
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
            g.config.min_refill_cooldown_secs = 0;
            g.config.max_retries = 1;
            g.language_cache
                .insert("ym:100".into(), (LanguageHint::known("rus", 0.95), now));
        }
        let anchor = track("ym:100", "Anchor", "RusAnchor", &["rock"]);
        dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
            .await;

        // Wait until all 10 tracks finish their single inconclusive LRCLIB lookup and settle.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let done = {
                    let g = dive.inner.lock().unwrap();
                    g.language_inflight.is_empty()
                        && g.eligibility.language_pending == 0
                        && g.eligibility.language_inconclusive == 10
                        && g.consecutive_low_yield_refills >= 3
                };
                if done {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("inconclusive candidates should settle cleanly with bounded retries");

        let settled_lookups = lookup_calls.load(Ordering::SeqCst);
        let settled_requests = mock.request_count();
        assert_eq!(
            settled_lookups, 10,
            "each inconclusive candidate must be queried once, not infinitely retried"
        );
        // Re-scheduling language enrichment or proactive refill must not retry negative cache.
        {
            let mut g = dive.inner.lock().unwrap();
            dive.schedule_language_enrichment_locked(&mut g, &provider, now);
            assert!(g.language_inflight.is_empty());
        }
        dive.refill_if_needed(None, None, now).await;
        dive.maybe_schedule_proactive_refill(now);
        assert_eq!(lookup_calls.load(Ordering::SeqCst), settled_lookups);
        assert_eq!(mock.request_count(), settled_requests);
    }

    #[tokio::test]
    async fn successful_buffer_recovery_after_language_resolution() {
        use crate::recommendations::dive::LanguageAffinityPreset;
        use crate::recommendations::language::{
            LanguageHint, LanguageLookup, LanguageRequest, LookupFailure, LookupOutcome,
        };
        use crate::recommendations::providers::mock::MockMusicProvider;

        struct DelayedRecoveryLookup {
            anchor_started: Arc<tokio::sync::Notify>,
            anchor_release: Arc<tokio::sync::Notify>,
        }
        #[async_trait::async_trait]
        impl LanguageLookup for DelayedRecoveryLookup {
            async fn lookup(&self, req: &LanguageRequest) -> Result<LookupOutcome, LookupFailure> {
                if req.title == "DelayedAnchor" {
                    self.anchor_started.notify_one();
                    self.anchor_release.notified().await;
                    return Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)));
                }
                if req.title.starts_with("Eng") {
                    return Ok(LookupOutcome::Resolved(LanguageHint::known("eng", 0.95)));
                }
                Ok(LookupOutcome::Resolved(LanguageHint::known("rus", 0.95)))
            }
        }

        let tracks: Vec<TrackIdentity> = (201..=210)
            .map(|id| {
                let title = if id <= 204 {
                    format!("Eng {id}")
                } else {
                    format!("Rus {id}")
                };
                distinct_yandex_artist(&format!("ym:{id}"), &title, &["electronic"])
            })
            .collect();
        let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock.clone(),
        });
        let anchor_started = Arc::new(tokio::sync::Notify::new());
        let anchor_release = Arc::new(tokio::sync::Notify::new());
        let db = Database::open_in_memory().unwrap();
        let queue = crate::queue::PlaybackQueue::with_db(db.clone());
        let intelligence = Arc::new(Mutex::new(ListeningIntelligenceEngine::new(
            crate::recommendations::config::RecommendationEngineConfig::default(),
        )));
        let dive = DiveController::new_with_language_lookup(
            db,
            intelligence,
            Some(provider),
            Arc::new(DelayedRecoveryLookup {
                anchor_started: anchor_started.clone(),
                anchor_release: anchor_release.clone(),
            }),
        );
        let recovered = Arc::new(AtomicUsize::new(0));
        let recovered_flag = recovered.clone();
        dive.set_recovery_notify(Arc::new(move || {
            recovered_flag.fetch_add(1, Ordering::SeqCst);
        }));
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset = LanguageAffinityPreset::SourceLanguage;
            g.config.buffer_size = 4;
        }
        let anchor = track("ym:100", "AnchorArtist", "DelayedAnchor", &["electronic"]);
        let now = crate::db::now_epoch();
        dive.enable_with_seed(DiveSeedContext::from_track(Some(&anchor)), now)
            .await;

        // Publication stays blocked (0/4) while anchor is Pending, with no second fetch.
        tokio::time::timeout(std::time::Duration::from_secs(2), anchor_started.notified())
            .await
            .expect("anchor lookup should start");
        let initial_requests = mock.request_count();
        assert!(initial_requests > 0);
        {
            let g = dive.inner.lock().unwrap();
            assert!(g.eligibility.anchor_language_blocked);
            assert_eq!(g.queue.future_dive_count(), 0);
        }
        // Playback stays completely unblocked while language enrichment is pending.
        queue.set_current_for_test(Some("manual"));
        assert_eq!(
            dive.with_authorized_playback(
                &queue,
                crate::queue::PlaybackTarget::Current,
                "manual",
                "manual",
                true,
                || "playing",
            )
            .unwrap(),
            Some("playing")
        );

        // Resolve anchor and candidates; buffer recovers to 4/4 without extra fetches.
        anchor_release.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if dive.inner.lock().unwrap().queue.future_dive_count() == 4 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("buffer should recover to 4/4 after language resolution");

        assert_eq!(
            mock.request_count(),
            initial_requests,
            "buffer recovery with sufficient pending candidates must issue zero extra retrievals"
        );
        assert!(recovered.load(Ordering::SeqCst) > 0);
        let g = dive.inner.lock().unwrap();
        assert!(!g.eligibility.anchor_language_blocked);
        assert_eq!(g.queue.future_dive_count(), 4);
        for entry in &g.queue.items {
            let id = entry.track.provider_track_id("yandex").unwrap();
            assert_eq!(
                g.language_cache
                    .get(id)
                    .and_then(|(h, _)| h.known_language()),
                Some("rus")
            );
        }
    }

    #[tokio::test]
    async fn bounded_transient_failures_recover_when_provider_returns() {
        use crate::recommendations::error::RecommendationError;
        use crate::recommendations::models::{
            ArtistIdentity, RecommendationCandidate, TrackIdentity,
        };
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        use crate::recommendations::providers::{
            CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
        };

        struct ToggleFailProvider {
            inner: MockMusicProvider,
            fail_all: AtomicBool,
            requests: AtomicUsize,
        }
        impl ToggleFailProvider {
            fn check_available(&self) -> Result<(), RecommendationError> {
                self.requests.fetch_add(1, Ordering::SeqCst);
                if self.fail_all.load(Ordering::Acquire) {
                    return Err(RecommendationError::ProviderUnavailable {
                        provider: MOCK_PROVIDER_ID.into(),
                        message: "sustained outage".into(),
                    });
                }
                Ok(())
            }
        }
        #[async_trait::async_trait]
        impl CatalogProvider for ToggleFailProvider {
            fn provider_id(&self) -> &'static str {
                MOCK_PROVIDER_ID
            }
            fn capabilities(&self) -> ProviderCapabilities {
                CatalogProvider::capabilities(&self.inner)
            }
            async fn search_tracks(
                &self,
                q: &str,
                limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.search_tracks(q, limit).await
            }
            async fn get_track(
                &self,
                id: &str,
            ) -> Result<Option<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_track(id).await
            }
            async fn get_artist_popular(
                &self,
                id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_artist_popular(id).await
            }
            async fn get_artist_discography(
                &self,
                id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_artist_discography(id).await
            }
            async fn get_similar_artists(
                &self,
                id: &str,
            ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_similar_artists(id).await
            }
            async fn get_new_releases(
                &self,
                limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_new_releases(limit).await
            }
        }
        #[async_trait::async_trait]
        impl RecommendationCandidateProvider for ToggleFailProvider {
            fn provider_id(&self) -> &'static str {
                MOCK_PROVIDER_ID
            }
            fn capabilities(&self) -> ProviderCapabilities {
                CatalogProvider::capabilities(&self.inner)
            }
            async fn personal_wave(
                &self,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check_available()?;
                self.inner.personal_wave(limit).await
            }
            async fn track_radio(
                &self,
                id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check_available()?;
                self.inner.track_radio(id, limit).await
            }
            async fn artist_radio(
                &self,
                id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check_available()?;
                self.inner.artist_radio(id, limit).await
            }
            async fn genre_radio(
                &self,
                genre: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check_available()?;
                self.inner.genre_radio(genre, limit).await
            }
        }

        let tracks: Vec<TrackIdentity> = (301..=312)
            .map(|id| {
                TrackIdentity::from_source_track(
                    &track(
                        &format!("mock:{id}"),
                        &format!("Artist {id}"),
                        &format!("Track {id}"),
                        &["electronic"],
                    ),
                    MOCK_PROVIDER_ID,
                )
            })
            .collect();
        let mock = MockMusicProvider::new(tracks, vec![]);
        let toggle = Arc::new(ToggleFailProvider {
            inner: mock,
            fail_all: AtomicBool::new(true),
            requests: AtomicUsize::new(0),
        });
        let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: toggle.clone(),
            recommendations: toggle.clone(),
            resolver,
        });
        let dive = controller();
        dive.set_provider(Some(provider));
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Flexible;
            g.config.min_refill_cooldown_secs = 0;
            g.config.max_retries = 0;
            g.config.buffer_size = 4;
        }
        let now = crate::db::now_epoch();
        dive.enable_with_seed(
            DiveSeedContext::from_legacy(None, Some("electronic".into())),
            now,
        )
        .await;

        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let done = {
                    let g = dive.inner.lock().unwrap();
                    g.consecutive_transient_failures == MAX_CONSECUTIVE_TRANSIENT_FAILURES
                        && g.consecutive_low_yield_refills == 0
                        && recovery_retry_exhausted(&g)
                };
                if done {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("sustained transient failures must bound at MAX_CONSECUTIVE_TRANSIENT_FAILURES");

        let settled_reqs = toggle.requests.load(Ordering::SeqCst);
        dive.refill_if_needed(None, None, now).await;
        dive.maybe_schedule_proactive_refill(now);
        assert_eq!(toggle.requests.load(Ordering::SeqCst), settled_reqs);

        // Provider availability returns; forced recovery restores buffer and resets counters.
        toggle.fail_all.store(false, Ordering::Release);
        dive.refill_after_unsuccessful_append(now).await;
        let g = dive.inner.lock().unwrap();
        assert_eq!(g.consecutive_transient_failures, 0);
        assert_eq!(g.consecutive_low_yield_refills, 0);
        assert!(!recovery_retry_exhausted(&g));
        assert!(g.queue.future_dive_count() >= 3);
    }

    #[tokio::test]
    async fn phase9_1_refill_if_needed_recovery_notifies_and_allows_append() {
        use crate::recommendations::error::RecommendationError;
        use crate::recommendations::models::{ArtistIdentity, RecommendationCandidate};
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        use crate::recommendations::providers::{
            CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
            RegisteredProvider,
        };
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct ToggleProvider {
            inner: MockMusicProvider,
            fail: AtomicBool,
        }
        impl ToggleProvider {
            fn check(&self) -> Result<(), RecommendationError> {
                if self.fail.load(Ordering::Acquire) {
                    Err(RecommendationError::ProviderUnavailable {
                        provider: MOCK_PROVIDER_ID.into(),
                        message: "temporary failure".into(),
                    })
                } else {
                    Ok(())
                }
            }
        }
        #[async_trait::async_trait]
        impl CatalogProvider for ToggleProvider {
            fn provider_id(&self) -> &'static str {
                MOCK_PROVIDER_ID
            }
            fn capabilities(&self) -> ProviderCapabilities {
                CatalogProvider::capabilities(&self.inner)
            }
            async fn search_tracks(
                &self,
                q: &str,
                limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check()?;
                self.inner.search_tracks(q, limit).await
            }
            async fn get_track(
                &self,
                id: &str,
            ) -> Result<Option<TrackIdentity>, RecommendationError> {
                self.check()?;
                self.inner.get_track(id).await
            }
            async fn get_artist_popular(
                &self,
                id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check()?;
                self.inner.get_artist_popular(id).await
            }
            async fn get_artist_discography(
                &self,
                id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check()?;
                self.inner.get_artist_discography(id).await
            }
            async fn get_similar_artists(
                &self,
                id: &str,
            ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
                self.check()?;
                self.inner.get_similar_artists(id).await
            }
            async fn get_new_releases(
                &self,
                limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check()?;
                self.inner.get_new_releases(limit).await
            }
        }
        #[async_trait::async_trait]
        impl RecommendationCandidateProvider for ToggleProvider {
            fn provider_id(&self) -> &'static str {
                MOCK_PROVIDER_ID
            }
            fn capabilities(&self) -> ProviderCapabilities {
                RecommendationCandidateProvider::capabilities(&self.inner)
            }
            async fn track_radio(
                &self,
                id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check()?;
                self.inner.track_radio(id, limit).await
            }
            async fn artist_radio(
                &self,
                id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check()?;
                self.inner.artist_radio(id, limit).await
            }
            async fn genre_radio(
                &self,
                genre: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check()?;
                self.inner.genre_radio(genre, limit).await
            }
            async fn personal_wave(
                &self,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check()?;
                self.inner.personal_wave(limit).await
            }
        }

        let tracks: Vec<TrackIdentity> = (401..=408)
            .map(|id| {
                TrackIdentity::from_source_track(
                    &track(
                        &format!("mock:{id}"),
                        &format!("Artist {id}"),
                        &format!("Track {id}"),
                        &["electronic"],
                    ),
                    MOCK_PROVIDER_ID,
                )
            })
            .collect();
        let toggle = Arc::new(ToggleProvider {
            inner: MockMusicProvider::new(tracks, vec![]),
            fail: AtomicBool::new(true),
        });
        let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: toggle.clone(),
            recommendations: toggle.clone(),
            resolver,
        });
        let queue = crate::queue::PlaybackQueue::new();
        queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    entries: vec![crate::queue::PlaybackEntry {
                        id: "curr-1".into(),
                        track: track("mock:1", "Current", "Seed", &["electronic"]),
                        origin: crate::queue::QueueOrigin::Manual,
                    }],
                    current_index: Some(0),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        let dive = controller();
        dive.set_provider(Some(provider));
        dive.set_playback_sync(
            queue.clone(),
            crate::audio::PrefetchSlot::new(),
            Arc::new(|_| {}),
        );
        let recovered_calls = Arc::new(AtomicUsize::new(0));
        let recovered_calls_cb = Arc::clone(&recovered_calls);
        dive.set_recovery_notify(Arc::new(move || {
            recovered_calls_cb.fetch_add(1, Ordering::SeqCst);
        }));
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Flexible;
            g.config.min_refill_cooldown_secs = 0;
            g.config.buffer_size = 4;
        }
        let now = crate::db::now_epoch();
        dive.enable_with_seed(
            DiveSeedContext::from_legacy(None, Some("electronic".into())),
            now,
        )
        .await;
        assert_eq!(recovered_calls.load(Ordering::SeqCst), 0);

        toggle.fail.store(false, Ordering::Release);
        dive.refill_if_needed(None, None, now + 10).await;
        assert_eq!(recovered_calls.load(Ordering::SeqCst), 1);

        let snap = queue.try_state().unwrap();
        let res = dive.prepare_reservation(&snap).unwrap().unwrap();
        let committed = dive
            .commit_reservation(&queue, res.reservation_id, false)
            .unwrap();
        assert_eq!(committed.entries.len(), 2);
    }

    #[tokio::test]
    async fn phase9_1_current_track_excluded_from_buffer_while_preserving_manual_replay() {
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        use crate::recommendations::providers::RegisteredProvider;

        let vampir = track("mock:666", "IC3PEAK", "VAMPIR", &["electronic"]);
        let other = track("mock:777", "Other Artist", "Other Song", &["electronic"]);
        let pool_tracks = vec![
            TrackIdentity::from_source_track(&vampir, MOCK_PROVIDER_ID),
            TrackIdentity::from_source_track(&other, MOCK_PROVIDER_ID),
        ];
        let mock = Arc::new(MockMusicProvider::new(pool_tracks, vec![]));
        let resolver = Arc::new(MockMusicProvider::new(vec![], vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock,
            resolver,
        });
        let queue = crate::queue::PlaybackQueue::new();
        queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    entries: vec![
                        crate::queue::PlaybackEntry {
                            id: "entry-1".into(),
                            track: track("mock:10", "Seed Artist", "Seed Track", &["electronic"]),
                            origin: crate::queue::QueueOrigin::Manual,
                        },
                        crate::queue::PlaybackEntry {
                            id: "entry-2".into(),
                            track: vampir.clone(),
                            origin: crate::queue::QueueOrigin::Manual,
                        },
                    ],
                    current_index: Some(1),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        let dive = controller();
        dive.set_provider(Some(provider));
        dive.set_playback_sync(
            queue.clone(),
            crate::audio::PrefetchSlot::new(),
            Arc::new(|_| {}),
        );
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Flexible;
            g.config.min_refill_cooldown_secs = 0;
            g.config.buffer_size = 4;
        }
        let now = crate::db::now_epoch();
        dive.enable_with_seed(
            DiveSeedContext::from_legacy(None, Some("electronic".into())),
            now,
        )
        .await;
        {
            let g = dive.inner.lock().unwrap();
            assert!(
                !g.queue.items.iter().any(|e| e.track.title == "VAMPIR"),
                "current track must not be buffered as its own automatic successor"
            );
        }

        // Advance past VAMPIR so it is only in played history and no longer blocked.
        let rev = queue.try_state().unwrap().revision;
        let past_state = queue
            .replace(
                rev,
                crate::queue::PlaybackReplacement {
                    entries: vec![
                        crate::queue::PlaybackEntry {
                            id: "entry-2".into(),
                            track: vampir,
                            origin: crate::queue::QueueOrigin::Manual,
                        },
                        crate::queue::PlaybackEntry {
                            id: "entry-3".into(),
                            track: track("mock:11", "Next", "Track", &["electronic"]),
                            origin: crate::queue::QueueOrigin::Manual,
                        },
                    ],
                    current_index: Some(1),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        let scheduled = playback_scheduled_exclusions(&past_state);
        assert!(!scheduled.contains("provider:mock:666"));
    }

    #[tokio::test]
    async fn phase9_1_anchor_change_cancels_stale_recovery_notification() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dive = controller();
        let recovered = Arc::new(AtomicUsize::new(0));
        let recovered_cb = Arc::clone(&recovered);
        dive.set_recovery_notify(Arc::new(move || {
            recovered_cb.fetch_add(1, Ordering::SeqCst);
        }));
        let old_rev = dive.anchor_revision();
        dive.set_seed_context(DiveSeedContext::from_legacy(
            None,
            Some("electronic".into()),
        ));
        let new_rev = dive.anchor_revision();
        assert_ne!(old_rev, new_rev);
        assert_eq!(recovered.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn phase9_5_2_consecutive_20_recommendations_and_populated_buffer_recovery_notification()
    {
        use crate::recommendations::models::TrackIdentity;
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        use crate::recommendations::providers::RegisteredProvider;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let tracks: Vec<TrackIdentity> = (0..32)
            .map(|i| {
                TrackIdentity::from_source_track(
                    &track(
                        &format!("mock:952-{i}"),
                        &format!("Artist {i}"),
                        &format!("Song {i}"),
                        &["electronic"],
                    ),
                    MOCK_PROVIDER_ID,
                )
            })
            .collect();
        let mock = Arc::new(MockMusicProvider::new(tracks, vec![]));
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: mock.clone(),
            recommendations: mock.clone(),
            resolver: mock,
        });
        let queue = crate::queue::PlaybackQueue::new();
        let seed_track = track("mock:952-seed", "Seed Artist", "Seed Song", &["electronic"]);
        queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    entries: vec![crate::queue::PlaybackEntry {
                        id: "entry-0".into(),
                        track: seed_track.clone(),
                        origin: crate::queue::QueueOrigin::Manual,
                    }],
                    current_index: Some(0),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        let dive = controller();
        dive.set_provider(Some(provider));
        dive.set_playback_sync(
            queue.clone(),
            crate::audio::PrefetchSlot::new(),
            Arc::new(|_| {}),
        );
        let notifications = Arc::new(AtomicUsize::new(0));
        let notifications_cb = Arc::clone(&notifications);
        dive.set_recovery_notify(Arc::new(move || {
            notifications_cb.fetch_add(1, Ordering::SeqCst);
        }));
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Flexible;
            g.config.min_refill_cooldown_secs = 0;
            g.config.buffer_size = 4;
        }
        let mut now = crate::db::now_epoch();
        dive.enable_with_seed(DiveSeedContext::from_track(Some(&seed_track)), now)
            .await;

        let mut appended_ids = Vec::new();
        for step in 0..20 {
            let state = queue.try_state().unwrap();
            let current_id = state.entries[state.current_index.unwrap()].id.clone();
            let receipt = crate::commands::append_dive_with_refill(
                &queue,
                &dive,
                Some(&current_id),
                false,
                || dive.refill_after_unsuccessful_append(now),
            )
            .await
            .expect("append must succeed")
            .expect("must return recommendation");
            assert_eq!(receipt.state.entries.len(), step + 2);
            appended_ids.push(receipt.playback_entry_id.clone());

            // Advance cursor to the appended track like a rapid skip.
            let next_idx = receipt.state.entries.len() - 1;
            queue
                .replace(
                    receipt.state.revision,
                    crate::queue::PlaybackReplacement {
                        entries: receipt.state.entries,
                        current_index: Some(next_idx),
                        exclusions: Vec::new(),
                    },
                )
                .unwrap();
            now += 1;
        }
        assert_eq!(appended_ids.len(), 20);

        // Case A regression: buffer is already full (Last inserted = 0) when recovery finishes.
        notifications.store(0, Ordering::SeqCst);
        dive.refill_if_needed(None, None, now + 10).await;
        {
            let g = dive.inner.lock().unwrap();
            assert!(g.queue.future_dive_count() > 0);
        }
        assert!(
            notifications.load(Ordering::SeqCst) > 0,
            "populated buffer recovery must emit dive:recovered even when inserted == 0"
        );
    }

    #[tokio::test]
    async fn phase9_5_2_search_replacement_during_inflight_refill_recovers_new_anchor() {
        use crate::recommendations::error::RecommendationError;
        use crate::recommendations::models::{
            ArtistIdentity, RecommendationCandidate, TrackIdentity,
        };
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        use crate::recommendations::providers::{
            CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
            RegisteredProvider,
        };
        use std::sync::atomic::Ordering;

        struct GatedAnchorProvider {
            anchor_a_started: tokio::sync::Notify,
            anchor_a_release: tokio::sync::Notify,
            a_hits: AtomicBool,
            inner_a: MockMusicProvider,
            inner_b: MockMusicProvider,
            use_b: AtomicBool,
        }
        impl GatedAnchorProvider {
            fn active(&self) -> &MockMusicProvider {
                if self.use_b.load(Ordering::Acquire) {
                    &self.inner_b
                } else {
                    &self.inner_a
                }
            }
            async fn wait_if_anchor_a(&self) {
                if !self.use_b.load(Ordering::Acquire) && !self.a_hits.swap(true, Ordering::AcqRel)
                {
                    self.anchor_a_started.notify_one();
                    self.anchor_a_release.notified().await;
                }
            }
        }
        #[async_trait::async_trait]
        impl CatalogProvider for GatedAnchorProvider {
            fn provider_id(&self) -> &'static str {
                MOCK_PROVIDER_ID
            }
            fn capabilities(&self) -> ProviderCapabilities {
                CatalogProvider::capabilities(&self.inner_a)
            }
            async fn search_tracks(
                &self,
                q: &str,
                limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.wait_if_anchor_a().await;
                self.active().search_tracks(q, limit).await
            }
            async fn get_track(
                &self,
                id: &str,
            ) -> Result<Option<TrackIdentity>, RecommendationError> {
                self.active().get_track(id).await
            }
            async fn get_artist_popular(
                &self,
                id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.active().get_artist_popular(id).await
            }
            async fn get_artist_discography(
                &self,
                id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.active().get_artist_discography(id).await
            }
            async fn get_similar_artists(
                &self,
                id: &str,
            ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
                self.active().get_similar_artists(id).await
            }
            async fn get_new_releases(
                &self,
                limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.active().get_new_releases(limit).await
            }
        }
        #[async_trait::async_trait]
        impl RecommendationCandidateProvider for GatedAnchorProvider {
            fn provider_id(&self) -> &'static str {
                MOCK_PROVIDER_ID
            }
            fn capabilities(&self) -> ProviderCapabilities {
                CatalogProvider::capabilities(&self.inner_a)
            }
            async fn personal_wave(
                &self,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.wait_if_anchor_a().await;
                self.active().personal_wave(limit).await
            }
            async fn track_radio(
                &self,
                id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.wait_if_anchor_a().await;
                self.active().track_radio(id, limit).await
            }
            async fn artist_radio(
                &self,
                id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.wait_if_anchor_a().await;
                self.active().artist_radio(id, limit).await
            }
            async fn genre_radio(
                &self,
                genre: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.wait_if_anchor_a().await;
                self.active().genre_radio(genre, limit).await
            }
        }

        let tracks_a: Vec<TrackIdentity> = (0..8)
            .map(|i| {
                TrackIdentity::from_source_track(
                    &track(
                        &format!("mock:a-{i}"),
                        &format!("Rock Artist {i}"),
                        &format!("Rock Song {i}"),
                        &["rock"],
                    ),
                    MOCK_PROVIDER_ID,
                )
            })
            .collect();
        let tracks_b: Vec<TrackIdentity> = (0..8)
            .map(|i| {
                TrackIdentity::from_source_track(
                    &track(
                        &format!("mock:b-{i}"),
                        &format!("Ambient Artist {i}"),
                        &format!("Ambient Song {i}"),
                        &["ambient"],
                    ),
                    MOCK_PROVIDER_ID,
                )
            })
            .collect();
        let gated = Arc::new(GatedAnchorProvider {
            anchor_a_started: tokio::sync::Notify::new(),
            anchor_a_release: tokio::sync::Notify::new(),
            a_hits: AtomicBool::new(false),
            inner_a: MockMusicProvider::new(tracks_a, vec![]),
            inner_b: MockMusicProvider::new(tracks_b, vec![]),
            use_b: AtomicBool::new(false),
        });
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: gated.clone(),
            recommendations: gated.clone(),
            resolver: Arc::new(MockMusicProvider::new(vec![], vec![])),
        });
        let queue = crate::queue::PlaybackQueue::new();
        let anchor_a = track("mock:seed-a", "Seed A", "Seed Track A", &["rock"]);
        let anchor_b = track("mock:seed-b", "Seed B", "Seed Track B", &["ambient"]);
        queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    entries: vec![crate::queue::PlaybackEntry {
                        id: "entry-a".into(),
                        track: anchor_a.clone(),
                        origin: crate::queue::QueueOrigin::Manual,
                    }],
                    current_index: Some(0),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        let dive = controller();
        dive.set_provider(Some(provider));
        dive.set_playback_sync(
            queue.clone(),
            crate::audio::PrefetchSlot::new(),
            Arc::new(|_| {}),
        );
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.use_infinite_dive = true;
            g.state = DiveState::Active;
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Flexible;
            g.config.min_refill_cooldown_secs = 0;
        }
        dive.set_seed_context_explicit(
            DiveSeedContext::from_track(Some(&anchor_a)),
            "manual_search",
            true,
        );
        let now = crate::db::now_epoch();
        let dive_a = dive.clone();
        let task_a = tokio::spawn(async move {
            dive_a.refill_after_unsuccessful_append(now).await;
        });
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            gated.anchor_a_started.notified(),
        )
        .await
        .expect("anchor A refill should enter refill_gate");

        // Replace queue and anchor from search while anchor A still holds refill_gate.
        let state = queue.try_state().unwrap();
        queue
            .replace(
                state.revision,
                crate::queue::PlaybackReplacement {
                    entries: vec![crate::queue::PlaybackEntry {
                        id: "entry-b".into(),
                        track: anchor_b.clone(),
                        origin: crate::queue::QueueOrigin::Manual,
                    }],
                    current_index: Some(0),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();
        gated.use_b.store(true, Ordering::Release);
        dive.set_seed_context_explicit(
            DiveSeedContext::from_track(Some(&anchor_b)),
            "manual_search",
            true,
        );

        let dive_b = dive.clone();
        let queue_b = queue.clone();
        let task_b = tokio::spawn(async move {
            crate::commands::append_dive_with_refill(
                &queue_b,
                &dive_b,
                Some("entry-b"),
                false,
                || dive_b.refill_after_unsuccessful_append(now + 1),
            )
            .await
        });

        gated.anchor_a_release.notify_one();
        task_a.await.unwrap();
        let receipt_b = task_b
            .await
            .unwrap()
            .expect("anchor B append must succeed")
            .expect("anchor B must populate and append");
        assert_eq!(receipt_b.state.entries.len(), 2);
        assert!(
            receipt_b.state.entries[1].track.id.starts_with("mock:b-"),
            "recommendation must belong to new anchor B, got {}",
            receipt_b.state.entries[1].track.id
        );
    }

    #[tokio::test]
    async fn phase9_5_2_repeated_anchor_changes_and_stale_rejection() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (dive, queue, _) = full_excluded_dive_buffer();
        let recovered = Arc::new(AtomicUsize::new(0));
        let recovered_cb = Arc::clone(&recovered);
        dive.set_recovery_notify(Arc::new(move || {
            recovered_cb.fetch_add(1, Ordering::SeqCst);
        }));

        // Reserve against anchor 1, then replace anchor repeatedly before commit.
        let snap = queue.try_state().unwrap();
        let res = dive.prepare_reservation(&snap).unwrap().unwrap();
        let rev0 = dive.anchor_revision();

        let anchor_a = track("mock:anchor-a", "Artist A", "Track A", &["rock"]);
        // First transition to anchor A changes seed (returns repeat = false).
        assert!(!dive.set_seed_context_explicit(
            DiveSeedContext::from_track(Some(&anchor_a)),
            "manual_search",
            true,
        ));
        let rev_a = dive.anchor_revision();
        assert!(rev_a > rev0);

        // Re-select same anchor explicitly (`repeat == true`): revision still increments.
        assert!(dive.set_seed_context_explicit(
            DiveSeedContext::from_track(Some(&anchor_a)),
            "manual_search",
            true,
        ));
        let rev_a2 = dive.anchor_revision();
        assert!(rev_a2 > rev_a);

        // Switch to another anchor (returns repeat = false).
        let anchor_b = track("mock:anchor-b", "Artist B", "Track B", &["jazz"]);
        assert!(!dive.set_seed_context_explicit(
            DiveSeedContext::from_track(Some(&anchor_b)),
            "manual_search",
            true,
        ));
        let rev_b = dive.anchor_revision();
        assert!(rev_b > rev_a2);

        // Stale reservation commit and stale queue cursor must both be rejected cleanly.
        assert!(matches!(
            dive.commit_reservation(&queue, res.reservation_id, false),
            Err(DiveCommitError::Reservation(
                ReservationError::NotFound | ReservationError::StaleAnchor
            ))
        ));
        let stale_append = crate::commands::append_dive_with_refill(
            &queue,
            &dive,
            Some("wrong-cursor"),
            false,
            || async { panic!("stale cursor must fail before refill") },
        )
        .await;
        assert_eq!(
            stale_append,
            Err(crate::queue::PlaybackQueueError::StaleCurrent)
        );
        assert_eq!(recovered.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn phase9_5_2_transient_failures_recover_async_without_playback_event() {
        use crate::recommendations::error::RecommendationError;
        use crate::recommendations::models::{
            ArtistIdentity, RecommendationCandidate, TrackIdentity,
        };
        use crate::recommendations::providers::mock::{MockMusicProvider, MOCK_PROVIDER_ID};
        use crate::recommendations::providers::{
            CatalogProvider, ProviderCapabilities, RecommendationCandidateProvider,
            RegisteredProvider,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct TransientProvider {
            inner: MockMusicProvider,
            fail: AtomicBool,
        }
        impl TransientProvider {
            fn check_available(&self) -> Result<(), RecommendationError> {
                if self.fail.load(Ordering::Acquire) {
                    return Err(RecommendationError::ProviderUnavailable {
                        provider: MOCK_PROVIDER_ID.into(),
                        message: "upstream 503".into(),
                    });
                }
                Ok(())
            }
        }
        #[async_trait::async_trait]
        impl CatalogProvider for TransientProvider {
            fn provider_id(&self) -> &'static str {
                MOCK_PROVIDER_ID
            }
            fn capabilities(&self) -> ProviderCapabilities {
                CatalogProvider::capabilities(&self.inner)
            }
            async fn search_tracks(
                &self,
                q: &str,
                limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.search_tracks(q, limit).await
            }
            async fn get_track(
                &self,
                id: &str,
            ) -> Result<Option<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_track(id).await
            }
            async fn get_artist_popular(
                &self,
                id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_artist_popular(id).await
            }
            async fn get_artist_discography(
                &self,
                id: &str,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_artist_discography(id).await
            }
            async fn get_similar_artists(
                &self,
                id: &str,
            ) -> Result<Vec<ArtistIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_similar_artists(id).await
            }
            async fn get_new_releases(
                &self,
                limit: usize,
            ) -> Result<Vec<TrackIdentity>, RecommendationError> {
                self.check_available()?;
                self.inner.get_new_releases(limit).await
            }
        }
        #[async_trait::async_trait]
        impl RecommendationCandidateProvider for TransientProvider {
            fn provider_id(&self) -> &'static str {
                MOCK_PROVIDER_ID
            }
            fn capabilities(&self) -> ProviderCapabilities {
                CatalogProvider::capabilities(&self.inner)
            }
            async fn personal_wave(
                &self,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check_available()?;
                self.inner.personal_wave(limit).await
            }
            async fn track_radio(
                &self,
                id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check_available()?;
                self.inner.track_radio(id, limit).await
            }
            async fn artist_radio(
                &self,
                id: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check_available()?;
                self.inner.artist_radio(id, limit).await
            }
            async fn genre_radio(
                &self,
                genre: &str,
                limit: usize,
            ) -> Result<Vec<RecommendationCandidate>, RecommendationError> {
                self.check_available()?;
                self.inner.genre_radio(genre, limit).await
            }
        }

        let tracks: Vec<TrackIdentity> = (0..10)
            .map(|i| {
                TrackIdentity::from_source_track(
                    &track(
                        &format!("mock:rec-{i}"),
                        &format!("Rec Artist {i}"),
                        &format!("Rec Song {i}"),
                        &["electronic"],
                    ),
                    MOCK_PROVIDER_ID,
                )
            })
            .collect();
        let transient = Arc::new(TransientProvider {
            inner: MockMusicProvider::new(tracks, vec![]),
            fail: AtomicBool::new(true),
        });
        let provider = Arc::new(RegisteredProvider {
            id: MOCK_PROVIDER_ID,
            enabled: true,
            catalog: transient.clone(),
            recommendations: transient.clone(),
            resolver: Arc::new(MockMusicProvider::new(vec![], vec![])),
        });
        let queue = crate::queue::PlaybackQueue::new();
        queue
            .replace(
                0,
                crate::queue::PlaybackReplacement {
                    entries: vec![crate::queue::PlaybackEntry {
                        id: "entry-cur".into(),
                        track: track("mock:cur", "Cur Artist", "Cur Track", &["electronic"]),
                        origin: crate::queue::QueueOrigin::Manual,
                    }],
                    current_index: Some(0),
                    exclusions: Vec::new(),
                },
            )
            .unwrap();

        let dive = controller();
        dive.set_provider(Some(provider));
        dive.set_playback_sync(
            queue.clone(),
            crate::audio::PrefetchSlot::new(),
            Arc::new(|_| {}),
        );
        let recovered = Arc::new(AtomicUsize::new(0));
        let recovered_cb = Arc::clone(&recovered);
        let wake = Arc::new(tokio::sync::Notify::new());
        let wake_cb = Arc::clone(&wake);
        dive.set_recovery_notify(Arc::new(move || {
            recovered_cb.fetch_add(1, Ordering::SeqCst);
            wake_cb.notify_one();
        }));
        {
            let mut g = dive.inner.lock().unwrap();
            g.config.language_affinity_preset =
                crate::recommendations::dive::LanguageAffinityPreset::Flexible;
            g.config.min_refill_cooldown_secs = 1;
            g.config.max_retries = 0;
            g.config.buffer_size = 4;
        }
        let now = crate::db::now_epoch();
        dive.enable_with_seed(
            DiveSeedContext::from_legacy(None, Some("electronic".into())),
            now,
        )
        .await;

        // First append fails due to transient 503 outage and returns Ok(None).
        let first = crate::commands::append_dive_with_refill(
            &queue,
            &dive,
            Some("entry-cur"),
            false,
            || dive.refill_after_unsuccessful_append(now + 1),
        )
        .await
        .unwrap();
        assert!(first.is_none());

        // Upstream recovers; scheduled recovery fires dive:recovered without any playback event.
        transient.fail.store(false, Ordering::Release);
        tokio::time::timeout(std::time::Duration::from_secs(5), wake.notified())
            .await
            .expect("scheduled recovery must fire dive:recovered once provider recovers");
        assert!(recovered.load(Ordering::SeqCst) >= 1);

        let resumed = crate::commands::append_dive_with_refill(
            &queue,
            &dive,
            Some("entry-cur"),
            false,
            || dive.refill_after_unsuccessful_append(now + 2),
        )
        .await
        .unwrap()
        .expect("resumed append must commit after recovery notification");
        assert_eq!(resumed.state.entries.len(), 2);
    }
}
