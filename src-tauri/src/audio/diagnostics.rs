//! Opt-in, best-effort diagnostic events. Never call from the audio output source.
use std::io::Write;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static SENDER: OnceLock<Option<SyncSender<serde_json::Value>>> = OnceLock::new();

pub(super) fn safe_track_id(id: &str) -> Option<&str> {
    let (provider, value) = id.split_once(':')?;
    if matches!(provider, "ym" | "sc")
        && !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|c| c.is_ascii_digit() || c == b'-')
    {
        Some(id)
    } else {
        None
    }
}

pub(super) fn sender() -> Option<&'static SyncSender<serde_json::Value>> {
    SENDER
        .get_or_init(|| {
            let path = std::env::var_os("MUSICSTREAMER_DIAGNOSTICS_JSONL")?;
            if path.is_empty() {
                return None;
            }
            let (tx, rx) = sync_channel::<serde_json::Value>(256);
            std::thread::Builder::new()
                .name("audio-diagnostics".into())
                .spawn(move || {
                    let Ok(mut file) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                    else {
                        return;
                    };
                    while let Ok(event) = rx.recv() {
                        if serde_json::to_writer(&mut file, &event).is_err()
                            || file.write_all(b"\n").is_err()
                        {
                            break;
                        }
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()
}

pub(super) fn emit(sender: &SyncSender<serde_json::Value>, mut event: serde_json::Value) {
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    event["timestamp_unix_ms"] = timestamp_ms.into();
    let _ = sender.try_send(event);
}

macro_rules! diagnostic {
    ($($json:tt)+) => {
        if let Some(sender) = $crate::audio::diagnostics::sender() {
            $crate::audio::diagnostics::emit(sender, serde_json::json!($($json)+));
        }
    };
}
pub(super) use diagnostic;

#[cfg(test)]
mod tests {
    use super::safe_track_id;

    #[test]
    fn track_id_excludes_urls_and_query_strings() {
        assert_eq!(safe_track_id("ym:12345"), Some("ym:12345"));
        assert_eq!(safe_track_id("sc:12345"), Some("sc:12345"));
        assert_eq!(safe_track_id("ym:12345?token=secret"), None);
        assert_eq!(safe_track_id("https://example.com/audio"), None);
    }
}
