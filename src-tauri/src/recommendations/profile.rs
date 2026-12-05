use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use rusqlite::params;

use crate::config::RadioConfig;
use crate::db::{now_epoch, Database};
use crate::error::AppError;
use crate::recommendations::types::{
    canonical_track_key, normalize_artist, normalize_tag, normalize_title, FeedbackType,
    PopularityTier,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplicitTrackState {
    None,
    Liked,
    Disliked,
}

impl ExplicitTrackState {
    pub fn from_db(s: &str) -> Self {
        match s {
            "liked" => Self::Liked,
            "disliked" => Self::Disliked,
            _ => Self::None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Liked => "liked",
            Self::Disliked => "disliked",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrackPrefSnapshot {
    pub canonical_key: String,
    pub artist: String,
    pub title: String,
    pub affinity: f64,
    pub confidence: f64,
    pub positive_count: u32,
    pub negative_count: u32,
    pub play_count: u32,
    pub skip_count: u32,
    pub explicit_state: ExplicitTrackState,
    pub last_interacted_at: i64,
}

#[derive(Debug, Clone)]
pub struct SeedTrack {
    pub artist: String,
    pub title: String,
    pub recording_mbid: Option<String>,
    pub artist_mbid: Option<String>,
    pub weight: f64,
}

#[derive(Debug, Clone)]
pub struct SeedArtist {
    pub name: String,
    pub artist_mbid: Option<String>,
    pub weight: f64,
}

#[derive(Debug, Clone)]
pub struct SeedTag {
    pub name: String,
    pub weight: f64,
}

#[derive(Debug, Clone)]
struct SessionEntry {
    score: f64,
    interactions: f64,
    updated_at: i64,
}

#[derive(Debug, Default)]
pub struct SessionProfile {
    artists: HashMap<String, SessionEntry>,
    tags: HashMap<String, SessionEntry>,
    tracks: HashMap<String, SessionEntry>,
    played_keys: HashSet<String>,
    recommended_keys: HashSet<String>,
    recommended_mbids: HashSet<String>,
    current_playing_key: Option<String>,
    active_seed_genre: Option<String>,
}

impl SessionProfile {
    pub fn reset_for_new_session(&mut self, seed_genre: Option<String>) {
        self.artists.clear();
        self.tags.clear();
        self.tracks.clear();
        self.played_keys.clear();
        self.recommended_keys.clear();
        self.recommended_mbids.clear();
        self.active_seed_genre = seed_genre
            .map(|g| normalize_tag(&g))
            .filter(|g| !g.is_empty());
        if let Some(ref tag) = self.active_seed_genre {
            let now = now_epoch();
            self.tags.insert(
                tag.clone(),
                SessionEntry {
                    score: 3.5,
                    interactions: 3.0,
                    updated_at: now,
                },
            );
        }
    }

    pub fn set_current_playing(&mut self, canonical_key: Option<String>) {
        if let Some(ref key) = canonical_key {
            self.played_keys.insert(key.clone());
        }
        self.current_playing_key = canonical_key;
    }

    pub fn mark_recommended(&mut self, canonical_key: &str, recording_mbid: Option<&str>) {
        self.recommended_keys.insert(canonical_key.to_string());
        if let Some(mbid) = recording_mbid {
            self.recommended_mbids.insert(mbid.to_string());
        }
    }

    pub fn mark_played(&mut self, canonical_key: &str) {
        self.played_keys.insert(canonical_key.to_string());
    }

    pub fn is_seen_in_session(&self, canonical_key: &str, recording_mbid: Option<&str>) -> bool {
        self.played_keys.contains(canonical_key)
            || self.recommended_keys.contains(canonical_key)
            || self.current_playing_key.as_deref() == Some(canonical_key)
            || recording_mbid.is_some_and(|m| self.recommended_mbids.contains(m))
    }

    pub fn record_signal(
        &mut self,
        canonical_key: &str,
        normalized_artist: &str,
        tags: &[String],
        weight: f64,
        half_life_mins: f64,
        now: i64,
    ) {
        update_session_map(&mut self.tracks, canonical_key, weight, half_life_mins, now);
        update_session_map(
            &mut self.artists,
            normalized_artist,
            weight * 0.7,
            half_life_mins,
            now,
        );
        for (idx, tag) in tags.iter().take(6).enumerate() {
            let norm = normalize_tag(tag);
            if norm.is_empty() {
                continue;
            }
            let tag_weight = weight * 0.5 / (1.0 + idx as f64 * 0.35);
            update_session_map(&mut self.tags, &norm, tag_weight, half_life_mins, now);
        }
    }

    pub fn artist_affinity(
        &self,
        normalized_artist: &str,
        half_life_mins: f64,
        now: i64,
    ) -> Option<f64> {
        self.artists.get(normalized_artist).map(|e| {
            decayed_affinity(
                e.score,
                e.interactions,
                e.updated_at,
                half_life_mins * 60.0,
                2.0,
                now,
            )
        })
    }

    pub fn tag_affinity(&self, tags: &[String], half_life_mins: f64, now: i64) -> Option<f64> {
        let mut sum = 0.0;
        let mut count = 0usize;
        for tag in tags {
            let norm = normalize_tag(tag);
            if let Some(entry) = self.tags.get(&norm) {
                sum += decayed_affinity(
                    entry.score,
                    entry.interactions,
                    entry.updated_at,
                    half_life_mins * 60.0,
                    2.0,
                    now,
                );
                count += 1;
            }
        }
        if count == 0 {
            None
        } else {
            Some(sum / count as f64)
        }
    }

    pub fn top_tags(&self, limit: usize, half_life_mins: f64, now: i64) -> Vec<SeedTag> {
        let mut out: Vec<SeedTag> = self
            .tags
            .iter()
            .filter_map(|(name, e)| {
                let val = decayed_affinity(
                    e.score,
                    e.interactions,
                    e.updated_at,
                    half_life_mins * 60.0,
                    1.5,
                    now,
                );
                (val > 0.52).then(|| SeedTag {
                    name: name.clone(),
                    weight: val,
                })
            })
            .collect();
        out.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        out.truncate(limit);
        out
    }
}

fn update_session_map(
    map: &mut HashMap<String, SessionEntry>,
    key: &str,
    delta: f64,
    half_life_mins: f64,
    now: i64,
) {
    if key.is_empty() {
        return;
    }
    let half_life_secs = (half_life_mins * 60.0).max(60.0);
    let entry = map.entry(key.to_string()).or_insert(SessionEntry {
        score: 0.0,
        interactions: 0.0,
        updated_at: now,
    });
    let elapsed = (now - entry.updated_at).max(0) as f64;
    let decay = 0.5_f64.powf(elapsed / half_life_secs);
    entry.score = entry.score * decay + delta;
    entry.interactions = entry.interactions * decay + 1.0;
    entry.updated_at = now;
}

/** Converts raw signed affinity + interaction count + time decay into `[0.0, 1.0]`. */
pub fn decayed_affinity(
    raw_score: f64,
    interaction_count: f64,
    updated_at: i64,
    half_life_secs: f64,
    confidence_k: f64,
    now: i64,
) -> f64 {
    let elapsed = (now - updated_at).max(0) as f64;
    let decay = if half_life_secs > 0.0 {
        0.5_f64.powf(elapsed / half_life_secs)
    } else {
        1.0
    };
    let effective = raw_score * decay;
    let squashed = 0.5 + 0.5 * (effective / (3.0 + effective.abs()));
    let confidence = interaction_count / (interaction_count + confidence_k.max(0.5));
    0.5 + (squashed - 0.5) * confidence
}

#[derive(Clone)]
pub struct TasteProfileStore {
    db: Database,
    session: Arc<RwLock<SessionProfile>>,
    config: RadioConfig,
}

impl TasteProfileStore {
    pub fn new(db: Database, config: RadioConfig) -> Self {
        Self {
            db,
            session: Arc::new(RwLock::new(SessionProfile::default())),
            config,
        }
    }

    pub fn reset_session(&self, seed_genre: Option<String>) {
        if let Ok(mut guard) = self.session.write() {
            guard.reset_for_new_session(seed_genre);
        }
    }

    pub fn set_current_playing(&self, artist: &str, title: &str) {
        let key = canonical_track_key(artist, title);
        if let Ok(mut guard) = self.session.write() {
            guard.set_current_playing(Some(key));
        }
    }

    pub fn is_seen_in_session(&self, canonical_key: &str, recording_mbid: Option<&str>) -> bool {
        self.session
            .read()
            .map(|g| g.is_seen_in_session(canonical_key, recording_mbid))
            .unwrap_or(false)
    }

    pub fn mark_session_recommended(&self, canonical_key: &str, recording_mbid: Option<&str>) {
        if let Ok(mut guard) = self.session.write() {
            guard.mark_recommended(canonical_key, recording_mbid);
        }
    }

    pub fn mark_session_played(&self, canonical_key: &str) {
        if let Ok(mut guard) = self.session.write() {
            guard.mark_played(canonical_key);
        }
    }

    pub fn get_track_pref(
        &self,
        canonical_key: &str,
    ) -> Result<Option<TrackPrefSnapshot>, AppError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT canonical_key, artist, title, affinity, confidence, positive_count,
                        negative_count, play_count, skip_count, explicit_state, last_interacted_at
                 FROM track_preferences WHERE canonical_key = ?1",
            )?;
            let mut rows = stmt.query([canonical_key])?;
            if let Some(row) = rows.next()? {
                let explicit_s: String = row.get(9)?;
                Ok(Some(TrackPrefSnapshot {
                    canonical_key: row.get(0)?,
                    artist: row.get(1)?,
                    title: row.get(2)?,
                    affinity: row.get(3)?,
                    confidence: row.get(4)?,
                    positive_count: row.get::<_, i64>(5)?.max(0) as u32,
                    negative_count: row.get::<_, i64>(6)?.max(0) as u32,
                    play_count: row.get::<_, i64>(7)?.max(0) as u32,
                    skip_count: row.get::<_, i64>(8)?.max(0) as u32,
                    explicit_state: ExplicitTrackState::from_db(&explicit_s),
                    last_interacted_at: row.get(10)?,
                }))
            } else {
                Ok(None)
            }
        })
    }

    pub fn long_term_artist_affinity(
        &self,
        artist: &str,
        now: i64,
    ) -> Result<Option<f64>, AppError> {
        let norm = normalize_artist(artist);
        let half_life_secs = self.config.long_term_half_life_days * 86_400.0;
        let k = self.config.confidence_k;
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT affinity, positive_count, negative_count, more_like_bias, updated_at
                 FROM artist_affinities WHERE normalized_artist = ?1",
            )?;
            let mut rows = stmt.query([norm])?;
            if let Some(row) = rows.next()? {
                let raw: f64 = row.get(0)?;
                let pos: i64 = row.get(1)?;
                let neg: i64 = row.get(2)?;
                let bias: f64 = row.get(3)?;
                let updated: i64 = row.get(4)?;
                let count = (pos + neg).max(1) as f64;
                Ok(Some(decayed_affinity(
                    raw + bias,
                    count,
                    updated,
                    half_life_secs,
                    k,
                    now,
                )))
            } else {
                Ok(None)
            }
        })
    }

    pub fn long_term_tag_affinity(
        &self,
        tags: &[String],
        now: i64,
    ) -> Result<Option<f64>, AppError> {
        if tags.is_empty() {
            return Ok(None);
        }
        let half_life_secs = self.config.long_term_half_life_days * 86_400.0;
        let k = self.config.confidence_k;
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT affinity, interaction_count, updated_at FROM tag_affinities WHERE normalized_tag = ?1",
            )?;
            let mut total = 0.0;
            let mut hits = 0usize;
            for tag in tags {
                let norm = normalize_tag(tag);
                if norm.is_empty() {
                    continue;
                }
                let mut rows = stmt.query([norm])?;
                if let Some(row) = rows.next()? {
                    let raw: f64 = row.get(0)?;
                    let count: i64 = row.get(1)?;
                    let updated: i64 = row.get(2)?;
                    total += decayed_affinity(
                        raw,
                        count.max(1) as f64,
                        updated,
                        half_life_secs,
                        k,
                        now,
                    );
                    hits += 1;
                }
            }
            if hits == 0 {
                Ok(None)
            } else {
                Ok(Some(total / hits as f64))
            }
        })
    }

    pub fn session_affinity(&self, artist: &str, tags: &[String], now: i64) -> Option<f64> {
        let norm_artist = normalize_artist(artist);
        let guard = self.session.read().ok()?;
        let a_aff = guard.artist_affinity(&norm_artist, self.config.session_half_life_mins, now);
        let t_aff = guard.tag_affinity(tags, self.config.session_half_life_mins, now);
        match (a_aff, t_aff) {
            (Some(a), Some(t)) => Some(0.55 * a + 0.45 * t),
            (Some(a), None) => Some(a),
            (None, Some(t)) => Some(t),
            (None, None) => None,
        }
    }

    pub fn session_top_tags(&self, limit: usize, now: i64) -> Vec<SeedTag> {
        self.session
            .read()
            .map(|g| g.top_tags(limit, self.config.session_half_life_mins, now))
            .unwrap_or_default()
    }

    pub fn top_seed_tracks(&self, limit: usize) -> Result<Vec<SeedTrack>, AppError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT artist, title, recording_mbid, artist_mbid, affinity, explicit_state
                 FROM track_preferences
                 WHERE explicit_state != 'disliked' AND (affinity > 0.0 OR explicit_state = 'liked')
                 ORDER BY CASE WHEN explicit_state = 'liked' THEN 1 ELSE 0 END DESC,
                          affinity DESC, last_interacted_at DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map([limit as i64], |row| {
                let explicit: String = row.get(5)?;
                let aff: f64 = row.get(4)?;
                let bonus = if explicit == "liked" { 3.0 } else { 0.0 };
                Ok(SeedTrack {
                    artist: row.get(0)?,
                    title: row.get(1)?,
                    recording_mbid: row.get(2)?,
                    artist_mbid: row.get(3)?,
                    weight: (aff + bonus).max(0.5),
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn top_seed_artists(&self, limit: usize) -> Result<Vec<SeedArtist>, AppError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT display_name, artist_mbid, affinity + more_like_bias AS score
                 FROM artist_affinities
                 WHERE affinity + more_like_bias > 0.0
                 ORDER BY score DESC, updated_at DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map([limit as i64], |row| {
                Ok(SeedArtist {
                    name: row.get(0)?,
                    artist_mbid: row.get(1)?,
                    weight: row.get(2)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn top_seed_tags(&self, limit: usize) -> Result<Vec<SeedTag>, AppError> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT display_name, affinity
                 FROM tag_affinities
                 WHERE affinity > 0.0
                 ORDER BY affinity DESC, updated_at DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map([limit as i64], |row| {
                Ok(SeedTag {
                    name: row.get(0)?,
                    weight: row.get(1)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_feedback_persistence(
        &self,
        artist: &str,
        title: &str,
        recording_mbid: Option<&str>,
        artist_mbid: Option<&str>,
        tags: &[String],
        event_type: FeedbackType,
        raw_weight: f64,
        effective_weight: f64,
        actual_listened_ms: Option<u64>,
        duration_ms: Option<u64>,
        discovery_tier: Option<&str>,
        popularity_tier: Option<PopularityTier>,
        now: i64,
    ) -> Result<(), AppError> {
        let canonical_key = canonical_track_key(artist, title);
        let norm_artist = normalize_artist(artist);
        let norm_title = normalize_title(title);

        if let Ok(mut guard) = self.session.write() {
            guard.record_signal(
                &canonical_key,
                &norm_artist,
                tags,
                effective_weight,
                self.config.session_half_life_mins,
                now,
            );
        }

        let explicit_update = match event_type {
            FeedbackType::Like => Some("liked"),
            FeedbackType::Unlike | FeedbackType::Undislike => Some("none"),
            FeedbackType::Dislike => Some("disliked"),
            _ => None,
        };
        let pos_inc = if event_type.is_positive() { 1i64 } else { 0i64 };
        let neg_inc = if !event_type.is_positive()
            && !matches!(event_type, FeedbackType::Unlike | FeedbackType::Undislike)
        {
            1i64
        } else {
            0i64
        };
        let play_inc = if matches!(
            event_type,
            FeedbackType::Listen50 | FeedbackType::Listen90 | FeedbackType::ManualReplay
        ) {
            1i64
        } else {
            0i64
        };
        let skip_inc = if event_type == FeedbackType::EarlySkip {
            1i64
        } else {
            0i64
        };

        let half_life_secs = self.config.long_term_half_life_days * 86_400.0;

        self.db.with_conn_mut(|conn| {
            let tx = conn.transaction()?;

            let prev: Option<(f64, i64, i64, String, i64)> = {
                let mut stmt = tx.prepare(
                    "SELECT affinity, positive_count, negative_count, explicit_state, last_interacted_at
                     FROM track_preferences WHERE canonical_key = ?1",
                )?;
                let mut rows = stmt.query([&canonical_key])?;
                if let Some(row) = rows.next()? {
                    Some((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
                } else {
                    None
                }
            };

            let (new_aff, new_pos, new_neg, new_explicit) = match prev {
                Some((old_aff, old_pos, old_neg, old_exp, last_ts)) => {
                    let decay = 0.5_f64.powf((now - last_ts).max(0) as f64 / half_life_secs);
                    let mut aff = old_aff * decay + effective_weight;
                    let exp = explicit_update.unwrap_or(old_exp.as_str()).to_string();
                    if exp == "liked" && aff < 2.0 {
                        aff = 2.0 + effective_weight.max(0.0);
                    } else if event_type == FeedbackType::Unlike && old_exp == "liked" {
                        aff = (aff - 2.0).max(0.0);
                    } else if event_type == FeedbackType::Undislike && old_exp == "disliked" {
                        aff = (aff + 2.0).min(0.0);
                    }
                    (aff, old_pos + pos_inc, old_neg + neg_inc, exp)
                }
                None => (
                    effective_weight,
                    pos_inc,
                    neg_inc,
                    explicit_update.unwrap_or("none").to_string(),
                ),
            };
            let total_n = (new_pos + new_neg) as f64;
            let conf = total_n / (total_n + self.config.confidence_k.max(0.5));

            tx.execute(
                "INSERT INTO track_preferences
                    (canonical_key, artist, title, normalized_artist, normalized_title,
                     affinity, confidence, positive_count, negative_count, play_count, skip_count,
                     explicit_state, last_interacted_at, created_at, recording_mbid, artist_mbid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14, ?15)
                 ON CONFLICT(canonical_key) DO UPDATE SET
                    affinity = excluded.affinity,
                    confidence = excluded.confidence,
                    positive_count = excluded.positive_count,
                    negative_count = excluded.negative_count,
                    play_count = track_preferences.play_count + excluded.play_count,
                    skip_count = track_preferences.skip_count + excluded.skip_count,
                    explicit_state = excluded.explicit_state,
                    last_interacted_at = excluded.last_interacted_at,
                    recording_mbid = COALESCE(excluded.recording_mbid, track_preferences.recording_mbid),
                    artist_mbid = COALESCE(excluded.artist_mbid, track_preferences.artist_mbid)",
                params![
                    canonical_key,
                    artist,
                    title,
                    norm_artist,
                    norm_title,
                    new_aff,
                    conf,
                    new_pos,
                    new_neg,
                    play_inc,
                    skip_inc,
                    new_explicit,
                    now,
                    recording_mbid,
                    artist_mbid
                ],
            )?;

            let artist_delta = effective_weight * 0.65;
            let bias_delta = match event_type {
                FeedbackType::MoreLikeThis => 1.5,
                FeedbackType::LessLikeThis => -1.5,
                _ => 0.0,
            };
            let prev_art: Option<(f64, i64, i64, f64, i64)> = {
                let mut stmt = tx.prepare(
                    "SELECT affinity, positive_count, negative_count, more_like_bias, updated_at
                     FROM artist_affinities WHERE normalized_artist = ?1",
                )?;
                let mut rows = stmt.query([&norm_artist])?;
                if let Some(row) = rows.next()? {
                    Some((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
                } else {
                    None
                }
            };
            let (art_aff, art_pos, art_neg, art_bias) = match prev_art {
                Some((a, p, n, b, ts)) => {
                    let decay = 0.5_f64.powf((now - ts).max(0) as f64 / half_life_secs);
                    (
                        a * decay + artist_delta,
                        p + pos_inc,
                        n + neg_inc,
                        b * decay + bias_delta,
                    )
                }
                None => (artist_delta, pos_inc, neg_inc, bias_delta),
            };
            let art_conf = ((art_pos + art_neg) as f64)
                / (((art_pos + art_neg) as f64) + self.config.confidence_k.max(0.5));
            tx.execute(
                "INSERT INTO artist_affinities
                    (normalized_artist, display_name, affinity, confidence, positive_count,
                     negative_count, more_like_bias, updated_at, artist_mbid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(normalized_artist) DO UPDATE SET
                    affinity = excluded.affinity,
                    confidence = excluded.confidence,
                    positive_count = excluded.positive_count,
                    negative_count = excluded.negative_count,
                    more_like_bias = excluded.more_like_bias,
                    updated_at = excluded.updated_at,
                    artist_mbid = COALESCE(excluded.artist_mbid, artist_affinities.artist_mbid)",
                params![
                    norm_artist,
                    artist,
                    art_aff,
                    art_conf,
                    art_pos,
                    art_neg,
                    art_bias,
                    now,
                    artist_mbid
                ],
            )?;

            for (idx, tag) in tags.iter().take(6).enumerate() {
                let norm_t = normalize_tag(tag);
                if norm_t.is_empty() {
                    continue;
                }
                let tag_delta = effective_weight * 0.40 / (1.0 + idx as f64 * 0.35);
                let prev_tag: Option<(f64, i64, i64)> = {
                    let mut stmt = tx.prepare(
                        "SELECT affinity, interaction_count, updated_at
                         FROM tag_affinities WHERE normalized_tag = ?1",
                    )?;
                    let mut rows = stmt.query([&norm_t])?;
                    if let Some(row) = rows.next()? {
                        Some((row.get(0)?, row.get(1)?, row.get(2)?))
                    } else {
                        None
                    }
                };
                let (t_aff, t_cnt) = match prev_tag {
                    Some((a, c, ts)) => {
                        let decay = 0.5_f64.powf((now - ts).max(0) as f64 / half_life_secs);
                        (a * decay + tag_delta, c + 1)
                    }
                    None => (tag_delta, 1),
                };
                let t_conf = (t_cnt as f64) / (t_cnt as f64 + self.config.confidence_k.max(0.5));
                tx.execute(
                    "INSERT INTO tag_affinities
                        (normalized_tag, display_name, affinity, confidence, interaction_count, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(normalized_tag) DO UPDATE SET
                        affinity = excluded.affinity,
                        confidence = excluded.confidence,
                        interaction_count = excluded.interaction_count,
                        updated_at = excluded.updated_at",
                    params![norm_t, tag.trim(), t_aff, t_conf, t_cnt, now],
                )?;
            }

            tx.execute(
                "INSERT INTO feedback_events
                    (canonical_key, artist, title, event_type, raw_weight, effective_weight,
                     actual_listened_ms, duration_ms, discovery_tier, popularity_tier, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    canonical_key,
                    artist,
                    title,
                    event_type.as_str(),
                    raw_weight,
                    effective_weight,
                    actual_listened_ms.map(|v| v as i64),
                    duration_ms.map(|v| v as i64),
                    discovery_tier,
                    popularity_tier.map(|p| p.as_str()),
                    now
                ],
            )?;

            let is_strong_pos = matches!(
                event_type,
                FeedbackType::Like
                    | FeedbackType::ManualReplay
                    | FeedbackType::AddToPlaylist
                    | FeedbackType::Listen90
                    | FeedbackType::MoreLikeThis
            );
            let is_neg = matches!(
                event_type,
                FeedbackType::EarlySkip | FeedbackType::Dislike | FeedbackType::LessLikeThis
            );
            if is_strong_pos || is_neg {
                if let Some(tier) = discovery_tier {
                    update_beta_stat(&tx, &format!("tier:{tier}"), is_strong_pos, now)?;
                }
                if let Some(pop) = popularity_tier {
                    update_beta_stat(&tx, &format!("pop:{}", pop.as_str()), is_strong_pos, now)?;
                }
            }

            tx.commit()?;
            Ok(())
        })
    }

    pub fn get_beta_stats(&self, prefix: &str) -> Result<HashMap<String, (f64, f64)>, AppError> {
        let pattern = format!("{prefix}%");
        self.db.with_conn(|conn| {
            let mut stmt =
                conn.prepare("SELECT key, alpha, beta FROM exploration_stats WHERE key LIKE ?1")?;
            let rows = stmt.query_map([pattern], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (row.get::<_, f64>(1)?, row.get::<_, f64>(2)?),
                ))
            })?;
            let mut out = HashMap::new();
            for r in rows {
                let (k, v) = r?;
                out.insert(k, v);
            }
            Ok(out)
        })
    }

    pub fn profile_stats_summary(&self) -> Result<(usize, usize, usize, usize), AppError> {
        self.db.with_conn(|conn| {
            let liked: i64 = conn.query_row(
                "SELECT COUNT(*) FROM track_preferences WHERE explicit_state = 'liked'",
                [],
                |r| r.get(0),
            )?;
            let disliked: i64 = conn.query_row(
                "SELECT COUNT(*) FROM track_preferences WHERE explicit_state = 'disliked'",
                [],
                |r| r.get(0),
            )?;
            let artists: i64 =
                conn.query_row("SELECT COUNT(*) FROM artist_affinities", [], |r| r.get(0))?;
            let history: i64 =
                conn.query_row("SELECT COUNT(*) FROM listening_history", [], |r| r.get(0))?;
            Ok((
                liked as usize,
                disliked as usize,
                artists as usize,
                history as usize,
            ))
        })
    }
}

fn update_beta_stat(
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    positive: bool,
    now: i64,
) -> Result<(), AppError> {
    let (a_inc, b_inc) = if positive { (1.0, 0.0) } else { (0.0, 1.0) };
    tx.execute(
        "INSERT INTO exploration_stats (key, alpha, beta, updated_at)
         VALUES (?1, 1.0 + ?2, 1.0 + ?3, ?4)
         ON CONFLICT(key) DO UPDATE SET
            alpha = alpha + ?2,
            beta = beta + ?3,
            updated_at = excluded.updated_at",
        params![key, a_inc, b_inc, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_profile_does_not_overwrite_long_term_preference() {
        let db = Database::open_in_memory().unwrap();
        let store = TasteProfileStore::new(db, RadioConfig::default());
        let now = now_epoch();

        for i in 0..4 {
            store
                .apply_feedback_persistence(
                    "Venetian Snares",
                    &format!("Track {i}"),
                    None,
                    None,
                    &["breakcore".to_string(), "idm".to_string()],
                    FeedbackType::Like,
                    5.0,
                    5.0,
                    None,
                    None,
                    None,
                    None,
                    now,
                )
                .unwrap();
        }

        store.reset_session(Some("ambient".to_string()));
        let breakcore_lt = store
            .long_term_tag_affinity(&["breakcore".to_string()], now)
            .unwrap()
            .unwrap();
        let ambient_sess = store
            .session_affinity("Brian Eno", &["ambient".to_string()], now)
            .unwrap();
        assert!(breakcore_lt > 0.65);
        assert!(ambient_sess > 0.65);
        assert!(store
            .long_term_tag_affinity(&["ambient".to_string()], now)
            .unwrap()
            .is_none());
    }

    #[test]
    fn single_accidental_interaction_has_bounded_confidence() {
        let now = 1_700_000_000i64;
        let single_skip = decayed_affinity(-2.0, 1.0, now, 30.0 * 86400.0, 3.0, now);
        assert!(single_skip > 0.40 && single_skip < 0.50);
    }
}
