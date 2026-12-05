//! Artist occurrence limits for projected automatic playback.
//!
//! Shared by Dive selection and transactional queue commits.

use std::collections::{HashMap, HashSet};

use crate::recommendations::models::{ArtistIdentity, TrackIdentity};

#[derive(Debug, Clone, Copy)]
pub(crate) struct ArtistDiversityPolicy {
    pub short_window: usize,
    pub short_limit: usize,
    pub long_window: usize,
    pub long_limit: usize,
}

impl Default for ArtistDiversityPolicy {
    fn default() -> Self {
        Self {
            short_window: 5,
            short_limit: 2,
            long_window: 20,
            long_limit: 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtistDiversityRejection {
    Consecutive,
    ShortWindow,
    LongWindow,
}

fn keys(artist: &ArtistIdentity) -> Vec<String> {
    let mut keys = Vec::new();
    // Unlinked name-derived IDs are not verified canonical identities.
    if !artist.id.0.starts_with("bzd:artist:unlinked:") && !artist.id.0.is_empty() {
        keys.push(format!("id:{}", artist.id.0));
    }
    keys.extend(
        artist
            .external_refs
            .iter()
            .filter(|r| !r.provider.is_empty() && !r.external_id.is_empty())
            .map(|r| format!("ref:{}:{}", r.provider, r.external_id)),
    );
    keys
}

impl ArtistDiversityPolicy {
    /// `previous` contains playback occurrences in playback order, already
    /// deduplicated by occurrence ID. A candidate is counted once per artist.
    pub(crate) fn check(
        &self,
        previous: &[TrackIdentity],
        candidate: &TrackIdentity,
    ) -> Result<(), ArtistDiversityRejection> {
        // Build connected identity components from verified links, including
        // links present only on an intermediate occurrence.
        let tracks: Vec<&TrackIdentity> =
            previous.iter().chain(std::iter::once(candidate)).collect();
        let mut parent: HashMap<String, String> = HashMap::new();
        fn root(parent: &HashMap<String, String>, key: &str) -> String {
            let mut k = key;
            while let Some(next) = parent.get(k) {
                if next == k {
                    break;
                }
                k = next;
            }
            k.to_owned()
        }
        for track in &tracks {
            for artist in &track.artists {
                let ks = keys(artist);
                for k in &ks {
                    parent.entry(k.clone()).or_insert_with(|| k.clone());
                }
                if let Some(first) = ks.first() {
                    for k in ks.iter().skip(1) {
                        let a = root(&parent, first);
                        let b = root(&parent, k);
                        if a != b {
                            parent.insert(b, a);
                        }
                    }
                }
            }
        }
        let identities = |track: &TrackIdentity| -> HashSet<String> {
            track
                .artists
                .iter()
                .flat_map(keys)
                .map(|key| root(&parent, &key))
                .collect()
        };
        let candidate_artists = identities(candidate);
        let prior: Vec<HashSet<String>> = previous.iter().map(identities).collect();
        let overlaps = |artists: &HashSet<String>| !artists.is_disjoint(&candidate_artists);
        if prior.last().is_some_and(overlaps) {
            return Err(ArtistDiversityRejection::Consecutive);
        }
        for artist in &candidate_artists {
            let count = |window: usize| {
                prior
                    .iter()
                    .rev()
                    .take(window.saturating_sub(1))
                    .filter(|track| track.contains(artist))
                    .count()
                    + 1
            };
            if count(self.short_window) > self.short_limit {
                return Err(ArtistDiversityRejection::ShortWindow);
            }
            if count(self.long_window) > self.long_limit {
                return Err(ArtistDiversityRejection::LongWindow);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommendations::evaluation::fixtures::offline_catalog_tracks;
    use crate::recommendations::models::ExternalRef;

    fn track(ids: &[&str]) -> TrackIdentity {
        let mut track = offline_catalog_tracks().remove(0);
        track.artists = ids
            .iter()
            .map(|id| ArtistIdentity::from_provider("test", Some(id), *id))
            .collect();
        track
    }

    #[test]
    fn consecutive_and_rolling_boundaries() {
        let p = ArtistDiversityPolicy::default();
        assert_eq!(
            p.check(&[track(&["a"])], &track(&["a"])),
            Err(ArtistDiversityRejection::Consecutive)
        );
        assert_eq!(
            p.check(
                &[track(&["a"]), track(&["b"]), track(&["a"]), track(&["b"])],
                &track(&["a"])
            ),
            Err(ArtistDiversityRejection::ShortWindow)
        );
        assert!(p
            .check(
                &[
                    track(&["a"]),
                    track(&["b"]),
                    track(&["b"]),
                    track(&["b"]),
                    track(&["b"])
                ],
                &track(&["a"])
            )
            .is_ok());
        let history: Vec<_> = (0..19)
            .map(|i| {
                if i % 4 == 0 {
                    track(&["a"])
                } else {
                    track(&["b"])
                }
            })
            .collect();
        assert_eq!(
            p.check(&history, &track(&["a"])),
            Err(ArtistDiversityRejection::LongWindow)
        );
    }

    #[test]
    fn collaborations_deduplicate_and_links_connect_provider_ids() {
        let p = ArtistDiversityPolicy::default();
        let mut linked = track(&["a", "a", "b"]);
        linked.artists[0]
            .external_refs
            .push(ExternalRef::new("other", "42"));
        let mut other = track(&["c"]);
        other.artists[0] = ArtistIdentity::from_provider("other", Some("42"), "alias");
        assert_eq!(
            p.check(&[linked.clone()], &other),
            Err(ArtistDiversityRejection::Consecutive)
        );
        assert!(p.check(&[linked, track(&["x"])], &other).is_ok());
    }
}
