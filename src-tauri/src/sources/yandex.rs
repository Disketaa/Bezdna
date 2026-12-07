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
#[path = "tests/yandex.rs"]
mod tests;
