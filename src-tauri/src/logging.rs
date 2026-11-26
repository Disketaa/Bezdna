use tracing_subscriber::EnvFilter;

pub struct LoggingGuard {
    _private: (),
}

impl LoggingGuard {
    pub fn init() -> Self {
        let filter = EnvFilter::try_from_default_env()
            .or_else(|_| EnvFilter::try_new("info,wry=off"))
            .unwrap_or_else(|_| EnvFilter::new("info,wry=off"));

        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false)
            .with_writer(std::io::stderr)
            .try_init();

        Self { _private: () }
    }
}
