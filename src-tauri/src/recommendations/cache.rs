use rusqlite::params;

use crate::db::{now_epoch, Database};
use crate::error::AppError;
use crate::recommendations::types::{
    normalize_tag, CandidateChannel, CandidateProvenance, RecommendationCandidate,
};

pub const MAX_API_CACHE_TTL_SECS: u64 = 60 * 60 * 24 * 7;

#[derive(Clone)]
pub struct ResponseCache {
    db: Database,
    default_ttl_secs: u64,
}

impl ResponseCache {
    pub fn new(db: Database, default_ttl_secs: u64) -> Self {
        let bounded = default_ttl_secs.clamp(60, MAX_API_CACHE_TTL_SECS);
        Self {
            db,
            default_ttl_secs: bounded,
        }
    }

    pub fn build_key(endpoint: &str, params: &[(&str, &str)]) -> String {
        let mut sorted: Vec<(&str, &str)> = params
            .iter()
            .copied()
            .filter(|(k, _)| *k != "token" && *k != "authorization")
            .collect();
        sorted.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(b.1)));
        let mut key = String::with_capacity(64);
        key.push_str(endpoint);
        for (k, v) in sorted {
            key.push('|');
            key.push_str(k);
            key.push('=');
            key.push_str(&v.trim().to_lowercase());
        }
        key
    }

    pub fn get(&self, cache_key: &str) -> Result<Option<String>, AppError> {
        let now = now_epoch();
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT payload_json, expires_at FROM api_cache WHERE cache_key = ?1")?;
            let mut rows = stmt.query([cache_key])?;
            if let Some(row) = rows.next()? {
                let payload: String = row.get(0)?;
                let expires_at: i64 = row.get(1)?;
                if expires_at > now {
                    return Ok(Some(payload));
                }
            }
            Ok(None)
        })
    }

    pub fn put(
        &self,
        cache_key: &str,
        endpoint: &str,
        payload_json: &str,
        directive_ttl_secs: Option<u64>,
    ) -> Result<(), AppError> {
        let ttl = match directive_ttl_secs {
            Some(0) => return Ok(()),
            Some(d) => d.min(self.default_ttl_secs).max(60),
            None => self.default_ttl_secs,
        };
        let now = now_epoch();
        let expires_at = now + ttl as i64;
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO api_cache (cache_key, endpoint, payload_json, fetched_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(cache_key) DO UPDATE SET
                   endpoint = excluded.endpoint,
                   payload_json = excluded.payload_json,
                   fetched_at = excluded.fetched_at,
                   expires_at = excluded.expires_at",
                params![cache_key, endpoint, payload_json, now, expires_at],
            )?;
            Ok(())
        })
    }

    pub fn prune_expired(&self) -> Result<usize, AppError> {
        let now = now_epoch();
        self.db.with_conn(|conn| {
            let count = conn.execute("DELETE FROM api_cache WHERE expires_at <= ?1", [now])?;
            Ok(count)
        })
    }

    /// Stores generated candidates locally so offline/outage fallback has
    /// candidates ready, keyed by `(canonical_key, context)` so a track cached
    /// in one genre session cannot leak into another genre's fallback pool.
    pub fn store_candidates(
        &self,
        candidates: &[RecommendationCandidate],
        context: &str,
    ) -> Result<(), AppError> {
        if candidates.is_empty() {
            return Ok(());
        }
        let now = now_epoch();
        let ctx = format!("recording-tags-v2:{}", context.trim().to_lowercase());
        self.db.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO cached_candidates
                        (canonical_key, context, recording_mbid, artist_mbid, candidate_json, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(canonical_key, context) DO UPDATE SET
                        recording_mbid = COALESCE(excluded.recording_mbid, cached_candidates.recording_mbid),
                        artist_mbid = COALESCE(excluded.artist_mbid, cached_candidates.artist_mbid),
                        candidate_json = excluded.candidate_json,
                        updated_at = excluded.updated_at",
                )?;
                for c in candidates.iter().take(80) {
                    if let Ok(json) = serde_json::to_string(c) {
                        stmt.execute(params![
                            c.canonical_key,
                            ctx,
                            c.recording_mbid,
                            c.artist_mbid,
                            json,
                            now
                        ])?;
                    }
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn load_fallback_candidates(
        &self,
        tag_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RecommendationCandidate>, AppError> {
        let filter_lower = tag_filter.map(|s| s.trim().to_lowercase());
        self.db.with_conn(|conn| {
            // When a context is given, only load candidates cached for that
            // exact context (strict genre isolation). Without a context, load
            // the most recent across all contexts.
            let (sql, params): (&str, Vec<String>) = match filter_lower {
                Some(ref f) => (
                    "SELECT candidate_json FROM cached_candidates WHERE context = ?1 ORDER BY updated_at DESC LIMIT ?2",
                    vec![format!("recording-tags-v2:{f}"), ((limit * 3).max(30)).to_string()],
                ),
                None => (
                    "SELECT candidate_json FROM cached_candidates WHERE context LIKE 'recording-tags-v2:%' ORDER BY updated_at DESC LIMIT ?1",
                    vec![((limit * 3).max(30)).to_string()],
                ),
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| row.get::<_, String>(0))?;
            let mut out = Vec::new();
            for r in rows {
                if let Ok(mut cand) = serde_json::from_str::<RecommendationCandidate>(&r?) {
                    // Cached native tracks may be stale/unavailable; force re-resolution.
                    cand.native_track = None;
                    if let Some(ref f) = filter_lower {
                        // Require exact normalized tag evidence for the context.
                        let matches_tag = cand
                            .tags
                            .iter()
                            .any(|t| normalize_tag(t) == *f || normalize_tag(t).contains(f));
                        if !matches_tag {
                            continue;
                        }
                    }
                    cand.provenances = vec![CandidateProvenance {
                        channel: CandidateChannel::CachedFallback,
                        seed_label: tag_filter.unwrap_or("Local Cache").to_string(),
                        hop_distance: 1,
                        calibrated_similarity: 0.60,
                        path: vec!["Cached Discovery".to_string()],
                    }];
                    out.push(cand);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
            Ok(out)
        })
    }
}

pub fn parse_cache_control_ttl(header_value: Option<&str>) -> Option<u64> {
    let raw = header_value?;
    let lower = raw.to_lowercase();
    if lower.contains("no-store") || lower.contains("no-cache") {
        return Some(0);
    }
    for part in lower.split(',') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("max-age=") {
            if let Ok(secs) = val.trim().parse::<u64>() {
                return Some(secs);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::types::{DiscoveryTier, RecommendationCandidate};

    #[test]
    fn cache_key_normalizes_and_excludes_tokens() {
        let k1 = ResponseCache::build_key(
            "lb-radio/tags",
            &[("tag", "Breakcore"), ("count", "20"), ("token", "SECRET")],
        );
        let k2 =
            ResponseCache::build_key("lb-radio/tags", &[("count", "20"), ("tag", " breakcore ")]);
        assert_eq!(k1, k2);
        assert!(!k1.contains("SECRET"));
    }

    #[test]
    fn fallback_candidates_round_trip() {
        let db = Database::open_in_memory().unwrap();
        let cache = ResponseCache::new(db, 3600);
        let cand = RecommendationCandidate {
            canonical_key: "venetian snares::duffy".to_string(),
            recording_mbid: Some("685f4e9b-6b05-47ca-ba97-4b50dd9985e3".to_string()),
            artist_mbid: Some("56abaa47-0101-463b-b37e-e961136fec39".to_string()),
            artist: "Venetian Snares".to_string(),
            title: "Duffy".to_string(),
            normalized_artist: "venetian snares".to_string(),
            normalized_title: "duffy".to_string(),
            duration_ms: Some(375_360),
            total_listen_count: Some(25_363),
            total_user_count: Some(6_003),
            catalog_rank: Some(1),
            tags: vec!["breakcore".to_string()],
            related_artists: vec![],
            related_recordings: vec![],
            provenances: vec![],
            tier: DiscoveryTier::Close,
            native_track: None,
        };
        cache.store_candidates(&[cand], "breakcore").unwrap();
        let loaded = cache
            .load_fallback_candidates(Some("breakcore"), 10)
            .unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].artist, "Venetian Snares");
    }
}
