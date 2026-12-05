//! Bounded, in-memory recommendation diagnostics with a deliberately closed schema.
//!
//! URLs, credentials, headers, error messages, and arbitrary serialized values are not accepted.
//! Correlation IDs are locally generated; provider track IDs are recorded as music metadata.
//! Callers must use numeric fields only for their documented purposes.
//! Expiration is enforced on access, not by a background deletion task.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

const MAX_EVENTS: usize = 10_000;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const JSONL_QUEUE_CAPACITY: usize = 4096;
const JSONL_MAX_FILES: usize = 5;
const JSONL_MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
static JSONL_QUEUE_WARNED: AtomicBool = AtomicBool::new(false);

/** Hard limits apply even when larger values are requested. */
#[derive(Debug, Clone, Copy)]
pub struct TraceLimits {
    pub max_events: usize,
    /** Maximum sum of compact JSON sizes of retained events, excluding the export envelope. */
    pub max_bytes: usize,
    pub max_age: Duration,
}

impl Default for TraceLimits {
    fn default() -> Self {
        Self {
            max_events: 1_000,
            max_bytes: 256 * 1024,
            max_age: Duration::from_secs(24 * 60 * 60),
        }
    }
}

/** Fixed vocabulary; never add variants containing external or user-provided strings. */
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceStage {
    Candidates,
    Ranking,
    Diversity,
    Selection,
    Fatigue,
    Discovery,
    Playback,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceOutcome {
    Completed,
    Empty,
    Failed,
}

/** A locally generated correlation ID, not an account, provider, or credential ID. */
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct GenerationId([u8; 16]);

impl GenerationId {
    pub fn new() -> Self {
        Self(*uuid::Uuid::new_v4().as_bytes())
    }
}

impl Default for GenerationId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SessionId([u8; 16]);

impl SessionId {
    pub fn new() -> Self {
        Self(*uuid::Uuid::new_v4().as_bytes())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

/** A locally generated playback correlation ID. */
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PlaybackId([u8; 16]);

impl PlaybackId {
    pub fn new() -> Self {
        Self(*uuid::Uuid::new_v4().as_bytes())
    }

    pub fn from_uuid(value: &str) -> Option<Self> {
        uuid::Uuid::parse_str(value)
            .ok()
            .map(|id| Self(*id.as_bytes()))
    }
}

impl Default for PlaybackId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedKind {
    Track,
    Artist,
    Genre,
    Profile,
    None,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateOrigin {
    Library,
    History,
    SimilarTracks,
    SimilarArtists,
    ArtistCatalog,
    NewReleases,
    Exploration,
    Other,
}

/** Summary of the supplied seed context. */
#[derive(Debug, Clone, Copy, Serialize)]
pub struct SeedContext {
    pub kind: SeedKind,
    pub seed_count: u32,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ProfileSummary {
    pub track_count: u32,
    pub artist_count: u32,
    pub genre_count: u32,
    pub listening_events: u32,
}

/** Scores are signed fixed-point thousandths, including penalties and final score. */
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ScoreBreakdown {
    pub affinity_milli: i32,
    pub relevance_milli: i32,
    pub novelty_milli: i32,
    pub diversity_milli: i32,
    pub fatigue_penalty_milli: i32,
    pub total_milli: i32,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct FatigueDetails {
    pub track_exposures: u32,
    pub artist_exposures: u32,
    pub penalty_milli: i32,
    pub in_cooldown: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct DiscoveryDetails {
    pub novelty_milli: i32,
    pub exploration_milli: i32,
    pub is_discovery: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionReason {
    Duplicate,
    Unavailable,
    Filtered,
    Cooldown,
    Fatigue,
    BelowThreshold,
    Other,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueOperation {
    Insert,
    Remove,
    Move,
    Replace,
    Clear,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefillState {
    Started,
    Completed,
    Failed,
}

/** Candidate ordinals are local to the generation; ranks and positions are zero-based. */
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TraceDetail {
    Generation {
        seed: SeedContext,
        profile: ProfileSummary,
    },
    Candidate {
        candidate_ordinal: u32,
        origin: CandidateOrigin,
        rank: Option<u32>,
        score: ScoreBreakdown,
        fatigue: FatigueDetails,
        discovery: DiscoveryDetails,
    },
    Exclusion {
        candidate_ordinal: u32,
        reason: ExclusionReason,
    },
    QueueMutation {
        operation: QueueOperation,
        candidate_ordinal: Option<u32>,
        from_position: Option<u32>,
        to_position: Option<u32>,
        queue_len_before: u32,
        queue_len_after: u32,
    },
    Refill {
        state: RefillState,
        pool_size: u32,
        buffer_size: u32,
        candidate_count: u32,
        failed_sources: Vec<String>,
        source_contributions: Vec<SourceContributionData>,
    },
    SeedData {
        track_id: Option<String>,
        track_label: Option<String>,
        artist_ids: Vec<String>,
        genre: Option<String>,
        genres: Vec<String>,
    },
    Playback {
        event: crate::recommendations::listening::ListeningEventKind,
        track_id: Option<String>,
        actual_listened_ms: u64,
        duration_ms: u64,
        interruption: crate::recommendations::listening::InterruptionReason,
    },
    CandidateData(Box<CandidateTraceData>),
}

#[derive(Debug, Clone, Serialize)]
pub struct CandidateTraceData {
    pub candidate_ordinal: u32,
    pub anchor_track: Option<String>,
    pub anchor_artists: Vec<String>,
    pub anchor_genres: Vec<String>,
    pub track_id: Option<String>,
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub artist_ids: Vec<String>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub genre_source: Option<String>,
    pub genre_source_level: Option<crate::sources::GenreSourceLevel>,
    pub genre_confidence: Option<f64>,
    pub duration_ms: Option<u64>,
    pub release_year: Option<u16>,
    pub version: crate::recommendations::models::TrackVersionKind,
    pub provider: Option<String>,
    pub raw_score: Option<f64>,
    pub additional_sources: Vec<crate::recommendations::models::CandidateSourceKind>,
    pub origins: Vec<CandidateOriginData>,
    pub seed_label: Option<String>,
    pub fetched_at: i64,
    pub cache_hit: bool,
    pub source: crate::recommendations::models::CandidateSourceKind,
    pub source_rank: u32,
    pub playable: bool,
    pub context_compatibility: f64,
    pub genre_match: Option<crate::recommendations::ranking::GenreMatch>,
    pub original_relevance: Option<f64>,
    pub discovery_category: Option<crate::recommendations::discovery::FamiliarityCategory>,
    pub decision: Option<CandidateTraceDecision>,
    pub ranking: Option<RankingData>,
    pub fatigue: Option<FatigueData>,
    pub discovery: Option<DiscoveryData>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceContributionData {
    pub strategy: String,
    pub raw_count: u32,
    pub cache_hit: bool,
    pub api_requests: u32,
    pub latency_ms: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CandidateTraceDecision {
    pub accepted: bool,
    pub reason: CandidateDecisionReason,
    pub fallback_state: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateDecisionReason {
    DiscoverySelected,
    Unavailable,
    UserDislike,
    Cooldown,
    ContextGate,
    RelevanceFloor,
    BufferLimit,
    #[serde(rename = "artist_diversity:consecutive")]
    ArtistDiversityConsecutive,
    #[serde(rename = "artist_diversity:short_window")]
    ArtistDiversityShortWindow,
    #[serde(rename = "artist_diversity:long_window")]
    ArtistDiversityLongWindow,
}

#[derive(Debug, Clone, Serialize)]
pub struct CandidateOriginData {
    pub provider: Option<String>,
    pub source: crate::recommendations::models::CandidateSourceKind,
    pub station_id: Option<String>,
    pub seed_ref: Option<String>,
    pub raw_score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_language_constraint:
        Option<crate::recommendations::models::RetrievalLanguageConstraint>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RankingData {
    pub rank: u32,
    pub final_score: f64,
    pub session: f64,
    pub short_term: f64,
    pub long_term: f64,
    pub genre: f64,
    pub provider: f64,
    pub confidence: f64,
    pub weights: crate::recommendations::ranking::scoring::EffectiveWeights,
}

#[derive(Debug, Clone, Serialize)]
pub struct FatigueData {
    pub adjusted_score: f64,
    pub track: f64,
    pub artist: f64,
    pub recording: f64,
    pub exposure: f64,
    pub penalty: f64,
    pub cooldown: CooldownData,
    pub recovery_secs: i64,
    pub track_exposures: Option<u32>,
    pub artist_exposures: Option<u32>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CooldownData {
    Clear,
    Active,
    Relaxed,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveryData {
    pub category: crate::recommendations::discovery::FamiliarityCategory,
    pub reason: crate::recommendations::discovery::diagnostics::DiscoveryReason,
    pub confidence: f64,
    pub novelty: f64,
    pub exploration_mode: crate::recommendations::discovery::exploration::ExplorationMode,
}

/** Only short single-line music metadata is admitted; URLs and credential-like values are dropped. */
pub fn safe_text(value: &str) -> Option<String> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let opaque_secret = value.len() >= 32
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if value.is_empty()
        || value.len() > 256
        || value.chars().any(char::is_control)
        || opaque_secret
        || [
            "http:",
            "https:",
            "bearer",
            "authorization",
            "cookie",
            "token",
            "password",
            "secret",
            "api_key",
            "apikey",
            "?",
            "=",
            "&",
        ]
        .iter()
        .any(|s| lower.contains(s))
    {
        None
    } else {
        Some(value.to_owned())
    }
}

/** Counts and durations must not encode identifiers or secrets. */
#[derive(Debug, Clone, Serialize)]
pub struct TraceEvent {
    pub session_id: SessionId,
    pub generation_id: GenerationId,
    pub anchor_revision: u64,
    pub playback_id: Option<PlaybackId>,
    pub stage: TraceStage,
    pub outcome: TraceOutcome,
    pub input_count: Option<u32>,
    pub output_count: Option<u32>,
    pub duration_ms: Option<u32>,
    pub detail: Option<TraceDetail>,
}

#[derive(Clone, Serialize)]
struct RecordedEvent {
    timestamp_unix_ms: u64,
    event: TraceEvent,
}

enum JsonlCommand {
    Event(RecordedEvent),
    Export(SyncSender<io::Result<String>>),
}

struct JsonlSink {
    sender: SyncSender<JsonlCommand>,
}

#[derive(Clone)]
pub struct JsonlTraceExport {
    sender: SyncSender<JsonlCommand>,
}

impl JsonlTraceExport {
    pub fn export(&self) -> io::Result<String> {
        let (reply, result) = sync_channel(1);
        self.sender
            .try_send(JsonlCommand::Export(reply))
            .map_err(|error| match error {
                TrySendError::Full(_) => {
                    io::Error::new(io::ErrorKind::WouldBlock, "trace queue is full")
                }
                TrySendError::Disconnected(_) => {
                    io::Error::new(io::ErrorKind::BrokenPipe, "trace writer stopped")
                }
            })?;
        result
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| match error {
                std::sync::mpsc::RecvTimeoutError::Timeout => {
                    io::Error::new(io::ErrorKind::TimedOut, "trace export timed out")
                }
                std::sync::mpsc::RecvTimeoutError::Disconnected => {
                    io::Error::new(io::ErrorKind::BrokenPipe, "trace writer stopped")
                }
            })?
    }
}

struct Entry {
    recorded_at: Instant,
    json_bytes: usize,
    event: RecordedEvent,
}

/** Bounded in-memory trace with an optional asynchronous JSONL sink. */
pub struct RecommendationTrace {
    limits: TraceLimits,
    events: VecDeque<Entry>,
    bytes: usize,
    jsonl: Option<JsonlSink>,
}

impl RecommendationTrace {
    /** Zero limits disable retention. Values above the hard caps are clamped. */
    pub fn new(limits: TraceLimits) -> Self {
        Self {
            limits: TraceLimits {
                max_events: limits.max_events.min(MAX_EVENTS),
                max_bytes: limits.max_bytes.min(MAX_BYTES),
                max_age: limits.max_age.min(MAX_AGE),
            },
            events: VecDeque::new(),
            bytes: 0,
            jsonl: None,
        }
    }

    pub fn enable_jsonl(&mut self, path: PathBuf) -> io::Result<()> {
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "trace path has no parent directory",
            )
        })?;
        fs::create_dir_all(parent)?;
        OpenOptions::new().create(true).append(true).open(&path)?;

        let (sender, receiver) = sync_channel(JSONL_QUEUE_CAPACITY);
        let writer_path = path.clone();
        thread::Builder::new()
            .name("wave-dive-trace".to_string())
            .spawn(move || {
                if let Err(error) = write_jsonl(writer_path, receiver) {
                    tracing::error!(
                        target: "recommendations::trace",
                        %error,
                        "Dive JSONL trace writer stopped"
                    );
                }
            })?;
        self.jsonl = Some(JsonlSink { sender });
        Ok(())
    }

    /** Returns false if the event cannot be retained under the configured limits. */
    pub fn record(&mut self, event: TraceEvent) -> bool {
        let now = Instant::now();
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u64::MAX as u128) as u64;
        self.record_at(event, now, timestamp_ms)
    }

    fn record_at(&mut self, event: TraceEvent, now: Instant, timestamp_ms: u64) -> bool {
        self.prune(now);
        let event = RecordedEvent {
            timestamp_unix_ms: timestamp_ms,
            event,
        };
        // The closed schema contains only bounded, typed values.
        let json_bytes = match serde_json::to_vec(&event) {
            Ok(json) => json.len(),
            Err(_) => return false,
        };
        if let Some(sink) = &self.jsonl {
            match sink.sender.try_send(JsonlCommand::Event(event.clone())) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                    if !JSONL_QUEUE_WARNED.swap(true, Ordering::Relaxed) {
                        tracing::warn!(
                            target: "recommendations::trace",
                            "Dive JSONL trace writer is unavailable or behind; diagnostic events may be dropped"
                        );
                    }
                }
            }
        }
        if self.limits.max_events == 0 || self.limits.max_age.is_zero() {
            return false;
        }
        if json_bytes > self.limits.max_bytes {
            return false;
        }
        while self.events.len() >= self.limits.max_events
            || self.bytes > self.limits.max_bytes - json_bytes
        {
            self.remove_oldest();
        }
        self.events.push_back(Entry {
            recorded_at: now,
            json_bytes,
            event,
        });
        self.bytes += json_bytes;
        true
    }

    /** Export a versioned JSON snapshot, oldest first, after removing expired events.
    The envelope and array punctuation are not counted against `max_bytes`. */
    pub fn export_json(&mut self) -> Result<String, serde_json::Error> {
        self.prune(Instant::now());
        #[derive(Serialize)]
        struct Export<'a> {
            version: u8,
            events: Vec<&'a RecordedEvent>,
        }
        serde_json::to_string(&Export {
            version: 4,
            events: self.events.iter().map(|entry| &entry.event).collect(),
        })
    }

    /** Flush and export the current and rotated JSONL files oldest first. */
    pub fn export_jsonl(&self) -> io::Result<String> {
        self.jsonl_exporter()?.export()
    }

    pub fn jsonl_exporter(&self) -> io::Result<JsonlTraceExport> {
        let sink = self.jsonl.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "detailed Dive tracing is not enabled",
            )
        })?;
        Ok(JsonlTraceExport {
            sender: sink.sender.clone(),
        })
    }

    /** Drop all retained events. */
    pub fn clear(&mut self) {
        self.events.clear();
        self.bytes = 0;
    }

    fn prune(&mut self, now: Instant) {
        while self.events.front().is_some_and(|entry| {
            now.saturating_duration_since(entry.recorded_at) >= self.limits.max_age
        }) {
            self.remove_oldest();
        }
    }

    fn remove_oldest(&mut self) {
        if let Some(entry) = self.events.pop_front() {
            self.bytes -= entry.json_bytes;
        }
    }
}

fn append_jsonl_file(output: &mut String, path: &Path) -> io::Result<()> {
    match fs::read_to_string(path) {
        Ok(contents) => {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&contents);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

fn rotated_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

fn rotate_jsonl_files(path: &Path) -> io::Result<()> {
    let oldest = rotated_path(path, JSONL_MAX_FILES - 1);
    if oldest.exists() {
        fs::remove_file(oldest)?;
    }
    for index in (1..JSONL_MAX_FILES - 1).rev() {
        let from = rotated_path(path, index);
        if from.exists() {
            fs::rename(from, rotated_path(path, index + 1))?;
        }
    }
    if path.exists() {
        fs::rename(path, rotated_path(path, 1))?;
    }
    Ok(())
}

fn jsonl_file_would_exceed_limit(file_bytes: u64, next_record_bytes: u64) -> bool {
    file_bytes.saturating_add(next_record_bytes) > JSONL_MAX_FILE_BYTES
}

fn write_jsonl(path: PathBuf, receiver: Receiver<JsonlCommand>) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "trace path has no parent directory",
        )
    })?;
    fs::create_dir_all(parent)?;
    if fs::metadata(&path)
        .map(|metadata| metadata.len() >= JSONL_MAX_FILE_BYTES)
        .unwrap_or(false)
    {
        rotate_jsonl_files(&path)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    let mut bytes = file.metadata()?.len();

    while let Ok(command) = receiver.recv() {
        match command {
            JsonlCommand::Event(event) => {
                let mut line = serde_json::to_vec(&event)
                    .map_err(|error| io::Error::other(error.to_string()))?;
                line.push(b'\n');
                if line.len() as u64 > JSONL_MAX_FILE_BYTES {
                    continue;
                }
                if jsonl_file_would_exceed_limit(bytes, line.len() as u64) {
                    file.flush()?;
                    drop(file);
                    rotate_jsonl_files(&path)?;
                    file = OpenOptions::new().create(true).append(true).open(&path)?;
                    bytes = 0;
                }
                file.write_all(&line)?;
                bytes += line.len() as u64;
            }
            JsonlCommand::Export(reply) => {
                let result = (|| {
                    file.flush()?;
                    let mut output = String::new();
                    for index in (1..JSONL_MAX_FILES).rev() {
                        append_jsonl_file(&mut output, &rotated_path(&path, index))?;
                    }
                    append_jsonl_file(&mut output, &path)?;
                    Ok(output)
                })();
                let _ = reply.send(result);
            }
        }
    }
    file.flush()
}

impl Default for RecommendationTrace {
    fn default() -> Self {
        Self::new(TraceLimits::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_fails_without_blocking_when_queue_is_full() {
        let (sender, _receiver) = sync_channel(1);
        let (reply, _result) = sync_channel(1);
        assert!(sender.try_send(JsonlCommand::Export(reply)).is_ok());
        let exporter = JsonlTraceExport { sender };
        assert_eq!(
            exporter.export().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    fn event(count: u32) -> TraceEvent {
        TraceEvent {
            session_id: SessionId([2; 16]),
            generation_id: GenerationId([1; 16]),
            anchor_revision: 3,
            playback_id: None,
            stage: TraceStage::Candidates,
            outcome: TraceOutcome::Completed,
            input_count: Some(count),
            output_count: Some(1),
            duration_ms: Some(10),
            detail: None,
        }
    }

    fn limits() -> TraceLimits {
        TraceLimits {
            max_events: 2,
            max_bytes: 4096,
            max_age: Duration::from_secs(10),
        }
    }

    #[test]
    fn evicts_oldest_by_count_and_exports_closed_schema() {
        let mut trace = RecommendationTrace::new(limits());
        assert!(trace.record(event(1)));
        assert!(trace.record(event(2)));
        assert!(trace.record(event(3)));
        let json: serde_json::Value = serde_json::from_str(&trace.export_json().unwrap()).unwrap();
        assert_eq!(json["version"], 4);
        let events = json["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["event"]["input_count"], 2);
        assert_eq!(events[1]["event"]["stage"], "candidates");
        assert_eq!(events[1].as_object().unwrap().len(), 2);
        assert_eq!(events[1]["event"].as_object().unwrap().len(), 10);
        assert_eq!(events[1]["event"]["anchor_revision"], 3);
    }

    #[test]
    fn evicts_by_serialized_size_and_rejects_oversized_event() {
        let now = Instant::now();
        let size = serde_json::to_vec(&RecordedEvent {
            timestamp_unix_ms: 1,
            event: event(1),
        })
        .unwrap()
        .len();
        let mut trace = RecommendationTrace::new(TraceLimits {
            max_bytes: size,
            ..limits()
        });
        assert!(trace.record_at(event(1), now, 1));
        assert!(trace.record_at(event(2), now, 1));
        assert_eq!(trace.events.len(), 1);
        assert_eq!(trace.events[0].event.event.input_count, Some(2));
        assert!(!trace.record_at(event(100), now, 1));
        assert_eq!(trace.events.len(), 1);
        assert_eq!(trace.bytes, size);
    }

    #[test]
    fn expires_at_boundary_using_monotonic_time() {
        let now = Instant::now();
        let mut trace = RecommendationTrace::new(limits());
        assert!(trace.record_at(event(1), now, u64::MAX));
        trace.prune(now + Duration::from_secs(9));
        assert_eq!(trace.events.len(), 1);
        trace.prune(now + Duration::from_secs(10));
        assert!(trace.events.is_empty());
        assert_eq!(trace.bytes, 0);
    }

    #[test]
    fn zero_limits_disable_retention_and_clear_resets_accounting() {
        for disabled in [
            TraceLimits {
                max_events: 0,
                ..limits()
            },
            TraceLimits {
                max_bytes: 0,
                ..limits()
            },
            TraceLimits {
                max_age: Duration::ZERO,
                ..limits()
            },
        ] {
            assert!(!RecommendationTrace::new(disabled).record(event(1)));
        }
        let mut trace = RecommendationTrace::new(limits());
        assert!(trace.record(event(1)));
        trace.clear();
        assert_eq!(trace.bytes, 0);
        assert!(trace.events.is_empty());
    }

    #[test]
    fn clamps_limits_and_export_prunes_expired_events() {
        let mut trace = RecommendationTrace::new(TraceLimits {
            max_events: usize::MAX,
            max_bytes: usize::MAX,
            max_age: Duration::MAX,
        });
        assert_eq!(trace.limits.max_events, MAX_EVENTS);
        assert_eq!(trace.limits.max_bytes, MAX_BYTES);
        assert_eq!(trace.limits.max_age, MAX_AGE);
        assert!(trace.record(event(1)));
        trace.limits.max_age = Duration::ZERO;
        let json: serde_json::Value = serde_json::from_str(&trace.export_json().unwrap()).unwrap();
        assert!(json["events"].as_array().unwrap().is_empty());
    }

    #[test]
    fn exports_typed_details_and_correlation_ids() {
        let mut trace = RecommendationTrace::new(TraceLimits {
            max_events: 8,
            ..limits()
        });
        let playback = PlaybackId::new();
        let details = [
            TraceDetail::Generation {
                seed: SeedContext {
                    kind: SeedKind::Track,
                    seed_count: 1,
                },
                profile: ProfileSummary {
                    track_count: 20,
                    artist_count: 5,
                    genre_count: 3,
                    listening_events: 30,
                },
            },
            TraceDetail::Candidate {
                candidate_ordinal: 4,
                origin: CandidateOrigin::SimilarTracks,
                rank: Some(0),
                score: ScoreBreakdown {
                    affinity_milli: 100,
                    relevance_milli: 200,
                    novelty_milli: 300,
                    diversity_milli: 400,
                    fatigue_penalty_milli: 50,
                    total_milli: 950,
                },
                fatigue: FatigueDetails {
                    track_exposures: 1,
                    artist_exposures: 2,
                    penalty_milli: 50,
                    in_cooldown: false,
                },
                discovery: DiscoveryDetails {
                    novelty_milli: 300,
                    exploration_milli: 100,
                    is_discovery: true,
                },
            },
            TraceDetail::Exclusion {
                candidate_ordinal: 4,
                reason: ExclusionReason::Cooldown,
            },
            TraceDetail::QueueMutation {
                operation: QueueOperation::Insert,
                candidate_ordinal: Some(4),
                from_position: None,
                to_position: Some(0),
                queue_len_before: 0,
                queue_len_after: 1,
            },
        ];
        for detail in details {
            let mut item = event(1);
            item.playback_id = Some(playback);
            item.detail = Some(detail);
            assert!(trace.record(item));
        }
        let json: serde_json::Value = serde_json::from_str(&trace.export_json().unwrap()).unwrap();
        let events = json["events"].as_array().unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(events[0]["event"]["detail"]["seed"]["kind"], "track");
        assert_eq!(events[1]["event"]["detail"]["score"]["total_milli"], 950);
        assert_eq!(
            events[1]["event"]["detail"]["fatigue"]["artist_exposures"],
            2
        );
        assert_eq!(
            events[1]["event"]["detail"]["discovery"]["is_discovery"],
            true
        );
        assert_eq!(events[2]["event"]["detail"]["reason"], "cooldown");
        assert_eq!(events[3]["event"]["detail"]["operation"], "insert");
        assert_eq!(
            events[0]["event"]["playback_id"],
            events[3]["event"]["playback_id"]
        );
        assert_eq!(
            events[0]["event"]["generation_id"],
            events[3]["event"]["generation_id"]
        );
    }

    #[test]
    fn rejects_sensitive_and_unbounded_metadata() {
        for value in [
            "https://example.test/a",
            "Authorization: Bearer abc",
            "token=abc",
            "x\nCookie: abc",
            &"x".repeat(257),
        ] {
            assert!(safe_text(value).is_none());
        }
        assert_eq!(safe_text("Artist - Track"), Some("Artist - Track".into()));
    }

    #[test]
    fn serialized_trace_does_not_contain_rejected_secret_metadata() {
        let mut trace = RecommendationTrace::new(limits());
        let mut item = event(1);
        item.detail = Some(TraceDetail::SeedData {
            track_id: safe_text("ym:12345"),
            track_label: safe_text("token=private-value"),
            artist_ids: vec![],
            genre: safe_text("Breakcore"),
            genres: vec![],
        });
        assert!(trace.record(item));
        let json = trace.export_json().unwrap();
        assert!(json.contains("ym:12345"));
        assert!(!json.contains("private-value"));
        assert!(!json.contains("token"));
    }

    #[test]
    fn rotation_keeps_only_the_configured_file_count() {
        let directory = std::env::temp_dir().join(format!("bezdna-trace-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("dive-trace.jsonl");

        for generation in 0..7 {
            fs::write(&path, generation.to_string()).unwrap();
            rotate_jsonl_files(&path).unwrap();
        }
        fs::write(&path, "current").unwrap();

        assert_eq!(fs::read_to_string(rotated_path(&path, 1)).unwrap(), "6");
        assert_eq!(fs::read_to_string(rotated_path(&path, 4)).unwrap(), "3");
        assert!(!rotated_path(&path, JSONL_MAX_FILES).exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), "current");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn jsonl_rotation_threshold_is_ten_megabytes() {
        assert!(!jsonl_file_would_exceed_limit(
            JSONL_MAX_FILE_BYTES - 64,
            64
        ));
        assert!(jsonl_file_would_exceed_limit(JSONL_MAX_FILE_BYTES - 63, 64));
    }

    #[test]
    fn asynchronous_writer_emits_one_json_object_per_line() {
        let directory = std::env::temp_dir().join(format!("bezdna-trace-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("dive-trace.jsonl");
        let (sender, receiver) = sync_channel(4);
        let writer_path = path.clone();
        let writer = thread::spawn(move || write_jsonl(writer_path, receiver).unwrap());

        sender
            .send(JsonlCommand::Event(RecordedEvent {
                timestamp_unix_ms: 123,
                event: event(7),
            }))
            .unwrap();
        let (reply, result) = sync_channel(1);
        sender.send(JsonlCommand::Export(reply)).unwrap();
        let exported = result.recv().unwrap().unwrap();
        drop(sender);
        writer.join().unwrap();

        let contents = fs::read_to_string(&path).unwrap();
        assert_eq!(exported, contents);
        assert_eq!(contents.lines().count(), 1);
        let json: serde_json::Value = serde_json::from_str(contents.trim()).unwrap();
        assert_eq!(json["timestamp_unix_ms"], 123);
        assert_eq!(json["event"]["session_id"][0], 2);
        assert_eq!(json["event"]["generation_id"][0], 1);
        fs::remove_dir_all(directory).unwrap();
    }
}
