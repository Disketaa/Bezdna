use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use tokio::sync::{Mutex, Semaphore};

use crate::config::ListenBrainzConfig;
use crate::error::AppError;
use crate::http_pool::HttpPool;
use crate::recommendations::cache::{parse_cache_control_ttl, ResponseCache};
use crate::recommendations::types::{
    recording_identity_matches, LbRadioMode, ProviderArtistRadioItem, ProviderArtistSim,
    ProviderGenreMeta, ProviderPopularity, ProviderRecordingMeta, ProviderRecordingSim,
    ProviderTagRecording, ProviderTagSim, RecommendationProvider,
};

const USER_AGENT: &str = concat!(
    "Bezdna/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/Disketaa/Bezdna)"
);
const LABS_SIMILAR_ARTISTS_ALGO: &str =
    "session_based_days_1800_session_300_contribution_3_threshold_10_limit_100_filter_True_skip_30";
const LABS_SIMILAR_RECORDINGS_ALGO: &str =
    "session_based_days_7500_session_300_contribution_5_threshold_15_limit_50_skip_30_top_n_listeners_1000";

#[derive(Clone)]
pub struct ListenBrainzClient {
    http: reqwest::Client,
    config: ListenBrainzConfig,
    user_token: Option<String>,
    cache: ResponseCache,
    semaphore: Arc<Semaphore>,
    lb_rate_until: Arc<Mutex<Instant>>,
    mb_rate_gate: Arc<Mutex<Instant>>,
    network_cooldown_until: Arc<Mutex<Instant>>,
}

impl ListenBrainzClient {
    pub fn new(
        pool: &HttpPool,
        config: ListenBrainzConfig,
        user_token: Option<String>,
        cache: ResponseCache,
    ) -> Self {
        let max_conc = config.max_concurrency.clamp(1, 12);
        let past = Instant::now() - Duration::from_secs(10);
        Self {
            http: pool.client().clone(),
            config,
            user_token: user_token
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty()),
            cache,
            semaphore: Arc::new(Semaphore::new(max_conc)),
            lb_rate_until: Arc::new(Mutex::new(past)),
            mb_rate_gate: Arc::new(Mutex::new(past)),
            network_cooldown_until: Arc::new(Mutex::new(past)),
        }
    }

    pub fn has_token(&self) -> bool {
        self.user_token.is_some()
    }

    pub fn token_hint(&self) -> Option<String> {
        self.user_token.as_ref().map(|t| {
            let chars: Vec<char> = t.chars().collect();
            if chars.len() <= 8 {
                "****".to_string()
            } else {
                let p: String = chars[..4].iter().collect();
                let s: String = chars[chars.len() - 4..].iter().collect();
                format!("{p}••••{s}")
            }
        })
    }

    fn redact_secret(&self, msg: &str) -> String {
        match &self.user_token {
            Some(tok) if !tok.is_empty() => msg.replace(tok, "[REDACTED]"),
            _ => msg.to_string(),
        }
    }

    async fn wait_lb_rate_window(&self, cancel: &Arc<AtomicBool>) -> Result<(), AppError> {
        let wait_for = {
            let guard = self.lb_rate_until.lock().await;
            let now = Instant::now();
            if *guard > now {
                Some(*guard - now)
            } else {
                None
            }
        };
        if let Some(dur) = wait_for {
            if cancel.load(Ordering::Acquire) {
                return Err(AppError::Recommendation("request cancelled".to_string()));
            }
            tokio::time::sleep(dur.min(Duration::from_secs(5))).await;
        }
        Ok(())
    }

    async fn wait_mb_rate_limit(&self, cancel: &Arc<AtomicBool>) -> Result<(), AppError> {
        let min_interval = Duration::from_millis(1100);
        let sleep_dur = {
            let mut last = self.mb_rate_gate.lock().await;
            let now = Instant::now();
            let next = *last + min_interval;
            if next > now {
                *last = next;
                Some(next - now)
            } else {
                *last = now;
                None
            }
        };
        if let Some(d) = sleep_dur {
            if cancel.load(Ordering::Acquire) {
                return Err(AppError::Recommendation("request cancelled".to_string()));
            }
            tokio::time::sleep(d).await;
        }
        Ok(())
    }

    async fn update_rate_headers(&self, headers: &reqwest::header::HeaderMap) {
        let rem = headers
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let reset_in = headers
            .get("x-ratelimit-reset-in")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());

        if rem.is_some_and(|r| r <= 1) {
            let secs = reset_in.unwrap_or(1).clamp(1, 5);
            let mut guard = self.lb_rate_until.lock().await;
            let target = Instant::now() + Duration::from_secs(secs);
            if target > *guard {
                *guard = target;
            }
        }
    }

    fn backoff_duration(&self, attempt: u32) -> Duration {
        let base = self.config.base_backoff_ms.clamp(50, 10_000);
        let mult = 1u64.checked_shl(attempt.min(5)).unwrap_or(32);
        Duration::from_millis((base * mult).min(12_000))
    }

    async fn lookup_lb_metadata(
        &self,
        artist: &str,
        title: &str,
        include_tags: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Option<(
        Option<String>,
        Option<String>,
        String,
        String,
        Option<u64>,
        Vec<String>,
        &'static str,
    )> {
        if !self.has_token() {
            return None;
        }
        let url = format!(
            "{}/1/metadata/lookup/",
            self.config.api_url.trim_end_matches('/')
        );
        let mut query = vec![
            ("artist_name", artist),
            ("recording_name", title),
            ("metadata", "true"),
        ];
        if include_tags {
            query.push(("inc", "tag"));
        }
        let val = self
            .request_json("metadata/lookup", &url, &query, None, true, false, cancel)
            .await
            .ok()?;

        let rec_mbid = val
            .get("recording_mbid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let artist_mbid = val
            .get("artist_mbids")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let resolved_artist = val
            .get("artist_credit_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let resolved_title = val
            .get("recording_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let duration_ms = val
            .get("recording_length")
            .or_else(|| val.get("duration_ms"))
            .and_then(serde_json::Value::as_u64)
            .filter(|&duration| duration > 0);

        if !recording_identity_matches(artist, title, &resolved_artist, &resolved_title) {
            return None;
        }

        let mut tags = Vec::new();
        let mut tag_source = "listenbrainz";
        if include_tags {
            if let Some(block) = val
                .get("metadata")
                .and_then(|v| v.get("tag"))
                .and_then(|v| serde_json::from_value::<MetaTagBlock>(v.clone()).ok())
            {
                for (group, source) in [
                    (&block.recording, "listenbrainz"),
                    (&block.release_group, "listenbrainz_release_group"),
                    (&block.artist, "listenbrainz_artist"),
                ] {
                    for entry in group {
                        push_unique(&mut tags, &entry.tag);
                    }
                    if !tags.is_empty() {
                        tag_source = source;
                        break;
                    }
                }
            }
        }

        Some((
            rec_mbid,
            artist_mbid,
            resolved_artist,
            resolved_title,
            duration_ms,
            tags,
            tag_source,
        ))
    }

    async fn search_mb_recordings(
        &self,
        artist: &str,
        title: &str,
        limit: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<MbRecordingSearchResponse, AppError> {
        let q = format!(
            "recording:\"{}\" AND artist:\"{}\"",
            title.replace('"', ""),
            artist.replace('"', "")
        );
        let url = format!(
            "{}/recording/",
            self.config.musicbrainz_url.trim_end_matches('/')
        );
        let query = [("query", q.as_str()), ("limit", limit), ("fmt", "json")];
        let val = self
            .request_json(
                "mb/recording-search",
                &url,
                &query,
                None,
                false,
                true,
                cancel,
            )
            .await?;
        Ok(serde_json::from_value(val).unwrap_or_default())
    }

    #[allow(clippy::too_many_arguments)]
    async fn request_json(
        &self,
        cache_endpoint: &str,
        url: &str,
        query: &[(&str, &str)],
        post_body: Option<&Value>,
        send_auth: bool,
        is_musicbrainz: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Value, AppError> {
        if cancel.load(Ordering::Acquire) {
            return Err(AppError::Recommendation("request cancelled".to_string()));
        }

        let mut cache_params: Vec<(&str, &str)> = query.to_vec();
        cache_params.push(("url", url));
        let body_str = post_body.map(|b| b.to_string());
        if let Some(ref bs) = body_str {
            cache_params.push(("body", bs.as_str()));
        }
        let cache_key = ResponseCache::build_key(cache_endpoint, &cache_params);
        if let Ok(Some(cached)) = self.cache.get(&cache_key) {
            if let Ok(val) = serde_json::from_str::<Value>(&cached) {
                return Ok(val);
            }
        }

        if *self.network_cooldown_until.lock().await > Instant::now() {
            return Err(AppError::Other(
                "external metadata host in cooldown after network error".to_string(),
            ));
        }

        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| AppError::Other("listenbrainz semaphore closed".to_string()))?;

        let max_retries = self.config.max_retries.min(4);
        let mut attempt = 0u32;

        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(AppError::Recommendation("request cancelled".to_string()));
            }
            if is_musicbrainz {
                self.wait_mb_rate_limit(cancel).await?;
            } else {
                self.wait_lb_rate_window(cancel).await?;
            }

            let mut parsed = url::Url::parse(url)
                .map_err(|err| AppError::Config(format!("invalid url: {err}")))?;
            if !query.is_empty() {
                let mut pairs = parsed.query_pairs_mut();
                for (k, v) in query {
                    pairs.append_pair(k, v);
                }
            }

            let mut req = if let Some(body) = post_body {
                self.http.post(parsed).json(body)
            } else {
                self.http.get(parsed)
            };
            req = req
                .header(reqwest::header::USER_AGENT, USER_AGENT)
                .header(reqwest::header::ACCEPT, "application/json");
            if send_auth {
                if let Some(ref tok) = self.user_token {
                    req = req.header(reqwest::header::AUTHORIZATION, format!("Token {tok}"));
                }
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if !is_musicbrainz {
                        self.update_rate_headers(resp.headers()).await;
                    }
                    let cache_ctrl = resp
                        .headers()
                        .get(reqwest::header::CACHE_CONTROL)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);

                    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
                    {
                        if attempt < max_retries {
                            let retry_after = resp
                                .headers()
                                .get("x-ratelimit-reset-in")
                                .or_else(|| resp.headers().get(reqwest::header::RETRY_AFTER))
                                .and_then(|v| v.to_str().ok())
                                .and_then(|s| s.trim().parse::<u64>().ok())
                                .map(|s| Duration::from_secs(s.clamp(1, 8)));
                            let delay =
                                retry_after.unwrap_or_else(|| self.backoff_duration(attempt));
                            tracing::warn!(
                                endpoint = cache_endpoint,
                                status = status.as_u16(),
                                attempt,
                                "transient upstream status; backing off"
                            );
                            attempt += 1;
                            tokio::time::sleep(delay).await;
                            continue;
                        }
                        let msg = format!("HTTP {}", status.as_u16());
                        return Err(if is_musicbrainz {
                            AppError::MusicBrainz {
                                code: status.as_u16() as i64,
                                message: msg,
                            }
                        } else {
                            AppError::ListenBrainz {
                                code: status.as_u16() as i64,
                                message: msg,
                            }
                        });
                    }

                    let body = resp.text().await.map_err(|err| {
                        AppError::Other(self.redact_secret(&format!("response body: {err}")))
                    })?;

                    if !status.is_success() {
                        let err_msg = serde_json::from_str::<Value>(&body)
                            .ok()
                            .and_then(|v| {
                                v.get("error").and_then(|e| e.as_str()).map(str::to_string)
                            })
                            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
                        let safe_msg = self.redact_secret(&err_msg);
                        return Err(if is_musicbrainz {
                            AppError::MusicBrainz {
                                code: status.as_u16() as i64,
                                message: safe_msg,
                            }
                        } else {
                            AppError::ListenBrainz {
                                code: status.as_u16() as i64,
                                message: safe_msg,
                            }
                        });
                    }

                    let val: Value = serde_json::from_str(&body)
                        .map_err(|err| AppError::Other(format!("invalid json: {err}")))?;
                    let directive_ttl = parse_cache_control_ttl(cache_ctrl.as_deref());
                    let _ = self
                        .cache
                        .put(&cache_key, cache_endpoint, &body, directive_ttl);
                    return Ok(val);
                }
                Err(err) => {
                    if attempt < max_retries && !cancel.load(Ordering::Acquire) {
                        let delay = self.backoff_duration(attempt);
                        tracing::debug!(
                            endpoint = cache_endpoint,
                            attempt,
                            error = %self.redact_secret(&err.to_string()),
                            "network error; backing off"
                        );
                        attempt += 1;
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    let mut cooldown = self.network_cooldown_until.lock().await;
                    if *cooldown <= Instant::now() {
                        *cooldown = Instant::now() + Duration::from_secs(300);
                        tracing::warn!(
                            endpoint = cache_endpoint,
                            "network unreachable; pausing external metadata lookups for 300s"
                        );
                    }
                    return Err(AppError::Other(
                        self.redact_secret(&format!("request failed: {err}")),
                    ));
                }
            }
        }
    }
}

#[async_trait]
impl RecommendationProvider for ListenBrainzClient {
    fn name(&self) -> &'static str {
        "listenbrainz"
    }

    fn has_optional_auth(&self) -> bool {
        self.has_token()
    }

    async fn tag_radio_recordings(
        &self,
        tags: &[String],
        pop_begin: u8,
        pop_end: u8,
        count: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderTagRecording>, AppError> {
        if tags.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/1/lb-radio/tags",
            self.config.api_url.trim_end_matches('/')
        );
        let pb = pop_begin.min(100).to_string();
        let pe = pop_end.clamp(pop_begin, 100).to_string();
        let cnt = count.clamp(1, 100).to_string();
        let mut query: Vec<(&str, &str)> = Vec::with_capacity(tags.len() + 4);
        for t in tags {
            query.push(("tag", t.as_str()));
        }
        if tags.len() > 1 {
            query.push(("operator", "OR"));
        }
        query.push(("pop_begin", &pb));
        query.push(("pop_end", &pe));
        query.push(("count", &cnt));

        let val = self
            .request_json("lb-radio/tags", &url, &query, None, false, false, cancel)
            .await?;
        let rows: Vec<LbTagRadioRow> = serde_json::from_value(val).unwrap_or_default();
        Ok(rows
            .into_iter()
            .filter(|r| !r.recording_mbid.is_empty())
            .map(|r| ProviderTagRecording {
                recording_mbid: r.recording_mbid,
                percent: r.percent,
                source: r.source,
                tag_count: r.tag_count,
            })
            .collect())
    }

    async fn artist_radio_recordings(
        &self,
        artist_mbid: &str,
        mode: LbRadioMode,
        max_similar_artists: usize,
        max_recordings_per_artist: usize,
        pop_begin: u8,
        pop_end: u8,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderArtistRadioItem>, AppError> {
        let url = format!(
            "{}/1/lb-radio/artist/{}",
            self.config.api_url.trim_end_matches('/'),
            urlencoding::encode(artist_mbid)
        );
        let msa = max_similar_artists.clamp(1, 25).to_string();
        let mrpa = max_recordings_per_artist.clamp(1, 20).to_string();
        let pb = pop_begin.min(100).to_string();
        let pe = pop_end.clamp(pop_begin, 100).to_string();
        let query = [
            ("mode", mode.as_str()),
            ("max_similar_artists", msa.as_str()),
            ("max_recordings_per_artist", mrpa.as_str()),
            ("pop_begin", pb.as_str()),
            ("pop_end", pe.as_str()),
        ];

        let val = self
            .request_json("lb-radio/artist", &url, &query, None, false, false, cancel)
            .await?;
        let map: HashMap<String, Vec<LbArtistRadioRow>> =
            serde_json::from_value(val).unwrap_or_default();
        let mut out = Vec::new();
        for (_k, entries) in map {
            for e in entries {
                if !e.recording_mbid.is_empty() {
                    out.push(ProviderArtistRadioItem {
                        recording_mbid: e.recording_mbid,
                        similar_artist_mbid: e.similar_artist_mbid,
                        similar_artist_name: e.similar_artist_name,
                        total_listen_count: e.total_listen_count,
                    });
                }
            }
        }
        Ok(out)
    }

    async fn similar_artists(
        &self,
        artist_mbid: &str,
        limit: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderArtistSim>, AppError> {
        if !self.config.enable_labs_endpoints {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/similar-artists/json",
            self.config.labs_url.trim_end_matches('/')
        );
        let query = [
            ("artist_mbids", artist_mbid),
            ("algorithm", LABS_SIMILAR_ARTISTS_ALGO),
        ];
        let val = self
            .request_json(
                "labs/similar-artists",
                &url,
                &query,
                None,
                false,
                false,
                cancel,
            )
            .await?;
        let rows: Vec<LabsSimilarArtistRow> = serde_json::from_value(val).unwrap_or_default();
        Ok(rows
            .into_iter()
            .filter(|a| !a.artist_mbid.is_empty() && !a.name.trim().is_empty())
            .take(limit.clamp(1, 50))
            .map(|a| ProviderArtistSim {
                artist_mbid: a.artist_mbid,
                name: a.name,
                score: a.score,
            })
            .collect())
    }

    async fn similar_recordings(
        &self,
        recording_mbid: &str,
        limit: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingSim>, AppError> {
        if !self.config.enable_labs_endpoints {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/similar-recordings/json",
            self.config.labs_url.trim_end_matches('/')
        );
        let query = [
            ("recording_mbids", recording_mbid),
            ("algorithm", LABS_SIMILAR_RECORDINGS_ALGO),
        ];
        let val = self
            .request_json(
                "labs/similar-recordings",
                &url,
                &query,
                None,
                false,
                false,
                cancel,
            )
            .await?;
        let rows: Vec<LabsSimilarRecordingRow> = serde_json::from_value(val).unwrap_or_default();
        Ok(rows
            .into_iter()
            .filter(|r| !r.recording_mbid.is_empty())
            .take(limit.clamp(1, 50))
            .map(|r| ProviderRecordingSim {
                recording_mbid: r.recording_mbid,
                artist: r.artist_credit_name,
                title: r.recording_name,
                score: r.score.unwrap_or(1.0),
            })
            .collect())
    }

    async fn similar_tags(
        &self,
        tag: &str,
        limit: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderTagSim>, AppError> {
        if !self.config.enable_labs_endpoints {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/tag-similarity/json",
            self.config.labs_url.trim_end_matches('/')
        );
        let query = [("tag", tag)];
        let val = self
            .request_json(
                "labs/tag-similarity",
                &url,
                &query,
                None,
                false,
                false,
                cancel,
            )
            .await?;
        let rows: Vec<LabsTagSimRow> = serde_json::from_value(val).unwrap_or_default();
        Ok(rows
            .into_iter()
            .filter(|t| !t.similar_tag.trim().is_empty())
            .take(limit.clamp(1, 40))
            .map(|t| ProviderTagSim {
                tag: t.similar_tag,
                count: t.count,
            })
            .collect())
    }

    async fn recording_metadata_batch(
        &self,
        recording_mbids: &[String],
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError> {
        if recording_mbids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/1/metadata/recording/",
            self.config.api_url.trim_end_matches('/')
        );
        let mut results = Vec::with_capacity(recording_mbids.len());
        for chunk in recording_mbids.chunks(25) {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let joined = chunk.join(",");
            let query = [
                ("recording_mbids", joined.as_str()),
                ("inc", "artist tag release"),
            ];
            let val = self
                .request_json(
                    "metadata/recording",
                    &url,
                    &query,
                    None,
                    false,
                    false,
                    cancel,
                )
                .await?;
            let map: HashMap<String, MetadataRecordingEntry> =
                serde_json::from_value(val).unwrap_or_default();
            for mbid in chunk {
                if let Some(entry) = map.get(mbid) {
                    let artist = entry.artist.name.trim().to_string();
                    let title = entry.recording.name.trim().to_string();
                    if artist.is_empty() || title.is_empty() {
                        continue;
                    }
                    let artist_mbid = entry
                        .artist
                        .artists
                        .first()
                        .map(|a| a.artist_mbid.clone())
                        .filter(|s| !s.is_empty());
                    let mut tags = Vec::new();
                    for t in entry.tag.recording.iter() {
                        let clean = t.tag.trim();
                        if !clean.is_empty()
                            && !tags.iter().any(|x: &String| x.eq_ignore_ascii_case(clean))
                        {
                            tags.push(clean.to_string());
                        }
                    }
                    results.push(ProviderRecordingMeta {
                        recording_mbid: Some(mbid.clone()),
                        artist_mbid,
                        artist,
                        title,
                        duration_ms: entry.recording.length.filter(|&l| l > 0),
                        release_year: entry.release.as_ref().and_then(|r| r.year),
                        tags,
                        total_listen_count: None,
                        total_user_count: None,
                        catalog_rank: None,
                    });
                }
            }
        }
        Ok(results)
    }

    async fn recording_popularity_batch(
        &self,
        recording_mbids: &[String],
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderPopularity>, AppError> {
        if recording_mbids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/1/popularity/recording",
            self.config.api_url.trim_end_matches('/')
        );
        let mut out = Vec::new();
        for chunk in recording_mbids.chunks(50) {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let body = serde_json::json!({ "recording_mbids": chunk });
            let val = self
                .request_json(
                    "popularity/recording",
                    &url,
                    &[],
                    Some(&body),
                    false,
                    false,
                    cancel,
                )
                .await?;
            let rows: Vec<PopularityRecordingRow> = serde_json::from_value(val).unwrap_or_default();
            for r in rows {
                if !r.recording_mbid.is_empty() {
                    out.push(ProviderPopularity {
                        mbid: r.recording_mbid,
                        total_listen_count: r.total_listen_count,
                        total_user_count: r.total_user_count,
                    });
                }
            }
        }
        Ok(out)
    }

    async fn resolve_artist_mbid(
        &self,
        artist: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<(String, String)>, AppError> {
        let q = format!("artist:\"{}\"", artist.replace('"', ""));
        let url = format!(
            "{}/artist/",
            self.config.musicbrainz_url.trim_end_matches('/')
        );
        let query = [("query", q.as_str()), ("limit", "5"), ("fmt", "json")];
        let val = self
            .request_json("mb/artist-search", &url, &query, None, false, true, cancel)
            .await?;
        let parsed: MbArtistSearchResponse = serde_json::from_value(val).unwrap_or_default();
        Ok(parsed
            .artists
            .into_iter()
            .find(|a| !a.id.is_empty() && !a.name.trim().is_empty())
            .map(|a| (a.id, a.name)))
    }

    async fn resolve_recording_mbid(
        &self,
        artist: &str,
        title: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<ProviderRecordingMeta>, AppError> {
        // Prefer ListenBrainz metadata/lookup when optional user token is available
        if let Some((Some(rec_mbid), art_mbid, art, tit, _, _, _)) =
            self.lookup_lb_metadata(artist, title, false, cancel).await
        {
            return Ok(Some(ProviderRecordingMeta {
                recording_mbid: Some(rec_mbid),
                artist_mbid: art_mbid,
                artist: art,
                title: tit,
                duration_ms: None,
                release_year: None,
                tags: Vec::new(),
                total_listen_count: None,
                total_user_count: None,
                catalog_rank: None,
            }));
        }

        // Fallback to MusicBrainz recording search (works without token)
        let parsed = self
            .search_mb_recordings(artist, title, "5", cancel)
            .await?;
        Ok(parsed.recordings.into_iter().find_map(|r| {
            let ac = r.artist_credit.first();
            let art = ac
                .map(|c| {
                    if c.name.is_empty() {
                        c.artist.name.clone()
                    } else {
                        c.name.clone()
                    }
                })
                .unwrap_or_default();
            let art_mbid = ac.map(|c| c.artist.id.clone()).filter(|s| !s.is_empty());
            (!r.id.is_empty() && recording_identity_matches(artist, title, &art, &r.title))
                .then_some(ProviderRecordingMeta {
                    recording_mbid: Some(r.id),
                    artist_mbid: art_mbid,
                    artist: art,
                    title: r.title,
                    duration_ms: r.length.filter(|&l| l > 0),
                    release_year: None,
                    tags: Vec::new(),
                    total_listen_count: None,
                    total_user_count: None,
                    catalog_rank: None,
                })
        }))
    }

    async fn browse_artist_recordings(
        &self,
        artist_mbid: &str,
        artist_name: &str,
        limit: usize,
        offset: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError> {
        let url = format!(
            "{}/recording/",
            self.config.musicbrainz_url.trim_end_matches('/')
        );
        let lim = limit.clamp(1, 50).to_string();
        let off = offset.to_string();
        let query = [
            ("artist", artist_mbid),
            ("limit", lim.as_str()),
            ("offset", off.as_str()),
            ("fmt", "json"),
        ];
        let val = self
            .request_json(
                "mb/artist-recordings",
                &url,
                &query,
                None,
                false,
                true,
                cancel,
            )
            .await?;
        let parsed: MbRecordingSearchResponse = serde_json::from_value(val).unwrap_or_default();
        Ok(parsed
            .recordings
            .into_iter()
            .enumerate()
            .filter(|(_, r)| !r.id.is_empty() && !r.title.trim().is_empty())
            .map(|(idx, r)| ProviderRecordingMeta {
                recording_mbid: Some(r.id),
                artist_mbid: Some(artist_mbid.to_string()),
                artist: artist_name.to_string(),
                title: r.title,
                duration_ms: r.length.filter(|&l| l > 0),
                release_year: None,
                tags: Vec::new(),
                total_listen_count: None,
                total_user_count: None,
                catalog_rank: Some(offset + idx + 1),
            })
            .collect())
    }

    async fn explore_lb_radio_prompt(
        &self,
        prompt: &str,
        mode: LbRadioMode,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<ProviderRecordingMeta>, AppError> {
        if !self.has_token() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/1/explore/lb-radio",
            self.config.api_url.trim_end_matches('/')
        );
        let query = [("prompt", prompt), ("mode", mode.as_str())];
        let val = self
            .request_json("explore/lb-radio", &url, &query, None, true, false, cancel)
            .await?;
        let parsed: ExploreLbRadioEnvelope = serde_json::from_value(val).unwrap_or_default();
        Ok(parsed
            .payload
            .jspf
            .playlist
            .track
            .into_iter()
            .enumerate()
            .filter(|(_, t)| !t.title.trim().is_empty() && !t.creator.trim().is_empty())
            .map(|(idx, t)| {
                let rec_mbid = t
                    .identifier
                    .into_iter()
                    .find_map(|id| id.rsplit('/').next().map(str::to_string))
                    .filter(|s| s.len() == 36);
                ProviderRecordingMeta {
                    recording_mbid: rec_mbid,
                    artist_mbid: None,
                    artist: t.creator,
                    title: t.title,
                    duration_ms: t.duration.filter(|&d| d > 0),
                    release_year: None,
                    tags: Vec::new(),
                    total_listen_count: None,
                    total_user_count: None,
                    catalog_rank: Some(idx + 1),
                }
            })
            .collect())
    }

    async fn genre_metadata(
        &self,
        artist: &str,
        title: &str,
        duration_ms: Option<u64>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<ProviderGenreMeta>, AppError> {
        // Resolve through ListenBrainz when available, but verify the recording
        // against MusicBrainz before accepting tags for a duration-qualified track.
        let mut known_mbid: Option<String> = None;
        let mut lb_tags = Vec::new();
        let mut lb_source = "listenbrainz";
        if let Some((Some(id), _, _, _, lb_duration, tags, source)) =
            self.lookup_lb_metadata(artist, title, true, cancel).await
        {
            known_mbid = Some(id);
            if tags_have_compatible_duration(duration_ms, lb_duration) && !tags.is_empty() {
                // Recording- and release-group-level tags are specific
                // enough to trust immediately. Artist-level tags are a
                // weak fallback: keep them, but still ask MusicBrainz
                // for a more precise recording-level genre.
                if source != "listenbrainz_artist" {
                    return Ok(Some(ProviderGenreMeta {
                        recording_mbid: known_mbid,
                        duration_ms: lb_duration,
                        tags,
                        source,
                    }));
                }
                lb_tags = tags;
                lb_source = source;
            }
        }

        // MusicBrainz fallback: use the resolved MBID or search by identity.
        let rec_id = match known_mbid {
            Some(id) => id,
            None => {
                let parsed = self
                    .search_mb_recordings(artist, title, "5", cancel)
                    .await?;
                let Some(rec) = parsed.recordings.into_iter().find(|r| {
                    recording_artist_name(r).is_some_and(|name| {
                        recording_identity_matches(artist, title, name, &r.title)
                    }) && tags_have_compatible_duration(duration_ms, r.length)
                }) else {
                    return Ok(None);
                };
                if rec.id.is_empty() {
                    return Ok(None);
                }
                rec.id
            }
        };

        let lookup_url = format!(
            "{}/recording/{}",
            self.config.musicbrainz_url.trim_end_matches('/'),
            urlencoding::encode(&rec_id)
        );
        let lookup_query = [("inc", "genres+tags+artist-credits"), ("fmt", "json")];
        let lookup_val = self
            .request_json(
                "mb/recording-lookup",
                &lookup_url,
                &lookup_query,
                None,
                false,
                true,
                cancel,
            )
            .await?;

        let actual_title = lookup_val
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let actual_artist = lookup_val
            .get("artist-credit")
            .and_then(serde_json::Value::as_array)
            .and_then(|credits| credits.first())
            .and_then(|credit| {
                credit
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .filter(|name| !name.is_empty())
                    .or_else(|| credit.get("artist")?.get("name")?.as_str())
            })
            .unwrap_or("");
        let actual_duration = lookup_val
            .get("length")
            .and_then(serde_json::Value::as_u64)
            .filter(|&duration| duration > 0);
        if !recording_identity_matches(artist, title, actual_artist, actual_title)
            || !tags_have_compatible_duration(duration_ms, actual_duration)
        {
            return Ok(None);
        }

        let mut tags = extract_mb_genres_and_tags(&lookup_val);
        let mut source = "musicbrainz";
        let artist_mbid = lookup_val
            .get("artist-credit")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("artist"))
            .and_then(|a| a.get("id"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Many MusicBrainz recordings lack recording-level tags while the artist carries genre tags.
        if !has_verified_genre_tags(&tags) {
            if let Some(ref ambid) = artist_mbid {
                let artist_url = format!(
                    "{}/artist/{}",
                    self.config.musicbrainz_url.trim_end_matches('/'),
                    urlencoding::encode(ambid)
                );
                let artist_query = [("inc", "genres+tags"), ("fmt", "json")];
                if let Ok(artist_val) = self
                    .request_json(
                        "mb/artist-lookup",
                        &artist_url,
                        &artist_query,
                        None,
                        false,
                        true,
                        cancel,
                    )
                    .await
                {
                    crate::genre::merge_raw_tags(
                        &mut tags,
                        &extract_mb_genres_and_tags(&artist_val),
                    );
                    source = "musicbrainz_artist";
                }
            }
        }

        // Only use weakly-attributed ListenBrainz artist tags when neither the
        // recording nor the MusicBrainz artist supplied anything better.
        if !has_verified_genre_tags(&tags) && !lb_tags.is_empty() {
            crate::genre::merge_raw_tags(&mut tags, &lb_tags);
            source = lb_source;
        }

        Ok(Some(ProviderGenreMeta {
            recording_mbid: Some(rec_id),
            duration_ms: actual_duration,
            tags,
            source,
        }))
    }
}

fn has_verified_genre_tags(tags: &[String]) -> bool {
    tags.iter()
        .any(|tag| crate::recommendations::intelligence::genre::classify_genre(tag).is_some())
}

fn extract_mb_genres_and_tags(val: &Value) -> Vec<String> {
    let mut tags = Vec::new();
    for field in ["genres", "tags"] {
        if let Some(arr) = val.get(field).and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(name) = item.get("name").and_then(|v| v.as_str()) {
                    push_unique(&mut tags, name);
                }
            }
        }
    }
    tags
}

fn tags_have_compatible_duration(expected: Option<u64>, actual: Option<u64>) -> bool {
    match (
        expected.filter(|&duration| duration > 0),
        actual.filter(|&duration| duration > 0),
    ) {
        (Some(_), None) => false,
        (expected, actual) => {
            crate::recommendations::matching::durations_compatible(expected, actual)
        }
    }
}

fn recording_artist_name(recording: &MbRecordingItem) -> Option<&str> {
    let credit = recording.artist_credit.first()?;
    if credit.name.is_empty() {
        Some(&credit.artist.name)
    } else {
        Some(&credit.name)
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return;
    }
    if !list.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
        list.push(trimmed.to_string());
    }
}

// --- Typed response models ---

#[derive(Debug, Deserialize)]
struct LbTagRadioRow {
    #[serde(default)]
    recording_mbid: String,
    #[serde(default)]
    percent: f64,
    #[serde(default)]
    source: String,
    #[serde(default)]
    tag_count: u64,
}

#[derive(Debug, Deserialize)]
struct LbArtistRadioRow {
    #[serde(default)]
    recording_mbid: String,
    #[serde(default)]
    similar_artist_mbid: String,
    #[serde(default)]
    similar_artist_name: String,
    #[serde(default)]
    total_listen_count: u64,
}

#[derive(Debug, Deserialize)]
struct LabsSimilarArtistRow {
    #[serde(default)]
    artist_mbid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    score: f64,
}

#[derive(Debug, Deserialize)]
struct LabsSimilarRecordingRow {
    #[serde(default)]
    recording_mbid: String,
    #[serde(default)]
    recording_name: Option<String>,
    #[serde(default)]
    artist_credit_name: Option<String>,
    #[serde(default)]
    score: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct LabsTagSimRow {
    #[serde(default)]
    similar_tag: String,
    #[serde(default)]
    count: u64,
}

#[derive(Debug, Default, Deserialize)]
struct MetadataRecordingEntry {
    #[serde(default)]
    artist: MetaArtistBlock,
    #[serde(default)]
    recording: MetaRecordingBlock,
    #[serde(default)]
    release: Option<MetaReleaseBlock>,
    #[serde(default)]
    tag: MetaTagBlock,
}

#[derive(Debug, Default, Deserialize)]
struct MetaArtistBlock {
    #[serde(default)]
    name: String,
    #[serde(default)]
    artists: Vec<MetaArtistItem>,
}

#[derive(Debug, Default, Deserialize)]
struct MetaArtistItem {
    #[serde(default)]
    artist_mbid: String,
}

#[derive(Debug, Default, Deserialize)]
struct MetaRecordingBlock {
    #[serde(default)]
    name: String,
    #[serde(default)]
    length: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct MetaReleaseBlock {
    #[serde(default)]
    year: Option<i32>,
}

#[derive(Debug, Default, Deserialize)]
struct MetaTagBlock {
    #[serde(default)]
    artist: Vec<MetaTagEntry>,
    #[serde(default)]
    recording: Vec<MetaTagEntry>,
    #[serde(default)]
    release_group: Vec<MetaTagEntry>,
}

#[derive(Debug, Default, Deserialize)]
struct MetaTagEntry {
    #[serde(default)]
    tag: String,
}

#[derive(Debug, Deserialize)]
struct PopularityRecordingRow {
    #[serde(default)]
    recording_mbid: String,
    #[serde(default)]
    total_listen_count: u64,
    #[serde(default)]
    total_user_count: u64,
}

#[derive(Debug, Default, Deserialize)]
struct MbArtistSearchResponse {
    #[serde(default)]
    artists: Vec<MbArtistItem>,
}

#[derive(Debug, Default, Deserialize)]
struct MbArtistItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct MbRecordingSearchResponse {
    #[serde(default)]
    recordings: Vec<MbRecordingItem>,
}

#[derive(Debug, Default, Deserialize)]
struct MbRecordingItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    length: Option<u64>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<MbArtistCredit>,
}

#[derive(Debug, Default, Deserialize)]
struct MbArtistCredit {
    #[serde(default)]
    name: String,
    #[serde(default)]
    artist: MbArtistItem,
}

#[derive(Debug, Default, Deserialize)]
struct ExploreLbRadioEnvelope {
    #[serde(default)]
    payload: ExplorePayload,
}

#[derive(Debug, Default, Deserialize)]
struct ExplorePayload {
    #[serde(default)]
    jspf: ExploreJspf,
}

#[derive(Debug, Default, Deserialize)]
struct ExploreJspf {
    #[serde(default)]
    playlist: ExplorePlaylist,
}

#[derive(Debug, Default, Deserialize)]
struct ExplorePlaylist {
    #[serde(default)]
    track: Vec<ExploreTrack>,
}

#[derive(Debug, Default, Deserialize)]
struct ExploreTrack {
    #[serde(default)]
    title: String,
    #[serde(default)]
    creator: String,
    #[serde(default)]
    duration: Option<u64>,
    #[serde(default, deserialize_with = "de_string_or_vec")]
    identifier: Vec<String>,
}

fn de_string_or_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Value::deserialize(deserializer)?;
    match val {
        Value::String(s) => Ok(vec![s]),
        Value::Array(arr) => Ok(arr
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()),
        _ => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn spawn_mock_server(responses: Vec<(u16, String, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for (status, extra_headers, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn works_without_token_and_caches_responses() {
        let url = spawn_mock_server(vec![(
            200,
            "X-RateLimit-Remaining: 25\r\nCache-Control: max-age=300\r\n".to_string(),
            r#"[{"percent":85.0,"recording_mbid":"685f4e9b-6b05-47ca-ba97-4b50dd9985e3","source":"recording","tag_count":3}]"#.to_string(),
        )]);

        let db = Database::open_in_memory().unwrap();
        let cache = ResponseCache::new(db, 3600);
        let pool = HttpPool::new().unwrap();
        let cfg = ListenBrainzConfig {
            api_url: url,
            ..Default::default()
        };
        let client = ListenBrainzClient::new(&pool, cfg, None, cache);
        let cancel = Arc::new(AtomicBool::new(false));

        let res1 = pool
            .runtime()
            .block_on(client.tag_radio_recordings(&["breakcore".to_string()], 0, 100, 10, &cancel))
            .unwrap();
        assert_eq!(res1.len(), 1);
        assert_eq!(
            res1[0].recording_mbid,
            "685f4e9b-6b05-47ca-ba97-4b50dd9985e3"
        );

        // Second call hits SQLite cache even though mock server only served once.
        let res2 = pool
            .runtime()
            .block_on(client.tag_radio_recordings(&["breakcore".to_string()], 0, 100, 10, &cancel))
            .unwrap();
        assert_eq!(res2.len(), 1);
    }

    #[test]
    fn retries_on_429_and_redacts_optional_token() {
        let url = spawn_mock_server(vec![
            (
                429,
                "X-RateLimit-Reset-In: 1\r\n".to_string(),
                r#"{"error":"rate limit"}"#.to_string(),
            ),
            (
                401,
                "".to_string(),
                r#"{"error":"bad token SECRET_LB_TOKEN"}"#.to_string(),
            ),
        ]);

        let db = Database::open_in_memory().unwrap();
        let cache = ResponseCache::new(db, 3600);
        let pool = HttpPool::new().unwrap();
        let cfg = ListenBrainzConfig {
            api_url: url,
            max_retries: 2,
            base_backoff_ms: 50,
            ..Default::default()
        };
        let client =
            ListenBrainzClient::new(&pool, cfg, Some("SECRET_LB_TOKEN".to_string()), cache);
        let cancel = Arc::new(AtomicBool::new(false));

        let err = pool
            .runtime()
            .block_on(client.tag_radio_recordings(&["idm".to_string()], 0, 100, 5, &cancel))
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("401"));
        assert!(!msg.contains("SECRET_LB_TOKEN"));
    }

    #[test]
    fn genre_metadata_isolates_cache_by_mbid_and_falls_back_to_artist_genres() {
        let url = spawn_mock_server(vec![
            (
                200,
                "".to_string(),
                r#"{"recordings":[{"id":"rec-1","title":"Track 1","length":192000,"artist-credit":[{"name":"Artist 1"}]}]}"#.to_string(),
            ),
            (
                200,
                "".to_string(),
                r#"{"id":"rec-1","title":"Track 1","length":192000,"genres":[],"tags":[{"name":"128 BPM"},{"name":"4/4"},{"name":"English"},{"name":"single"}],"artist-credit":[{"name":"Artist 1","artist":{"id":"art-1","name":"Artist 1"}}]}"#.to_string(),
            ),
            (
                200,
                "".to_string(),
                r#"{"id":"art-1","genres":[{"name":"pop"}],"tags":[{"name":"russian pop"}]}"#.to_string(),
            ),
            (
                200,
                "".to_string(),
                r#"{"recordings":[{"id":"rec-2","title":"Track 2","length":192000,"artist-credit":[{"name":"Artist 2"}]}]}"#.to_string(),
            ),
            (
                200,
                "".to_string(),
                r#"{"id":"rec-2","title":"Track 2","length":192000,"genres":[{"name":"breakcore"}],"tags":[],"artist-credit":[{"name":"Artist 2","artist":{"id":"art-2","name":"Artist 2"}}]}"#.to_string(),
            ),
        ]);

        let db = Database::open_in_memory().unwrap();
        let cache = ResponseCache::new(db, 3600);
        let pool = HttpPool::new().unwrap();
        let cfg = ListenBrainzConfig {
            musicbrainz_url: url,
            ..Default::default()
        };
        let client = ListenBrainzClient::new(&pool, cfg, None, cache);
        let cancel = Arc::new(AtomicBool::new(false));

        let meta1 = pool
            .runtime()
            .block_on(client.genre_metadata("Artist 1", "Track 1", Some(192_000), &cancel))
            .unwrap()
            .unwrap();
        assert_eq!(meta1.source, "musicbrainz_artist");
        assert_eq!(
            meta1.tags,
            vec!["128 BPM", "4/4", "English", "single", "pop", "russian pop"]
        );

        let meta2 = pool
            .runtime()
            .block_on(client.genre_metadata("Artist 2", "Track 2", Some(192_000), &cancel))
            .unwrap()
            .unwrap();
        assert_eq!(meta2.tags, vec!["breakcore".to_string()]);
    }

    #[test]
    fn nested_metadata_preserves_tag_level_and_cache() {
        let url = spawn_mock_server(vec![(200, "Cache-Control: max-age=300\r\n".into(),
            r#"{"recording_mbid":"rec-1","artist_credit_name":"Portishead","recording_name":"Glory Box","metadata":{"tag":{"recording":[],"release_group":[{"count":18,"tag":"trip hop"}],"artist":[{"artist_mbid":"artist-1","count":7,"tag":"rock"}]}}}"#.into())]);
        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(
            &pool,
            ListenBrainzConfig {
                api_url: url,
                ..Default::default()
            },
            Some("test-token".into()),
            ResponseCache::new(db, 3600),
        );
        let cancel = Arc::new(AtomicBool::new(false));
        for _ in 0..2 {
            let result = pool
                .runtime()
                .block_on(client.genre_metadata("Portishead", "Glory Box", None, &cancel))
                .unwrap()
                .unwrap();
            assert_eq!(result.tags, vec!["trip hop"]);
            assert_eq!(result.source, "listenbrainz_release_group");
        }
    }

    #[test]
    fn weak_listenbrainz_artist_tags_do_not_mask_recording_genres() {
        let url = spawn_mock_server(vec![
            (
                200,
                "".into(),
                r#"{"recording_mbid":"rec-1","artist_credit_name":"Artist","recording_name":"Track","recording_length":192000,"metadata":{"tag":{"recording":[],"release_group":[],"artist":[{"count":7,"tag":"electronic"}]}}}"#.into(),
            ),
            (
                200,
                "".into(),
                r#"{"id":"rec-1","title":"Track","length":192000,"genres":[{"name":"breakcore"}],"tags":[],"artist-credit":[{"name":"Artist","artist":{"id":"artist-1","name":"Artist"}}]}"#.into(),
            ),
        ]);
        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(
            &pool,
            ListenBrainzConfig {
                api_url: url.clone(),
                musicbrainz_url: url,
                ..Default::default()
            },
            Some("test-token".into()),
            ResponseCache::new(db, 3600),
        );
        let cancel = Arc::new(AtomicBool::new(false));

        let result = pool
            .runtime()
            .block_on(client.genre_metadata("Artist", "Track", Some(192_000), &cancel))
            .unwrap()
            .unwrap();
        assert_eq!(result.tags, vec!["breakcore".to_string()]);
        assert_eq!(result.source, "musicbrainz");
    }

    #[test]
    fn genre_metadata_rejects_duration_mismatch_on_name_fallback() {
        let url = spawn_mock_server(vec![
            (
                200,
                "".into(),
                r#"{"recording_mbid":"rec-1","artist_credit_name":"Artist","recording_name":"Track","recording_length":192000,"metadata":{"tag":{"recording":[{"count":9,"tag":"breakcore"}]}}}"#.into(),
            ),
            (
                200,
                "".into(),
                r#"{"id":"rec-1","title":"Track","length":192000,"genres":[{"name":"breakcore"}],"tags":[],"artist-credit":[{"name":"Artist","artist":{"id":"artist-1","name":"Artist"}}]}"#.into(),
            ),
        ]);
        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(
            &pool,
            ListenBrainzConfig {
                api_url: url.clone(),
                musicbrainz_url: url,
                ..Default::default()
            },
            Some("test-token".into()),
            ResponseCache::new(db, 3600),
        );
        let cancel = Arc::new(AtomicBool::new(false));

        let result = pool
            .runtime()
            .block_on(client.genre_metadata("Artist", "Track", Some(109_000), &cancel))
            .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn genre_metadata_rejects_identity_mismatch_without_mbid() {
        let url = spawn_mock_server(vec![
            (
                200,
                "".into(),
                r#"{"recording_mbid":"rec-wrong","artist_credit_name":"Other Artist","recording_name":"Track","metadata":{"tag":{"recording":[{"count":9,"tag":"breakcore"}]}}}"#.into(),
            ),
            (200, "".into(), r#"{"recordings":[]}"#.into()),
        ]);
        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(
            &pool,
            ListenBrainzConfig {
                api_url: url.clone(),
                musicbrainz_url: url,
                ..Default::default()
            },
            Some("test-token".into()),
            ResponseCache::new(db, 3600),
        );
        let cancel = Arc::new(AtomicBool::new(false));

        let result = pool
            .runtime()
            .block_on(client.genre_metadata("Artist", "Track", Some(192_000), &cancel))
            .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn identity_rejects_wrong_artist_and_version() {
        assert!(!recording_identity_matches(
            "Artist", "Song", "Other", "Song"
        ));
        assert!(!recording_identity_matches(
            "Artist",
            "Song (Live)",
            "Artist",
            "Song"
        ));
        assert!(!recording_identity_matches(
            "Artist",
            "Song",
            "Artist",
            "Song (Remix)"
        ));
    }

    #[test]
    fn genre_search_skips_wrong_artist_version_and_duration() {
        let url = spawn_mock_server(vec![
            (200, "".into(), r#"{"recordings":[{"id":"wrong-artist","title":"Track","length":192000,"artist-credit":[{"name":"Other"}]},{"id":"wrong-version","title":"Track (Remix)","length":192000,"artist-credit":[{"name":"Artist"}]},{"id":"wrong-duration","title":"Track","length":109000,"artist-credit":[{"name":"Artist"}]},{"id":"correct","title":"Track","length":192000,"artist-credit":[{"name":"Artist"}]}]}"#.into()),
            (200, "".into(), r#"{"id":"correct","title":"Track","length":192000,"genres":[{"name":"breakcore"}],"artist-credit":[{"name":"Artist"}]}"#.into()),
        ]);
        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(
            &pool,
            ListenBrainzConfig {
                musicbrainz_url: url,
                ..Default::default()
            },
            None,
            ResponseCache::new(db, 3600),
        );
        let result = pool
            .runtime()
            .block_on(client.genre_metadata(
                "Artist",
                "Track",
                Some(192_000),
                &Arc::new(AtomicBool::new(false)),
            ))
            .unwrap()
            .unwrap();
        assert_eq!(result.recording_mbid.as_deref(), Some("correct"));
        assert_eq!(result.tags, vec!["breakcore"]);
    }

    #[test]
    fn genre_search_rejects_missing_duration_when_expected() {
        let url = spawn_mock_server(vec![(200, "".into(),
            r#"{"recordings":[{"id":"missing-length","title":"Track","artist-credit":[{"name":"Artist"}]}]}"#.into())]);
        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(
            &pool,
            ListenBrainzConfig {
                musicbrainz_url: url,
                ..Default::default()
            },
            None,
            ResponseCache::new(db, 3600),
        );
        let result = pool
            .runtime()
            .block_on(client.genre_metadata(
                "Artist",
                "Track",
                Some(192_000),
                &Arc::new(AtomicBool::new(false)),
            ))
            .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn recording_batch_does_not_promote_artist_or_release_tags() {
        let url = spawn_mock_server(vec![(200, "Cache-Control: max-age=300\r\n".into(),
            r#"{"rec-1":{"recording":{"name":"Glory Box","length":192000},"artist":{"name":"Portishead","artists":[{"artist_mbid":"art-1"}]},"tag":{"recording":[{"count":8,"tag":"trip hop"}],"release_group":[{"count":18,"tag":"ambient"}],"artist":[{"artist_mbid":"art-1","count":7,"tag":"rock"}]}}}"#.into())]);
        let db = Database::open_in_memory().unwrap();
        let pool = HttpPool::new().unwrap();
        let client = ListenBrainzClient::new(
            &pool,
            ListenBrainzConfig {
                api_url: url,
                ..Default::default()
            },
            None,
            ResponseCache::new(db, 3600),
        );
        let cancel = Arc::new(AtomicBool::new(false));
        for _ in 0..2 {
            let rows = pool
                .runtime()
                .block_on(client.recording_metadata_batch(&["rec-1".into()], &cancel))
                .unwrap();
            assert_eq!(rows[0].tags, vec!["trip hop"]);
            assert_eq!(rows[0].duration_ms, Some(192_000));
        }
    }
}
