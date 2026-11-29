//! Authenticated Yandex Music search and direct MP3 stream resolution.

use std::time::Duration;

use reqwest::{redirect::Policy, Client, Url};
use scraper::{Html, Selector};
use serde_json::Value;

use super::{MusicSource, StreamFailureKind, StreamInfo, Track};
use crate::error::AppError;

const API: &str = "https://api.music.yandex.net";
const SALT: &str = "XGRlBW9FXlekgbPrRHuSiA";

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
        let token = keyring::Entry::new("music-streamer", "yandex-music")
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
    if track_id(&format!("ym:{id}")).is_none() {
        return None;
    }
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
    let thumbnail_url = value["coverUri"].as_str().and_then(|uri| {
        let url = format!("https://{}", uri.replace("%%", "200x200"));
        trusted_url(&url).map(|_| url)
    });
    Some(Track {
        id: format!("ym:{id}"),
        title: title.into(),
        artist,
        duration_ms: value["durationMs"].as_u64().unwrap_or(0),
        thumbnail_url,
        avatar_url: None,
        permalink_url: None,
        playable: true,
        unavailable_kind: None,
        unavailable_reason: None,
        genres: vec![],
        tags: vec![],
        genre_source: Some(Track::UNKNOWN_GENRE_SOURCE.into()),
        genre_confidence: None,
        recording_mbid: None,
    })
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

#[async_trait::async_trait]
impl MusicSource for YandexSource {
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
    fn parses_available_track_and_stable_id() {
        let track = parse_track(&json!({"id":"123", "title":"Song", "artists":[{"name":"Artist"}], "available":true, "durationMs":1234})).unwrap();
        assert_eq!(track.id, "ym:123");
        assert_eq!(track.artist, "Artist");
        assert_eq!(track.duration_ms, 1234);
        assert!(parse_track(&json!({"id":"123", "title":"Song", "available":false})).is_none());
        assert!(track_id("ym:123/other").is_none());
        assert!(track_id("sc:123").is_none());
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
