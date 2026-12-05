/*! Authenticated Yandex Music search and direct MP3 stream resolution. */

use std::time::Duration;

use reqwest::{redirect::Policy, Client, Url};
use scraper::{Html, Selector};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use super::{
    ArtistCredit, CatalogSearch, GenreSourceLevel, MusicSource, SearchAlbum, SearchArtist,
    SearchItem, StreamFailureKind, StreamInfo, Track,
};
use crate::error::AppError;

const API: &str = "https://api.music.yandex.net";
const SALT: &str = "XGRlBW9FXlekgbPrRHuSiA";

pub struct YandexSource {
    http: Client,
    rotor_http: Client,
    #[cfg(test)]
    test_endpoint: Option<String>,
}

/** A numeric Yandex track or artist anchor for a Russian-language Rotor session. */
pub enum RotorSeed<'a> {
    Track(&'a str),
    Artist(&'a str),
}

/** One Rotor response. `raw_count` includes entries discarded by track parsing. */
pub struct RotorSessionPage {
    pub session_id: String,
    pub accepted_seeds: Option<Vec<Value>>,
    pub tracks: Vec<Track>,
    pub raw_count: usize,
    pub terminated: bool,
}

impl YandexSource {
    /** Construct an independent direct client. The current token is read on each request. */
    pub fn new() -> Result<Self, AppError> {
        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .user_agent("Yandex-Music-API")
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| AppError::Source("could not create Yandex Music HTTP client".into()))?;
        let rotor_http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .user_agent("Yandex-Music-API")
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| AppError::Source("could not create Yandex Music HTTP client".into()))?;
        Ok(Self {
            http,
            rotor_http,
            #[cfg(test)]
            test_endpoint: None,
        })
    }

    fn token(&self) -> Result<String, AppError> {
        #[cfg(test)]
        if self.test_endpoint.is_some() {
            return Ok("test-token".into());
        }
        let token = keyring::Entry::new("bezdna", "yandex-music")
            .and_then(|entry| entry.get_password())
            .map_err(|_| AppError::Source("Yandex Music token unavailable in keyring".into()))?;
        if token.trim().is_empty() {
            return Err(AppError::Source("Yandex Music token is empty".into()));
        }
        Ok(token)
    }

    fn api_url(&self, path: &str) -> String {
        #[cfg(test)]
        if let Some(endpoint) = &self.test_endpoint {
            return format!("{endpoint}{path}");
        }
        format!("{API}{path}")
    }

    async fn api_get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, AppError> {
        let token = self.token()?;
        let budgeted = crate::recommendations::candidates::budget::admit_http_attempt()
            .map_err(|error| AppError::Source(error.to_string()))?;
        let response = if budgeted {
            &self.rotor_http
        } else {
            &self.http
        }
        .get(self.api_url(path))
        .header(reqwest::header::AUTHORIZATION, format!("OAuth {token}"))
        .header("X-Yandex-Music-Client", "YandexMusicAndroid/24023621")
        .query(query)
        .send()
        .await
        .map_err(|_| failure("Yandex Music request failed"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(AppError::Source(format!(
                "Yandex Music API returned HTTP {status}"
            )));
        }
        response
            .json()
            .await
            .map_err(|_| failure("invalid Yandex Music API response"))
    }

    async fn rotor_post(&self, path: &str, body: &Value) -> Result<Value, AppError> {
        let token = self.token()?;
        crate::recommendations::candidates::budget::admit_http_attempt()
            .map_err(|error| AppError::Source(error.to_string()))?;
        let response = self
            .rotor_http
            .post(self.api_url(path))
            .header(reqwest::header::AUTHORIZATION, format!("OAuth {token}"))
            .header("X-Yandex-Music-Client", "YandexMusicAndroid/24023621")
            .json(body)
            .send()
            .await
            .map_err(|_| failure("Yandex Music rotor request failed"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(AppError::Source(format!(
                "Yandex Music API returned HTTP {status}"
            )));
        }
        response
            .json()
            .await
            .map_err(|_| failure("invalid Yandex Music rotor response"))
    }
}

fn rotor_seed_payload(seed: RotorSeed<'_>) -> Result<(Value, Vec<String>), AppError> {
    let (kind, id) = match seed {
        RotorSeed::Track(id) => ("track", id.strip_prefix("ym:").unwrap_or(id)),
        RotorSeed::Artist(id) => ("artist", id),
    };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AppError::Source(
            "invalid Yandex Music rotor seed ID".into(),
        ));
    }
    let seeds = vec![format!("{kind}:{id}"), "settingLanguage:russian".into()];
    Ok((
        serde_json::json!({"seeds": seeds, "includeWaveModel": true, "incognito": true}),
        seeds,
    ))
}

fn valid_rotor_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn parse_rotor_page(
    response: &Value,
    session_id: Option<&str>,
    requested: Option<&[String]>,
) -> Result<RotorSessionPage, AppError> {
    let result = response
        .get("result")
        .filter(|v| v.is_object())
        .ok_or_else(|| failure("invalid Yandex Music rotor response"))?;
    let id = match session_id {
        Some(id) => {
            if result
                .get("radioSessionId")
                .is_some_and(|returned| returned.as_str() != Some(id))
            {
                return Err(failure("mismatched Yandex Music rotor session ID"));
            }
            id
        }
        None => result["radioSessionId"]
            .as_str()
            .ok_or_else(|| failure("invalid Yandex Music rotor session ID"))?,
    };
    if !valid_rotor_session_id(id) {
        return Err(failure("invalid Yandex Music rotor session ID"));
    }
    let accepted_seeds = match result.get("acceptedSeeds") {
        None => None,
        Some(Value::Array(seeds)) => Some(seeds.clone()),
        Some(_) => return Err(failure("invalid Yandex Music rotor accepted seeds")),
    };
    if let Some(requested) = requested {
        let accepted = accepted_seeds.as_ref().ok_or_else(|| {
            AppError::Source("Yandex Music rotor did not confirm accepted seeds".into())
        })?;
        if !requested.iter().all(|seed| {
            accepted.iter().any(|value| {
                value.as_str() == Some(seed)
                    || seed.split_once(':').is_some_and(|(kind, id)| {
                        value["type"].as_str() == Some(kind) && value["value"].as_str() == Some(id)
                    })
            })
        }) {
            return Err(AppError::Source(
                "Yandex Music rotor rejected or did not confirm requested seeds".into(),
            ));
        }
    }
    let terminated = result["unknownSession"].as_bool() == Some(true)
        || result["terminated"].as_bool() == Some(true);
    let sequence = match result.get("sequence") {
        Some(Value::Array(sequence)) => sequence.as_slice(),
        None if terminated => &[],
        _ => return Err(failure("invalid Yandex Music rotor sequence")),
    };
    Ok(RotorSessionPage {
        session_id: id.to_owned(),
        accepted_seeds,
        tracks: sequence
            .iter()
            .filter_map(|item| parse_track(&item["track"]))
            .collect(),
        raw_count: sequence.len(),
        terminated,
    })
}

fn failure(message: &str) -> AppError {
    AppError::SourceUnavailable {
        kind: StreamFailureKind::NetworkFailure,
        message: message.into(),
    }
}

fn track_id(id: &str) -> Option<&str> {
    let id = id.strip_prefix("ym:")?;
    (!id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())).then_some(id)
}

fn parse_track(value: &Value) -> Option<Track> {
    if value["available"].as_bool() != Some(true) {
        return None;
    }
    let id = match &value["id"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    track_id(&format!("ym:{id}"))?;
    let title = value["title"].as_str()?.trim();
    if title.is_empty() {
        return None;
    }
    let artist = value["artists"]
        .as_array()
        .map(|artists| {
            artists
                .iter()
                .filter_map(|a| a["name"].as_str())
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let artist_credits = value["artists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|artist| {
            let name = artist["name"].as_str()?.trim();
            (!name.is_empty()).then(|| ArtistCredit {
                name: name.to_owned(),
                id: object_id(artist),
            })
        })
        .collect();
    let thumbnail_url = value["coverUri"].as_str().and_then(|uri| {
        let url = format!("https://{}", uri.replace("%%", "200x200"));
        trusted_url(&url).map(|_| url)
    });
    let avatar_url = value["artists"]
        .as_array()
        .and_then(|artists| artists.first())
        .and_then(|artist| artist["coverUri"].as_str())
        .and_then(|uri| {
            let url = format!("https://{}", uri.replace("%%", "100x100"));
            trusted_url(&url).map(|_| url)
        });
    let artist_id = value["artists"]
        .as_array()
        .and_then(|artists| artists.first())
        .and_then(object_id);
    let genre = value["genre"]
        .as_str()
        .map(|genre| (genre, GenreSourceLevel::Track))
        .or_else(|| {
            value["albums"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(|album| {
                    album["genre"]
                        .as_str()
                        .filter(|genre| !genre.trim().is_empty())
                        .map(|genre| (genre, GenreSourceLevel::Album))
                })
        })
        .map(|(genre, level)| (genre.trim(), level))
        .filter(|(genre, _)| !genre.is_empty());
    Some(Track {
        id: format!("ym:{id}"),
        title: title.into(),
        artist,
        artist_credits,
        duration_ms: value["durationMs"].as_u64().unwrap_or(0),
        release_year: value["albums"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|album| album["year"].as_u64())
            .find(|year| (1000..=9999).contains(year))
            .map(|year| year as u16),
        thumbnail_url,
        avatar_url,
        artist_id,
        permalink_url: None,
        playable: true,
        unavailable_kind: None,
        unavailable_reason: None,
        genres: genre
            .into_iter()
            .map(|(genre, _)| genre.to_owned())
            .collect(),
        tags: vec![],
        genre_source: Some(
            if genre.is_some() {
                "yandex"
            } else {
                Track::UNKNOWN_GENRE_SOURCE
            }
            .into(),
        ),
        genre_source_level: genre.map(|(_, level)| level),
        genre_confidence: None,
        recording_mbid: None,
    })
}

fn object_id(value: &Value) -> Option<String> {
    let id = match &value["id"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

fn cover(value: &Value) -> Option<String> {
    let uri = value["coverUri"]
        .as_str()
        .or_else(|| value["cover"]["uri"].as_str())?;
    let url = format!("https://{}", uri.replace("%%", "200x200"));
    trusted_url(&url).map(|_| url)
}

fn parse_artist(value: &Value) -> Option<SearchArtist> {
    Some(SearchArtist {
        id: object_id(value)?,
        name: value["name"].as_str()?.to_string(),
        image_url: cover(value),
    })
}

fn parse_album(value: &Value) -> Option<SearchAlbum> {
    Some(SearchAlbum {
        id: object_id(value)?,
        title: value["title"].as_str()?.to_string(),
        artist: value["artists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["name"].as_str())
            .collect::<Vec<_>>()
            .join(", "),
        image_url: cover(value),
        year: value["year"].as_u64(),
    })
}

fn parse_search(value: &Value, query: &str) -> CatalogSearch {
    let result = &value["result"];
    let best = &result["best"];
    let intent = match best["type"].as_str() {
        Some("artist") => "artist",
        Some("track") => "track",
        Some("album") => "album",
        _ => "mixed",
    };
    let item = &best["result"];
    let best = match intent {
        "artist" => parse_artist(item).map(SearchItem::Artist),
        "track" => parse_track(item).map(SearchItem::Track),
        "album" => parse_album(item).map(SearchItem::Album),
        _ => None,
    };
    let mut parsed = CatalogSearch {
        tracks: result["tracks"]["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_track)
            .collect(),
        artists: result["artists"]["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_artist)
            .collect(),
        albums: result["albums"]["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_album)
            .collect(),
        best,
        intent: intent.into(),
    };
    if let Some(artist) = parsed
        .artists
        .iter()
        .find(|artist| normalize_query(&artist.name) == normalize_query(query))
    {
        parsed.intent = "artist".into();
        parsed.best = Some(SearchItem::Artist(artist.clone()));
    }
    parsed
}

fn parse_artist_avatar_url(artist: &Value) -> Option<String> {
    let uri = artist["coverUri"]
        .as_str()
        .or_else(|| artist["cover"]["uri"].as_str())
        .or_else(|| artist["ogImage"].as_str())?;
    let url = format!("https://{}", uri.replace("%%", "200x200"));
    trusted_url(&url).map(|_| url)
}

fn normalize_query(query: &str) -> String {
    query
        .nfkc()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ё' { 'е' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn swap_layout(query: &str) -> String {
    const LATIN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
    const CYRILLIC: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";
    let from_cyrillic = query.chars().any(|c| CYRILLIC.contains(c));
    let (from, to) = if from_cyrillic {
        (CYRILLIC, LATIN)
    } else {
        (LATIN, CYRILLIC)
    };
    query
        .chars()
        .map(|c| {
            from.chars()
                .position(|x| x == c)
                .and_then(|i| to.chars().nth(i))
                .unwrap_or(c)
        })
        .collect()
}

fn trusted_url(input: &str) -> Option<Url> {
    let url = Url::parse(input).ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !(host == "yandex.net"
            || host.ends_with(".yandex.net")
            || host == "yandex.ru"
            || host.ends_with(".yandex.ru"))
    {
        return None;
    }
    Some(url)
}

fn direct_link(xml: &str) -> Option<String> {
    let doc = Html::parse_document(xml);
    let field = |name: &str| -> Option<String> {
        let selector = Selector::parse(name).ok()?;
        let value = doc.select(&selector).next()?.text().collect::<String>();
        (!value.is_empty()).then_some(value)
    };
    let host = field("host")?;
    let path = field("path")?;
    let ts = field("ts")?;
    let s = field("s")?;
    if !ts.bytes().all(|c| c.is_ascii_alphanumeric()) || !path.starts_with('/') {
        return None;
    }
    let sign = format!("{:x}", md5::compute(format!("{SALT}{}{s}", &path[1..])));
    let link = format!("https://{host}/get-mp3/{sign}/{ts}{path}");
    let url = trusted_url(&link)?;
    if url.host_str()? != host || url.fragment().is_some() {
        return None;
    }
    Some(link)
}

fn best_download(entries: &[Value]) -> Option<&Value> {
    entries
        .iter()
        .filter(|entry| {
            entry["codec"].as_str() == Some("mp3")
                && entry["preview"].as_bool() == Some(false)
                && entry["available"].as_bool() != Some(false)
                && entry["downloadInfoUrl"]
                    .as_str()
                    .and_then(trusted_url)
                    .is_some()
        })
        .max_by_key(|entry| entry["bitrateInKbps"].as_u64().unwrap_or(0))
}

impl YandexSource {
    /** Creates an experimental incognito Russian-constrained session. At most one
    HTTP request is sent, including on failure. Incognito does not guarantee
    isolation or that the language constraint affects recommendations. */
    pub async fn rotor_session_new(
        &self,
        seed: RotorSeed<'_>,
    ) -> Result<RotorSessionPage, AppError> {
        let (body, seeds) = rotor_seed_payload(seed)?;
        let response = self.rotor_post("/rotor/session/new", &body).await?;
        parse_rotor_page(&response, None, Some(&seeds))
    }

    /** Explicitly fetches one more page, sending at most one HTTP request. Queue
    entries are numeric Yandex track IDs, optionally prefixed with `ym:`. */
    pub async fn rotor_session_continue(
        &self,
        session_id: &str,
        queue: &[String],
    ) -> Result<RotorSessionPage, AppError> {
        if !valid_rotor_session_id(session_id) {
            return Err(AppError::Source(
                "invalid Yandex Music rotor session ID".into(),
            ));
        }
        let queue: Vec<&str> = queue
            .iter()
            .map(|id| id.strip_prefix("ym:").unwrap_or(id))
            .collect();
        if queue
            .iter()
            .any(|id| id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(AppError::Source(
                "invalid Yandex Music rotor queue ID".into(),
            ));
        }
        let response = self
            .rotor_post(
                &format!("/rotor/session/{session_id}/tracks"),
                &serde_json::json!({"queue": queue}),
            )
            .await?;
        parse_rotor_page(&response, Some(session_id), None)
    }

    /** Fetches tracks from a Yandex Music Rotor station (e.g. `user:onyourwave`,
    `track:{id}`, `artist:{id}`, `genre:{genre}`). */
    pub async fn rotor_station_tracks(&self, station_id: &str) -> Result<Vec<Track>, AppError> {
        let station = station_id.trim();
        if station.is_empty() {
            return Err(AppError::Source("empty rotor station ID".into()));
        }
        let response = self
            .api_get(
                &format!("/rotor/station/{station}/tracks"),
                &[("settings2", "true")],
            )
            .await?;
        let sequence = response["result"]["sequence"]
            .as_array()
            .ok_or_else(|| failure("invalid Yandex Music rotor response"))?;
        Ok(sequence
            .iter()
            .filter_map(|item| parse_track(&item["track"]))
            .collect())
    }

    /** Fetches similar artists from `/artists/{id}/brief-info`. */
    pub async fn similar_artists(&self, id: &str) -> Result<Vec<SearchArtist>, AppError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::Source("invalid artist ID".into()));
        }
        let response = self
            .api_get(&format!("/artists/{id}/brief-info"), &[])
            .await?;
        Ok(response["result"]["similarArtists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_artist)
            .collect())
    }

    /** Returns the raw `/artists/{id}/brief-info` response for diagnostics.
    Does not alter any production logic — read-only accessor. */
    pub async fn brief_info_raw(&self, id: &str) -> Result<Value, AppError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::Source("invalid artist ID".into()));
        }
        self.api_get(&format!("/artists/{id}/brief-info"), &[])
            .await
    }

    /** Fetches `stats.lastMonthListeners` from `/artists/{id}/brief-info`.
    Returns `None` when the field is missing or the artist ID is invalid. */
    pub async fn artist_monthly_listeners(&self, id: &str) -> Result<Option<u64>, AppError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        let response = self
            .api_get(&format!("/artists/{id}/brief-info"), &[])
            .await?;
        let listeners = response["result"]["artist"]["stats"]["lastMonthListeners"]
            .as_u64()
            .or_else(|| response["result"]["stats"]["lastMonthListeners"].as_u64());
        Ok(listeners)
    }

    /** Fetches tracks from Yandex Music `/landing3/new-releases`. */
    pub async fn new_releases(&self, limit: usize) -> Result<Vec<Track>, AppError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let response = self.api_get("/landing3/new-releases", &[]).await?;
        let album_ids: Vec<String> = response["result"]["newReleases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|val| {
                val.as_u64()
                    .map(|n| n.to_string())
                    .or_else(|| val.as_str().map(str::to_string))
                    .or_else(|| object_id(val))
            })
            .take(5)
            .collect();

        let mut seen = std::collections::HashSet::new();
        let mut tracks = Vec::new();
        for album_id in album_ids {
            let Ok(album_resp) = self
                .api_get(&format!("/albums/{album_id}/with-tracks"), &[])
                .await
            else {
                continue;
            };
            let album_genre = album_resp["result"]["genre"]
                .as_str()
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(str::to_owned);
            for value in album_resp["result"]["volumes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_array)
                .flatten()
            {
                if let Some(mut track) = parse_track(value) {
                    if track.genres.is_empty() {
                        if let Some(ref genre) = album_genre {
                            track.genres.push(genre.clone());
                            track.genre_source = Some("yandex".into());
                            track.genre_source_level = Some(GenreSourceLevel::Album);
                        }
                    }
                    if track.playable && seen.insert(track.id.clone()) {
                        tracks.push(track);
                        if tracks.len() >= limit {
                            return Ok(tracks);
                        }
                    }
                }
            }
        }
        Ok(tracks)
    }

    /** Fetches metadata for a single Yandex Music track by numeric or `ym:` ID. */
    pub async fn track_metadata(&self, id: &str) -> Result<Option<Track>, AppError> {
        let raw_id = track_id(id).unwrap_or(id);
        if raw_id.is_empty() || !raw_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::Source("invalid Yandex Music track ID".into()));
        }
        let response = self.api_get(&format!("/tracks/{raw_id}"), &[]).await?;
        Ok(response["result"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(parse_track))
    }
}

#[async_trait::async_trait]
impl MusicSource for YandexSource {
    async fn artist_recent_tracks(&self, id: &str) -> Result<Vec<Track>, AppError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::Source("invalid artist ID".into()));
        }
        let response = self
            .api_get(
                &format!("/artists/{id}/direct-albums"),
                &[("page", "0"), ("page-size", "50"), ("sort-by", "year")],
            )
            .await?;
        let mut albums: Vec<&Value> = response["result"]["albums"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        albums.sort_by(|a, b| {
            let key = |album: &Value| {
                (
                    album["year"].as_u64().unwrap_or(0),
                    album["releaseDate"].as_str().unwrap_or("").to_owned(),
                )
            };
            key(b).cmp(&key(a))
        });
        let mut seen = std::collections::HashSet::new();
        let mut tracks = Vec::new();
        for album in albums.into_iter().take(20) {
            let Some(album_id) = object_id(album) else {
                continue;
            };
            let response = match self
                .api_get(&format!("/albums/{album_id}/with-tracks"), &[])
                .await
            {
                Ok(response) => response,
                Err(_) => continue,
            };
            for value in response["result"]["volumes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_array)
                .flatten()
            {
                if !value["artists"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|artist| object_id(artist).as_deref() == Some(id))
                {
                    continue;
                }
                if let Some(mut track) = parse_track(value) {
                    if track.genres.is_empty() {
                        let genre = response["result"]["genre"]
                            .as_str()
                            .or_else(|| album["genre"].as_str())
                            .map(str::trim)
                            .filter(|genre| !genre.is_empty());
                        if let Some(genre) = genre {
                            track.genres.push(genre.to_owned());
                            track.genre_source = Some("yandex".into());
                            track.genre_source_level = Some(GenreSourceLevel::Album);
                        }
                    }
                    if track.playable && seen.insert(track.id.clone()) {
                        tracks.push(track);
                        if tracks.len() == 50 {
                            return Ok(tracks);
                        }
                    }
                }
            }
        }
        Ok(tracks)
    }

    async fn artist_popular_tracks(&self, id: &str) -> Result<Vec<Track>, AppError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::Source("invalid artist ID".into()));
        }
        let response = self
            .api_get(&format!("/artists/{id}/brief-info"), &[])
            .await?;
        Ok(response["result"]["popularTracks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(parse_track)
            .take(10)
            .collect())
    }
    async fn artist_avatar(&self, id: &str) -> Result<Option<String>, AppError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::Source("invalid artist ID".into()));
        }
        let response = self
            .api_get(&format!("/artists/{id}/brief-info"), &[])
            .await?;
        Ok(parse_artist_avatar_url(&response["result"]["artist"]))
    }
    async fn search_catalog(&self, query: &str, _limit: usize) -> Result<CatalogSearch, AppError> {
        let query = normalize_query(query);
        let response = self
            .api_get(
                "/search",
                &[("text", &query), ("type", "all"), ("page", "0")],
            )
            .await?;
        let parsed = parse_search(&response, &query);
        if parsed.tracks.is_empty()
            && parsed.artists.is_empty()
            && parsed.albums.is_empty()
            && parsed.best.is_none()
        {
            let alternate = swap_layout(&query);
            if alternate != query {
                let response = self
                    .api_get(
                        "/search",
                        &[("text", &alternate), ("type", "all"), ("page", "0")],
                    )
                    .await?;
                return Ok(parse_search(&response, &alternate));
            }
        }
        Ok(parsed)
    }
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, AppError> {
        if limit == 0 || query.trim().is_empty() {
            return Ok(vec![]);
        }
        let mut tracks = Vec::new();
        for page in 0..100 {
            let page = page.to_string();
            let result = self
                .api_get(
                    "/search",
                    &[("text", query), ("type", "track"), ("page", &page)],
                )
                .await?;
            if result["result"]["tracks"].is_null() && result["result"].is_object() {
                break;
            }
            let entries = result["result"]["tracks"]["results"]
                .as_array()
                .ok_or_else(|| failure("invalid Yandex Music search response"))?;
            if entries.is_empty() {
                break;
            }
            tracks.extend(
                entries
                    .iter()
                    .filter_map(parse_track)
                    .take(limit - tracks.len()),
            );
            if tracks.len() == limit {
                break;
            }
            let pager = &result["result"]["tracks"]["pager"];
            if let (Some(total), Some(per_page)) =
                (pager["total"].as_u64(), pager["perPage"].as_u64())
            {
                if (page.parse::<u64>().unwrap_or(0) + 1) * per_page >= total {
                    break;
                }
            } else {
                break;
            }
        }
        Ok(tracks)
    }

    async fn resolve(&self, id: &str) -> Result<StreamInfo, AppError> {
        let id =
            track_id(id).ok_or_else(|| AppError::Source("invalid Yandex Music track ID".into()))?;
        let data = self
            .api_get(&format!("/tracks/{id}/download-info"), &[])
            .await?;
        let entries = data["result"]
            .as_array()
            .ok_or_else(|| failure("invalid Yandex Music download info"))?;
        let best = best_download(entries).ok_or_else(|| AppError::SourceUnavailable {
            kind: StreamFailureKind::UnsupportedFormat,
            message: "no full, supported Yandex Music stream available".into(),
        })?;
        let url = trusted_url(best["downloadInfoUrl"].as_str().unwrap()).unwrap();
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|_| failure("Yandex Music download info request failed"))?;
        if !response.status().is_success() {
            return Err(failure("Yandex Music download info request rejected"));
        }
        let xml = response
            .text()
            .await
            .map_err(|_| failure("invalid Yandex Music download info"))?;
        let url =
            direct_link(&xml).ok_or_else(|| failure("invalid Yandex Music direct link data"))?;
        Ok(StreamInfo {
            url,
            mime: "audio/mpeg".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn recovery_budget_bounds_wire_requests() {
        use crate::recommendations::candidates::budget::with_provider_call_budget;
        use crate::recommendations::providers::{
            yandex::YandexRecommendationProvider, RegisteredProvider,
        };
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let server_requests = requests.clone();
        let server_stop = stop.clone();
        let server = std::thread::spawn(move || {
            while !server_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let mut data = [0; 8192];
                        let n = stream.read(&mut data).unwrap();
                        let request = String::from_utf8_lossy(&data[..n]).into_owned();
                        let is_post = request.starts_with("POST ");
                        server_requests.lock().unwrap().push(request);
                        let (status, body) = if is_post {
                            ("503 Service Unavailable", "{}")
                        } else {
                            (
                                "200 OK",
                                r#"{"result":{"tracks":{"results":[{"id":"1","title":"Track","available":true}],"pager":{"total":100,"perPage":1}}}}"#,
                            )
                        };
                        write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("mock server: {error}"),
                }
            }
        });

        let mut source = YandexSource::new().unwrap();
        source.test_endpoint = Some(endpoint);
        let adapter = Arc::new(YandexRecommendationProvider::new(Arc::new(source)));
        let registered = RegisteredProvider {
            id: "yandex",
            enabled: true,
            catalog: adapter.clone(),
            recommendations: adapter.clone(),
            resolver: adapter,
        };
        // Two search pages consume two slots; the third page is denied before send.
        let (provider, pagination_budget) =
            with_provider_call_budget(registered.clone(), 2, Arc::new(AtomicBool::new(false)));
        assert!(provider.catalog.search_tracks("test", 10).await.is_err());
        assert_eq!(pagination_budget.count(), 2);
        assert_eq!(requests.lock().unwrap().len(), 2);
        // A failed POST still consumes a slot, and exhaustion prevents another request.
        let (provider, budget) =
            with_provider_call_budget(registered, 1, Arc::new(AtomicBool::new(false)));
        assert!(provider
            .recommendations
            .russian_track_radio("1", 1)
            .await
            .is_err());
        assert_eq!(budget.count(), 1);
        assert_eq!(requests.lock().unwrap().len(), 3);
        assert!(provider
            .recommendations
            .russian_track_radio("1", 1)
            .await
            .is_err());
        assert_eq!(requests.lock().unwrap().len(), 3);
        {
            let requests = requests.lock().unwrap();
            assert!(requests[0].starts_with("GET /search?"));
            assert!(requests[0].contains("page=0"));
            assert!(requests[1].contains("page=1"));
            assert!(requests[2].starts_with("POST /rotor/session/new "));
        }

        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn rotor_payload_and_ids_are_constrained() {
        let (body, seeds) = rotor_seed_payload(RotorSeed::Track("ym:123")).unwrap();
        assert_eq!(
            body,
            json!({"seeds":["track:123", "settingLanguage:russian"], "includeWaveModel":true, "incognito":true})
        );
        assert_eq!(seeds[0], "track:123");
        assert_eq!(
            rotor_seed_payload(RotorSeed::Artist("42")).unwrap().1[0],
            "artist:42"
        );
        for id in ["", "ym:", "12/3", " 123", "123?x"] {
            assert!(rotor_seed_payload(RotorSeed::Track(id)).is_err());
        }
        for id in ["", ".", "..", "a/b", "a%2fb", "a?b", "a#b", "a b", "a\\b"] {
            assert!(!valid_rotor_session_id(id));
        }
        assert!(valid_rotor_session_id("abc-123_X"));
    }

    #[test]
    fn rotor_page_requires_acknowledgement_and_preserves_response() {
        let seeds = vec!["track:123".to_owned(), "settingLanguage:russian".to_owned()];
        let response = json!({"result":{"radioSessionId":"session-1", "acceptedSeeds":["track:123", "settingLanguage:russian", {"other":true}], "sequence":[{"track":{"id":1,"title":"Song","available":true}}, {"track":{"id":2,"title":"Unavailable","available":false}}]}});
        let page = parse_rotor_page(&response, None, Some(&seeds)).unwrap();
        assert_eq!(page.session_id, "session-1");
        assert_eq!(
            page.accepted_seeds.unwrap(),
            response["result"]["acceptedSeeds"]
                .as_array()
                .unwrap()
                .clone()
        );
        assert_eq!(page.raw_count, 2);
        assert_eq!(page.tracks.len(), 1);
        assert!(!page.terminated);
        let mut actual_shape = response.clone();
        actual_shape["result"]["acceptedSeeds"] = json!([
            {"type":"settingLanguage", "value":"russian"},
            {"type":"track", "value":"123"}
        ]);
        assert!(parse_rotor_page(&actual_shape, None, Some(&seeds)).is_ok());
        actual_shape["result"]["acceptedSeeds"] = json!([
            {"type":"artist", "value":"42"},
            {"type":"settingLanguage", "value":"russian"}
        ]);
        let artist_seeds = vec!["artist:42".to_owned(), "settingLanguage:russian".to_owned()];
        assert!(parse_rotor_page(&actual_shape, None, Some(&artist_seeds)).is_ok());
        for accepted in [
            json!([]),
            json!(["track:123"]),
            json!([{"seed":"track:123"}, "settingLanguage:russian"]),
            json!([{"type":"track", "value":"123"}, {"type":"settingLanguage", "value":"not-russian"}]),
            Value::Null,
        ] {
            let mut bad = response.clone();
            bad["result"]["acceptedSeeds"] = accepted;
            assert!(parse_rotor_page(&bad, None, Some(&seeds)).is_err());
        }
        let ended = parse_rotor_page(
            &json!({"result":{"unknownSession":true}}),
            Some("abc"),
            None,
        )
        .unwrap();
        assert!(ended.terminated);
        assert_eq!(ended.raw_count, 0);
        assert!(ended.accepted_seeds.is_none());
        assert!(parse_rotor_page(
            &json!({"result":{"radioSessionId":"other", "sequence":[]}}),
            Some("abc"),
            None
        )
        .is_err());
        assert!(parse_rotor_page(
            &json!({"result":{"radioSessionId":"../bad", "sequence":[]}}),
            None,
            None
        )
        .is_err());
    }

    #[test]
    fn preserves_structured_artist_credits() {
        let track = parse_track(&json!({
            "id": 1, "title": "Song", "available": true,
            "artists": [
                {"id": 42, "name": "Earth, Wind & Fire"},
                {"id": "99", "name": "Guest"},
                {"name": "No ID"},
                {"id": 100, "name": "  "}
            ]
        }))
        .unwrap();
        assert_eq!(track.artist_id.as_deref(), Some("42"));
        assert_eq!(
            track.artist_credits,
            vec![
                ArtistCredit {
                    name: "Earth, Wind & Fire".into(),
                    id: Some("42".into())
                },
                ArtistCredit {
                    name: "Guest".into(),
                    id: Some("99".into())
                },
                ArtistCredit {
                    name: "No ID".into(),
                    id: None
                },
            ]
        );
        let serialized = serde_json::to_value(&track).unwrap();
        let restored: Track = serde_json::from_value(serialized).unwrap();
        assert_eq!(restored.artist_credits, track.artist_credits);
        let identity =
            crate::recommendations::models::TrackIdentity::from_source_track(&track, "yandex");
        assert_eq!(identity.artists.len(), 3);
        assert_eq!(identity.artists[0].name, "Earth, Wind & Fire");
        assert_eq!(identity.artists[1].id.0, "bzd:artist:yandex:99");
        assert!(identity.artists[2].external_refs.is_empty());
    }

    #[test]
    #[ignore = "requires Yandex Music credentials and network access"]
    fn live_recent_artist_tracks() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let source = YandexSource::new().unwrap();
            let result = source.search_catalog("noize mc", 20).await.unwrap();
            let Some(SearchItem::Artist(artist)) = result.best else {
                panic!("artist not found")
            };
            let tracks = source.artist_recent_tracks(&artist.id).await.unwrap();
            assert!(!tracks.is_empty(), "no recent tracks returned");
            eprintln!(
                "{}: {} tracks; first: {}",
                artist.name,
                tracks.len(),
                tracks[0].title
            );
        });
    }

    #[test]
    fn parses_real_search_fixtures() {
        for (fixture, intent) in [
            (
                include_str!("../../tests/fixtures/yandex-eminem.json"),
                "artist",
            ),
            (
                include_str!("../../tests/fixtures/yandex-stan.json"),
                "track",
            ),
            (
                include_str!("../../tests/fixtures/yandex-kino-cyrillic.json"),
                "artist",
            ),
            (
                include_str!("../../tests/fixtures/yandex-queen.json"),
                "artist",
            ),
        ] {
            let data: Value = serde_json::from_str(fixture).unwrap();
            let result = parse_search(&data, "");
            assert_eq!(result.intent, intent);
            assert!(result.best.is_some());
            assert!(!result.tracks.is_empty());
            assert!(!result.artists.is_empty());
            assert!(!result.albums.is_empty());
        }
    }

    #[test]
    fn normalizes_and_swaps_keyboard_layout() {
        assert_eq!(normalize_query("  ＥＭＩＮＥＭ\tЁж  "), "eminem еж");
        assert_eq!(swap_layout("уьштуь"), "eminem");
        assert_eq!(swap_layout("eminem"), "уьштуь");
    }

    #[test]
    fn exact_artist_takes_priority_over_other_best() {
        let data = json!({"result": {"best": {"type":"track", "result": {"id":1,"title":"Name","available":true}}, "artists":{"results":[{"id":2,"name":"Три дня дождя"}]}, "tracks":{"results":[]}, "albums":{"results":[]}}});
        let result = parse_search(&data, "ТРИ ДНЯ ДОЖДЯ");
        assert_eq!(result.intent, "artist");
        assert!(matches!(result.best, Some(SearchItem::Artist(_))));
        let real: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/yandex-tri-dnya-dozhdya.json"
        ))
        .unwrap();
        let result = parse_search(&real, "три дня дождя");
        assert_eq!(result.intent, "artist");
        assert!(
            matches!(result.best, Some(SearchItem::Artist(artist)) if normalize_query(&artist.name) == "три дня дождя")
        );
    }

    #[test]
    #[ignore = "requires Yandex Music credentials and network access"]
    fn live_search_checklist() {
        let soundcloud = crate::sources::soundcloud::SoundCloudSource::new().unwrap();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let yandex = std::sync::Arc::new(YandexSource::new().unwrap());
            for query in [
                "eminem",
                "эминем",
                "stan",
                "eminem stan",
                "уьштуь",
                "кино",
                "kino",
                "queen",
                "dua lipa",
                "emenim",
                "asdfgh",
            ] {
                let started = std::time::Instant::now();
                let ym_source = yandex.clone();
                let ym = tokio::spawn(async move {
                    let result = tokio::time::timeout(
                        Duration::from_secs(3),
                        ym_source.search_catalog(query, 20),
                    )
                    .await;
                    (started.elapsed().as_millis(), result)
                });
                let sc = tokio::time::timeout(Duration::from_secs(4), soundcloud.search(query, 20))
                    .await;
                let (first_ms, ym) = ym.await.unwrap();
                match ym {
                    Ok(Ok(ym)) => {
                        let best = match &ym.best {
                            Some(SearchItem::Artist(artist)) => artist.name.as_str(),
                            Some(SearchItem::Track(track)) => track.title.as_str(),
                            Some(SearchItem::Album(album)) => album.title.as_str(),
                            None => "-",
                        };
                        let sc_count = match sc {
                            Ok(Ok(tracks)) => tracks.len().to_string(),
                            _ => "error".into(),
                        };
                        eprintln!(
                            "{query} | {} | {} | {} | {} | {} | {} | {} | {best}",
                            ym.intent,
                            ym.tracks.len(),
                            ym.artists.len(),
                            ym.albums.len(),
                            sc_count,
                            first_ms,
                            started.elapsed().as_millis()
                        );
                    }
                    _ => eprintln!(
                        "{query} | yandex error | full_ms={}",
                        started.elapsed().as_millis()
                    ),
                }
            }
        });
    }

    #[test]
    #[ignore = "requires Yandex Music credentials in the OS credential store and network access"]
    fn live_search_all_shapes() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let source = YandexSource::new().unwrap();
            for query in ["eminem", "stan", "кино", "queen", "три дня дождя"] {
                let started = std::time::Instant::now();
                let response = source
                    .api_get(
                        "/search",
                        &[("text", query), ("type", "all"), ("page", "0")],
                    )
                    .await;
                let response = match response {
                    Ok(value) => value,
                    Err(err) => {
                        eprintln!("{query}: {err}");
                        continue;
                    }
                };
                let result = &response["result"];
                let count = |kind: &str| result[kind]["results"].as_array().map_or(0, Vec::len);
                eprintln!(
                    "{query}: best={}, tracks={}, artists={}, albums={}, elapsed_ms={}",
                    result["best"]["type"].as_str().unwrap_or("none"),
                    count("tracks"),
                    count("artists"),
                    count("albums"),
                    started.elapsed().as_millis()
                );
                fn catalog_fields(value: &Value) -> Value {
                    match value {
                        Value::Object(map) => Value::Object(
                            map.iter()
                                .filter(|(key, _)| {
                                    matches!(
                                        key.as_str(),
                                        "result"
                                            | "best"
                                            | "type"
                                            | "tracks"
                                            | "artists"
                                            | "albums"
                                            | "results"
                                            | "id"
                                            | "title"
                                            | "name"
                                            | "available"
                                            | "durationMs"
                                            | "coverUri"
                                            | "year"
                                    )
                                })
                                .map(|(key, value)| (key.clone(), catalog_fields(value)))
                                .collect(),
                        ),
                        Value::Array(values) => {
                            Value::Array(values.iter().map(catalog_fields).collect())
                        }
                        other => other.clone(),
                    }
                }
                let directory =
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
                std::fs::create_dir_all(&directory).unwrap();
                let filename = match query {
                    "кино" => "kino-cyrillic",
                    "три дня дождя" => "tri-dnya-dozhdya",
                    other => other,
                };
                std::fs::write(
                    directory.join(format!("yandex-{filename}.json")),
                    serde_json::to_vec_pretty(&catalog_fields(&response)).unwrap(),
                )
                .unwrap();
            }
        });
    }

    #[test]
    fn parses_track_release_year_when_available() {
        let track = parse_track(&json!({"id":123,"title":"Song","available":true,
            "albums":[{"year":2021}]}))
        .unwrap();
        assert_eq!(track.release_year, Some(2021));
        let missing = parse_track(&json!({"id":123,"title":"Song","available":true})).unwrap();
        assert_eq!(missing.release_year, None);
    }

    #[test]
    fn parses_available_track_and_stable_id() {
        let track = parse_track(&json!({"id":"123", "title":"Song", "artists":[{"id":42,"name":"Artist"}], "available":true, "durationMs":1234})).unwrap();
        assert_eq!(track.id, "ym:123");
        assert_eq!(track.artist, "Artist");
        assert_eq!(track.artist_id.as_deref(), Some("42"));
        assert!(track.avatar_url.is_none());
        assert_eq!(track.duration_ms, 1234);
        assert!(parse_track(&json!({"id":"123", "title":"Song", "available":false})).is_none());
        assert!(track_id("ym:123/other").is_none());
        assert!(track_id("sc:123").is_none());
    }

    #[test]
    fn parses_yandex_track_and_album_genres() {
        let album_genre = parse_track(&json!({"id":123,"title":"Song","available":true,
            "albums":[{"genre":"rock"}]}))
        .unwrap();
        assert_eq!(album_genre.genres, ["rock"]);
        assert_eq!(album_genre.genre_source.as_deref(), Some("yandex"));
        assert_eq!(
            album_genre.genre_source_level,
            Some(GenreSourceLevel::Album)
        );
        let track_genre = parse_track(&json!({"id":123,"title":"Song","available":true,
            "genre":"hip-hop", "albums":[{"genre":"rock"}]}))
        .unwrap();
        assert_eq!(track_genre.genres, ["hip-hop"]);
        assert_eq!(
            track_genre.genre_source_level,
            Some(GenreSourceLevel::Track)
        );
        let identity = crate::recommendations::models::TrackIdentity::from_source_track(
            &album_genre,
            "yandex",
        );
        assert_eq!(identity.genre_source_level, Some(GenreSourceLevel::Album));
        let missing = parse_track(&json!({"id":123,"title":"Song","available":true})).unwrap();
        assert!(missing.genres.is_empty());
        assert_eq!(missing.genre_source.as_deref(), Some("unknown"));
        assert_eq!(missing.genre_source_level, None);
        let blank = parse_track(&json!({"id":123,"title":"Song","available":true,
            "genre":" ", "albums":[{"genre":"rock"}]}))
        .unwrap();
        assert!(blank.genres.is_empty());
        assert_eq!(blank.genre_source_level, None);
    }

    #[test]
    #[ignore = "requires Yandex Music credentials and network access"]
    fn live_search_album_genre() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let source = YandexSource::new().unwrap();
            let response = source
                .api_get(
                    "/search",
                    &[("text", "queen"), ("type", "track"), ("page", "0")],
                )
                .await
                .unwrap();
            let tracks = response["result"]["tracks"]["results"].as_array().unwrap();
            let with_genre = tracks
                .iter()
                .filter_map(parse_track)
                .filter(|track| !track.genres.is_empty())
                .count();
            eprintln!("tracks with Yandex genre: {with_genre}/{}", tracks.len());
            assert!(with_genre > 0, "no genres returned by Yandex");
        });
    }

    #[test]
    fn parses_artist_avatar_from_brief_info_cover() {
        let artist = json!({"cover":{"uri":"avatars.yandex.net/get-artist/%%"}});
        assert_eq!(
            parse_artist_avatar_url(&artist).as_deref(),
            Some("https://avatars.yandex.net/get-artist/200x200")
        );
        assert!(parse_artist_avatar_url(&json!({"cover":{"uri":"example.org/image"}})).is_none());
    }

    #[test]
    fn yandex_cover_is_allowed_by_image_fetcher() {
        let track = parse_track(&json!({"id":"123", "title":"Song", "available":true,
            "coverUri":"music-avatars.music.yandex.net/get-music-content/cover/%%"}))
        .unwrap();
        let url = Url::parse(track.thumbnail_url.as_deref().unwrap()).unwrap();
        assert!(crate::commands::is_allowed_image_host(
            url.host_str().unwrap()
        ));
    }

    #[test]
    #[ignore = "requires a Yandex Music account connected in the OS credential store and network access"]
    fn live_search_resolve_and_range() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let source = YandexSource::new().unwrap();
            let tracks = source.search("Eminem Lose Yourself", 5).await.unwrap();
            assert!(!tracks.is_empty(), "search returned no playable tracks");
            let stream_client = Client::builder()
                .no_proxy()
                .user_agent("Yandex-Music-API")
                .timeout(Duration::from_secs(20))
                .build()
                .unwrap();
            let mut cover_ok = false;
            if let Some(cover) = tracks
                .iter()
                .find_map(|track| track.thumbnail_url.as_deref())
            {
                let cover_url = Url::parse(cover).unwrap();
                assert!(crate::commands::is_allowed_image_host(
                    cover_url.host_str().unwrap()
                ));
                if let Ok(response) = stream_client.get(cover_url).send().await {
                    cover_ok = response.status().is_success()
                        && response
                            .bytes()
                            .await
                            .map(|bytes| !bytes.is_empty())
                            .unwrap_or(false);
                }
            }
            assert!(cover_ok, "cover image request failed");
            let mut playable = false;
            for track in tracks {
                let stream = match source.resolve(&track.id).await {
                    Ok(stream) => stream,
                    Err(err) => {
                        eprintln!("resolve: {err}");
                        continue;
                    }
                };
                let response = match stream_client
                    .get(&stream.url)
                    .header(reqwest::header::RANGE, "bytes=0-1023")
                    .send()
                    .await
                {
                    Ok(response) => response,
                    Err(_) => {
                        eprintln!("range: network error");
                        continue;
                    }
                };
                eprintln!("range: HTTP {}", response.status());
                if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
                    playable = response
                        .bytes()
                        .await
                        .map(|bytes| !bytes.is_empty())
                        .unwrap_or(false);
                    if playable {
                        break;
                    }
                }
            }
            assert!(
                playable,
                "no result yielded a full stream with HTTP Range support"
            );
        });
    }

    #[test]
    fn constructs_signed_link_and_rejects_untrusted_hosts() {
        let xml = "<download-info><host>storage.yandex.net</host><path>/abc</path><ts>123</ts><s>xyz</s></download-info>";
        let expected =
            "https://storage.yandex.net/get-mp3/f9a64526668963e5f6bcfca5348fed38/123/abc";
        assert_eq!(direct_link(xml).as_deref(), Some(expected));
        assert!(direct_link(&xml.replace("storage.yandex.net", "evil.example")).is_none());
        assert!(trusted_url("https://yandex.net.evil.example/x").is_none());
        assert!(trusted_url("http://storage.yandex.net/x").is_none());
    }

    #[test]
    fn accepts_alphanumeric_timestamp_without_allowing_url_delimiters() {
        let xml = "<download-info><host>api.music.yandex.net</host><path>/abc</path><ts>Ab12cd34</ts><region>1</region><s>xyz</s></download-info>";
        let link = direct_link(xml).expect("alphanumeric timestamp should be accepted");
        assert!(link.contains("/Ab12cd34/abc"));
        for invalid in ["Ab/12", "Ab 12", "Ab?12", "Ab#12", "Ab%12", ""] {
            assert!(direct_link(&xml.replace("Ab12cd34", invalid)).is_none());
        }
    }

    #[test]
    fn selects_only_available_full_mp3() {
        let entries = json!([
            {"codec":"mp3", "preview":false, "bitrateInKbps":128, "downloadInfoUrl":"https://storage.yandex.net/a"},
            {"codec":"mp3", "preview":true, "bitrateInKbps":320, "downloadInfoUrl":"https://storage.yandex.net/b"},
            {"codec":"mp3", "preview":false, "available":false, "bitrateInKbps":320, "downloadInfoUrl":"https://storage.yandex.net/c"},
            {"codec":"aac", "preview":false, "bitrateInKbps":320, "downloadInfoUrl":"https://storage.yandex.net/d"},
            {"codec":"mp3", "preview":false, "bitrateInKbps":320, "downloadInfoUrl":"https://evil.example/e"}
        ]);
        assert_eq!(
            best_download(entries.as_array().unwrap()).unwrap()["bitrateInKbps"],
            128
        );
        assert!(best_download(&entries.as_array().unwrap()[1..]).is_none());
    }
}
