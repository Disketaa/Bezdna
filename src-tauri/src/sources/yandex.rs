//! Authenticated Yandex Music search and direct MP3 stream resolution.

use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use hmac::{Hmac, Mac};
use reqwest::{redirect::Policy, Client, Url};
use scraper::{Html, Selector};
use serde_json::Value;
use sha2::Sha256;
use unicode_normalization::UnicodeNormalization;

use super::{
    ArtistCredit, CatalogSearch, GenreSourceLevel, MusicSource, SearchAlbum, SearchArtist,
    SearchItem, StreamFailureKind, StreamInfo, Track,
};
use crate::error::AppError;

const API: &str = "https://api.music.yandex.net";
const SALT: &str = "XGRlBW9FXlekgbPrRHuSiA";
const LYRICS_SIGN_KEY: &[u8] = b"p93jhgh689SBReK6ghtw62";
const MAX_LYRICS_BYTES: usize = 128 * 1024;

fn detect_lyrics_language(text: &str) -> Result<String, &'static str> {
    if text.trim() == "Подключите подписку на Плюс, чтобы видеть тексты песен" {
        return Err("Yandex Plus subscription required for lyrics");
    }
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let words: std::collections::HashSet<String> = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| word.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect();
    if letters < 80 {
        return Err("lyrics contain fewer than 80 letters");
    }
    if words.len() < 12 {
        return Err("lyrics contain fewer than 12 distinct words");
    }
    let info = whatlang::detect(text).ok_or("language detector returned no result")?;
    if info.confidence() < 0.8 {
        return Err("language detection confidence below 0.8");
    }
    Ok(info.lang().code().to_string())
}

pub struct YandexSource {
    http: Client,
}

impl YandexSource {
    /// Construct an independent direct client. The current token is read on each request.
    pub fn new() -> Result<Self, AppError> {
        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .user_agent("Yandex-Music-API")
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| AppError::Source("could not create Yandex Music HTTP client".into()))?;
        Ok(Self { http })
    }

    fn token() -> Result<String, AppError> {
        let token = keyring::Entry::new("bezdna", "yandex-music")
            .and_then(|entry| entry.get_password())
            .map_err(|_| AppError::Source("Yandex Music token unavailable in keyring".into()))?;
        if token.trim().is_empty() {
            return Err(AppError::Source("Yandex Music token is empty".into()));
        }
        Ok(token)
    }

    async fn api_get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, AppError> {
        let token = Self::token()?;
        let response = self
            .http
            .get(format!("{API}{path}"))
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

    /// Detect a single reliable lyrics language without retaining the lyrics.
    pub async fn track_lyrics_language(&self, external_id: &str) -> Result<Option<String>, AppError> {
        let raw = external_id.strip_prefix("ym:").unwrap_or(external_id);
        let mut parts = raw.split(':');
        let id = parts.next().unwrap_or_default();
        if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit())
            || parts.any(|part| part.is_empty() || !part.bytes().all(|c| c.is_ascii_digit()))
        {
            tracing::info!(target: "dive", track_id = external_id, reason = "invalid Yandex track ID", "[LANGUAGE] Lyrics language unavailable");
            return Ok(None);
        }
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .to_string();
        let mut mac = Hmac::<Sha256>::new_from_slice(LYRICS_SIGN_KEY)
            .expect("HMAC accepts any key size");
        mac.update(format!("{id}{timestamp}").as_bytes());
        let sign = BASE64.encode(mac.finalize().into_bytes());
        let response = self.api_get(
            &format!("/tracks/{id}/lyrics"),
            &[("format", "TEXT"), ("timeStamp", &timestamp), ("sign", &sign)],
        ).await.map_err(|error| {
            tracing::info!(target: "dive", track_id = id, %error, reason = "lyrics metadata request failed", "[LANGUAGE] Lyrics language unavailable");
            error
        })?;
        let Some(url) = response["result"]["downloadUrl"].as_str().and_then(trusted_url) else {
            tracing::info!(target: "dive", track_id = id, reason = "lyrics download URL missing or untrusted", "[LANGUAGE] Lyrics language unavailable");
            return Ok(None);
        };
        let mut response = self.http.get(url).send().await.map_err(|_| {
            tracing::info!(target: "dive", track_id = id, reason = "lyrics download request failed", "[LANGUAGE] Lyrics language unavailable");
            failure("lyrics request failed")
        })?;
        if !response.status().is_success() {
            tracing::info!(target: "dive", track_id = id, status = %response.status(), reason = "lyrics download HTTP failure", "[LANGUAGE] Lyrics language unavailable");
            return Ok(None);
        }
        if response.content_length().is_some_and(|len| len > MAX_LYRICS_BYTES as u64) {
            tracing::info!(target: "dive", track_id = id, reason = "lyrics exceed size limit", "[LANGUAGE] Lyrics language unavailable");
            return Ok(None);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| {
            tracing::info!(target: "dive", track_id = id, reason = "lyrics download read failed", "[LANGUAGE] Lyrics language unavailable");
            failure("lyrics read failed")
        })? {
            if bytes.len().saturating_add(chunk.len()) > MAX_LYRICS_BYTES {
                tracing::info!(target: "dive", track_id = id, reason = "lyrics exceed size limit", "[LANGUAGE] Lyrics language unavailable");
                return Ok(None);
            }
            bytes.extend_from_slice(&chunk);
        }
        let result = std::str::from_utf8(&bytes)
            .map_err(|_| "lyrics are not valid UTF-8")
            .and_then(detect_lyrics_language);
        match result {
            Ok(language) => Ok(Some(language)),
            Err(reason) => {
                tracing::info!(target: "dive", track_id = id, reason, "[LANGUAGE] Lyrics language unavailable");
                Ok(None)
            }
        }
    }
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
    /// Fetches tracks from a Yandex Music Rotor station (e.g. `user:onyourwave`,
    /// `track:{id}`, `artist:{id}`, `genre:{genre}`).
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

    /// Fetches similar artists from `/artists/{id}/brief-info`.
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

    /// Returns the raw `/artists/{id}/brief-info` response for diagnostics.
    /// Does not alter any production logic — read-only accessor.
    pub async fn brief_info_raw(&self, id: &str) -> Result<Value, AppError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::Source("invalid artist ID".into()));
        }
        self.api_get(&format!("/artists/{id}/brief-info"), &[]).await
    }

    /// Fetches `stats.lastMonthListeners` from `/artists/{id}/brief-info`.
    /// Returns `None` when the field is missing or the artist ID is invalid.
    pub async fn artist_monthly_listeners(&self, id: &str) -> Result<Option<u64>, AppError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        let response = self.api_get(&format!("/artists/{id}/brief-info"), &[]).await?;
        let listeners = response["result"]["artist"]["stats"]["lastMonthListeners"]
            .as_u64()
            .or_else(|| response["result"]["stats"]["lastMonthListeners"].as_u64());
        Ok(listeners)
    }

    /// Fetches tracks from Yandex Music `/landing3/new-releases`.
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

    /// Fetches metadata for a single Yandex Music track by numeric or `ym:` ID.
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

    #[test]
    fn lyrics_language_rejects_short_or_repetitive_text() {
        assert_eq!(detect_lyrics_language("hello"), Err("lyrics contain fewer than 80 letters"));
        assert_eq!(detect_lyrics_language(&"hello ".repeat(100)), Err("lyrics contain fewer than 12 distinct words"));
        assert_eq!(detect_lyrics_language(""), Err("lyrics contain fewer than 80 letters"));
    }

    #[test]
    fn lyrics_language_detects_a_long_reliable_english_sample() {
        let text = "There was a time when every road seemed open before us, and all the small \
                    adventures of the world were waiting beyond the quiet streets of our old town. \
                    We followed the river through the fields and watched the birds return at sunset.";
        assert_eq!(detect_lyrics_language(text).as_deref(), Ok("eng"));
    }

    #[test]
    fn lyrics_language_rejects_subscription_notice() {
        assert_eq!(
            detect_lyrics_language("Подключите подписку на Плюс, чтобы видеть тексты песен\n"),
            Err("Yandex Plus subscription required for lyrics")
        );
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
