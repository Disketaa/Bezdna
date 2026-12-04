use tracing_subscriber::EnvFilter;

pub struct LoggingGuard {
    _private: (),
}

impl LoggingGuard {
    pub fn init() -> Self {
        let filter = EnvFilter::try_from_default_env()
            .or_else(|_| EnvFilter::try_new("info,wry=off"))
            .unwrap_or_else(|_| EnvFilter::new("info,wry=off"));

        #[cfg(not(debug_assertions))]
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false)
            .with_writer(std::io::stderr)
            .try_init();

        #[cfg(debug_assertions)]
        {
            use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, Layer};

            let stderr = tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_writer(std::io::stderr)
                .with_filter(filter);
            let dive = dive_history::DiveLayer.with_filter(tracing_subscriber::filter::filter_fn(
                |metadata| metadata.target() == "dive",
            ));
            let _ = tracing_subscriber::registry()
                .with(stderr)
                .with(dive)
                .try_init();
        }

        Self { _private: () }
    }
}

#[cfg(debug_assertions)]
mod dive_history {
    use std::collections::VecDeque;
    use std::fmt::{self, Write};
    use std::sync::{Mutex, OnceLock};
    use std::time::{SystemTime, UNIX_EPOCH};

    use serde::Serialize;
    use tracing::{
        field::{Field, Visit},
        Event, Subscriber,
    };
    use tracing_subscriber::{layer::Context, Layer};

    const MAX_ENTRIES: usize = 512;
    const MAX_MESSAGE_BYTES: usize = 2048;

    #[derive(Clone, Serialize)]
    pub struct DiveLogEntry {
        pub timestamp_ms: u64,
        pub level: &'static str,
        pub message: String,
    }

    static HISTORY: OnceLock<Mutex<VecDeque<DiveLogEntry>>> = OnceLock::new();

    fn history() -> &'static Mutex<VecDeque<DiveLogEntry>> {
        HISTORY.get_or_init(|| Mutex::new(VecDeque::new()))
    }

    pub fn snapshot() -> Vec<DiveLogEntry> {
        history()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    // Limit during formatting, not only after allocating the formatted event.
    #[derive(Default)]
    struct BoundedMessage(String);

    impl Write for BoundedMessage {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            let mut end = value
                .len()
                .min(MAX_MESSAGE_BYTES.saturating_sub(self.0.len()));
            while !value.is_char_boundary(end) {
                end -= 1;
            }
            self.0.push_str(&value[..end]);
            Ok(())
        }
    }

    impl Visit for BoundedMessage {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            if !self.0.is_empty() {
                let _ = self.write_str(" ");
            }
            if field.name() != "message" {
                let _ = write!(self, "{}=", field.name());
            }
            let _ = write!(self, "{value:?}");
        }
    }

    pub struct DiveLayer;

    impl<S: Subscriber> Layer<S> for DiveLayer {
        fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
            let mut message = BoundedMessage::default();
            event.record(&mut message);
            let timestamp_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(u64::MAX as u128) as u64;
            let entry = DiveLogEntry {
                timestamp_ms,
                level: event.metadata().level().as_str(),
                message: message.0,
            };
            let mut entries = history().lock().unwrap_or_else(|e| e.into_inner());
            if entries.len() == MAX_ENTRIES {
                entries.pop_front();
            }
            entries.push_back(entry);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tracing_subscriber::{layer::SubscriberExt, Layer};

        #[test]
        fn captures_only_dive_and_bounds_history() {
            history().lock().unwrap().clear();
            let subscriber = tracing_subscriber::registry().with(DiveLayer.with_filter(
                tracing_subscriber::filter::filter_fn(|metadata| metadata.target() == "dive"),
            ));
            tracing::subscriber::with_default(subscriber, || {
                tracing::info!(target: "other", "not captured");
                tracing::debug!(target: "dive", "{}", "я".repeat(MAX_MESSAGE_BYTES));
                assert!(snapshot()[0].message.len() <= MAX_MESSAGE_BYTES);
                for i in 0..=MAX_ENTRIES {
                    tracing::debug!(target: "dive", index = i, "entry");
                }
            });
            let entries = snapshot();
            assert_eq!(entries.len(), MAX_ENTRIES);
            assert!(entries
                .iter()
                .all(|entry| entry.message.len() <= MAX_MESSAGE_BYTES && entry.level == "DEBUG"));
            assert!(entries[0].message.contains("index=1"));
            assert!(entries.last().unwrap().message.contains("index=512"));
        }
    }
}

#[cfg(debug_assertions)]
#[tauri::command]
pub fn dive_log_snapshot() -> Vec<dive_history::DiveLogEntry> {
    dive_history::snapshot()
}
