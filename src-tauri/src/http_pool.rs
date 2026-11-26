//! Shared persistent HTTP client pool and Tokio runtime for all network I/O.
//!
//! Sharing a single `reqwest::Client` keeps TCP + TLS + proxy CONNECT sessions
//! alive across metadata resolution, cover art, manifest fetches, HLS segments,
//! and background prefetching.

use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use tokio::runtime::{Builder, Runtime};

use crate::error::AppError;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Clone)]
pub struct HttpPool {
    client: Client,
    runtime: Arc<Runtime>,
}

impl HttpPool {
    pub fn new(proxy: Option<&str>) -> Result<Self, AppError> {
        let mut builder = Client::builder()
            .user_agent(USER_AGENT)
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20));

        if let Some(proxy_url) = proxy {
            let proxy = reqwest::Proxy::all(proxy_url)
                .map_err(|err| AppError::Audio(format!("invalid proxy: {err}")))?;
            builder = builder.proxy(proxy);
        }

        let client = builder
            .build()
            .map_err(|err| AppError::Audio(format!("http client: {err}")))?;

        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("net-pool")
            .enable_all()
            .build()
            .map_err(|err| AppError::Audio(format!("async runtime: {err}")))?;

        Ok(Self {
            client,
            runtime: Arc::new(runtime),
        })
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }
}
