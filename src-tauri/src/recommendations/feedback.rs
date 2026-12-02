use crate::config::FeedbackWeightsConfig;
use crate::db::now_epoch;
use crate::error::AppError;
use crate::recommendations::profile::{ExplicitTrackState, TasteProfileStore};
use crate::recommendations::types::{canonical_track_key, FeedbackType, PopularityTier};

#[derive(Debug, Clone)]
pub struct FeedbackRequest {
    pub artist: String,
    pub title: String,
    pub recording_mbid: Option<String>,
    pub artist_mbid: Option<String>,
    pub tags: Vec<String>,
    pub event_type: FeedbackType,
    pub actual_listened_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub discovery_tier: Option<String>,
    pub popularity_tier: Option<PopularityTier>,
    pub is_technical_failure: bool,
}

#[derive(Debug, Clone)]
pub struct FeedbackOutcome {
    pub recorded: bool,
    pub raw_weight: f64,
    pub effective_weight: f64,
    pub explicit_state: ExplicitTrackState,
}

#[derive(Clone)]
pub struct FeedbackProcessor {
    profile: TasteProfileStore,
    weights: FeedbackWeightsConfig,
}

impl FeedbackProcessor {
    pub fn new(profile: TasteProfileStore, weights: FeedbackWeightsConfig) -> Self {
        Self { profile, weights }
    }

    pub fn weight_for(&self, event_type: FeedbackType) -> f64 {
        match event_type {
            FeedbackType::Like => self.weights.like,
            FeedbackType::Unlike => 0.0,
            FeedbackType::Dislike => self.weights.dislike,
            FeedbackType::Undislike => 0.0,
            FeedbackType::ManualReplay => self.weights.manual_replay,
            FeedbackType::AddToPlaylist => self.weights.add_to_playlist,
            FeedbackType::Listen90 => self.weights.listen_90,
            FeedbackType::Listen50 => self.weights.listen_50,
            FeedbackType::EarlySkip => self.weights.early_skip,
            FeedbackType::MoreLikeThis => self.weights.more_like_this,
            FeedbackType::LessLikeThis => self.weights.less_like_this,
        }
    }

    /// Classifies playback completion using actual listened milliseconds
    /// (excluding seek jumps), never recording negative feedback on technical failures.
    pub fn classify_listen(
        actual_listened_ms: u64,
        duration_ms: u64,
        was_intentional_skip: bool,
        is_technical_failure: bool,
    ) -> Option<FeedbackType> {
        if is_technical_failure {
            return None;
        }
        if duration_ms == 0 {
            return if was_intentional_skip && actual_listened_ms > 0 && actual_listened_ms < 20_000
            {
                Some(FeedbackType::EarlySkip)
            } else if actual_listened_ms >= 90_000 {
                Some(FeedbackType::Listen50)
            } else {
                None
            };
        }

        let ratio = actual_listened_ms as f64 / duration_ms as f64;
        if was_intentional_skip {
            if actual_listened_ms < 30_000 || ratio < 0.25 {
                Some(FeedbackType::EarlySkip)
            } else if ratio >= 0.90 {
                Some(FeedbackType::Listen90)
            } else if ratio >= 0.50 {
                Some(FeedbackType::Listen50)
            } else {
                None
            }
        } else if ratio >= 0.90 {
            Some(FeedbackType::Listen90)
        } else if ratio >= 0.50 {
            Some(FeedbackType::Listen50)
        } else {
            None
        }
    }

    pub fn process(&self, req: FeedbackRequest) -> Result<FeedbackOutcome, AppError> {
        if req.is_technical_failure {
            return Ok(FeedbackOutcome {
                recorded: false,
                raw_weight: 0.0,
                effective_weight: 0.0,
                explicit_state: ExplicitTrackState::None,
            });
        }

        let key = canonical_track_key(&req.artist, &req.title);
        let existing = self.profile.get_track_pref(&key)?;
        let raw_weight = self.weight_for(req.event_type);

        if !req.event_type.is_explicit() {
            if let Some(ref pref) = existing {
                if pref.explicit_state == ExplicitTrackState::Disliked
                    && req.event_type.is_positive()
                {
                    return Ok(FeedbackOutcome {
                        recorded: false,
                        raw_weight,
                        effective_weight: 0.0,
                        explicit_state: ExplicitTrackState::Disliked,
                    });
                }
                if pref.explicit_state == ExplicitTrackState::Liked
                    && req.event_type == FeedbackType::EarlySkip
                {
                    let attenuated = raw_weight * 0.25;
                    let now = now_epoch();
                    self.profile.apply_feedback_persistence(
                        &req.artist,
                        &req.title,
                        req.recording_mbid.as_deref(),
                        req.artist_mbid.as_deref(),
                        &req.tags,
                        req.event_type,
                        raw_weight,
                        attenuated,
                        req.actual_listened_ms,
                        req.duration_ms,
                        req.discovery_tier.as_deref(),
                        req.popularity_tier,
                        now,
                    )?;
                    return Ok(FeedbackOutcome {
                        recorded: true,
                        raw_weight,
                        effective_weight: attenuated,
                        explicit_state: ExplicitTrackState::Liked,
                    });
                }
            }
        }

        let prior_pos = existing.as_ref().map(|p| p.positive_count).unwrap_or(0);
        let effective_weight =
            if req.event_type.is_positive() && req.event_type != FeedbackType::Like {
                raw_weight / (1.0 + 0.5 * prior_pos as f64)
            } else if req.event_type == FeedbackType::Like && prior_pos > 0 {
                raw_weight / (1.0 + 0.35 * prior_pos as f64)
            } else {
                raw_weight
            };

        let now = now_epoch();
        self.profile.apply_feedback_persistence(
            &req.artist,
            &req.title,
            req.recording_mbid.as_deref(),
            req.artist_mbid.as_deref(),
            &req.tags,
            req.event_type,
            raw_weight,
            effective_weight,
            req.actual_listened_ms,
            req.duration_ms,
            req.discovery_tier.as_deref(),
            req.popularity_tier,
            now,
        )?;

        let final_state = match req.event_type {
            FeedbackType::Like => ExplicitTrackState::Liked,
            FeedbackType::Unlike | FeedbackType::Undislike => ExplicitTrackState::None,
            FeedbackType::Dislike => ExplicitTrackState::Disliked,
            _ => existing
                .map(|p| p.explicit_state)
                .unwrap_or(ExplicitTrackState::None),
        };

        Ok(FeedbackOutcome {
            recorded: true,
            raw_weight,
            effective_weight,
            explicit_state: final_state,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RadioConfig;
    use crate::db::Database;

    #[test]
    fn diminishing_returns_on_repeated_positive_feedback() {
        let db = Database::open_in_memory().unwrap();
        let store = TasteProfileStore::new(db, RadioConfig::default());
        let proc = FeedbackProcessor::new(store, FeedbackWeightsConfig::default());

        let r1 = proc
            .process(FeedbackRequest {
                artist: "Squarepusher".to_string(),
                title: "My Red Hot Car".to_string(),
                recording_mbid: None,
                artist_mbid: None,
                tags: vec!["idm".to_string()],
                event_type: FeedbackType::ManualReplay,
                actual_listened_ms: Some(200_000),
                duration_ms: Some(200_000),
                discovery_tier: Some("close".to_string()),
                popularity_tier: Some(PopularityTier::Moderate),
                is_technical_failure: false,
            })
            .unwrap();
        let r2 = proc
            .process(FeedbackRequest {
                artist: "Squarepusher".to_string(),
                title: "My Red Hot Car".to_string(),
                recording_mbid: None,
                artist_mbid: None,
                tags: vec!["idm".to_string()],
                event_type: FeedbackType::ManualReplay,
                actual_listened_ms: Some(200_000),
                duration_ms: Some(200_000),
                discovery_tier: Some("close".to_string()),
                popularity_tier: Some(PopularityTier::Moderate),
                is_technical_failure: false,
            })
            .unwrap();

        assert!((r1.effective_weight - 3.0).abs() < 1e-6);
        assert!(r2.effective_weight < r1.effective_weight);
        assert!((r2.effective_weight - 2.0).abs() < 1e-6);
    }

    #[test]
    fn technical_failures_never_record_negative_feedback() {
        assert_eq!(
            FeedbackProcessor::classify_listen(2_000, 180_000, true, true),
            None
        );
        assert_eq!(
            FeedbackProcessor::classify_listen(5_000, 180_000, false, false),
            None
        );
        assert_eq!(
            FeedbackProcessor::classify_listen(165_000, 180_000, false, false),
            Some(FeedbackType::Listen90)
        );
    }

    #[test]
    fn unlike_clears_liked_state_and_stats() {
        let db = Database::open_in_memory().unwrap();
        let store = TasteProfileStore::new(db, RadioConfig::default());
        let proc = FeedbackProcessor::new(store.clone(), FeedbackWeightsConfig::default());

        let liked = proc
            .process(FeedbackRequest {
                artist: "Artist".to_string(),
                title: "Song".to_string(),
                recording_mbid: None,
                artist_mbid: None,
                tags: vec![],
                event_type: FeedbackType::Like,
                actual_listened_ms: None,
                duration_ms: None,
                discovery_tier: None,
                popularity_tier: None,
                is_technical_failure: false,
            })
            .unwrap();
        assert_eq!(liked.explicit_state, ExplicitTrackState::Liked);
        assert_eq!(store.profile_stats_summary().unwrap().0, 1);

        let unliked = proc
            .process(FeedbackRequest {
                artist: "Artist".to_string(),
                title: "Song".to_string(),
                recording_mbid: None,
                artist_mbid: None,
                tags: vec![],
                event_type: FeedbackType::Unlike,
                actual_listened_ms: None,
                duration_ms: None,
                discovery_tier: None,
                popularity_tier: None,
                is_technical_failure: false,
            })
            .unwrap();
        assert_eq!(unliked.explicit_state, ExplicitTrackState::None);
        assert_eq!(store.profile_stats_summary().unwrap().0, 0);
        assert_eq!(
            store
                .get_track_pref(&canonical_track_key("Artist", "Song"))
                .unwrap()
                .unwrap()
                .explicit_state,
            ExplicitTrackState::None
        );
    }
}
