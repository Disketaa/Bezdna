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

fn is_yandex_host(host: &str) -> bool {
    ["yandex.net", "yandex.ru", "yandex.com"]
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

fn image_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let url = attempt.url();
        if attempt.previous().len() < 5
            && url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && url
                .host_str()
                .is_some_and(crate::commands::is_allowed_image_host)
        {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

#[derive(Clone)]
pub struct HttpPool {
    client: Client,
    yandex_client: Client,
    image_client: Client,
    yandex_image_client: Client,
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

        let yandex_client = Client::builder()
            .no_proxy()
            .user_agent("Yandex-Music-API")
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|err| AppError::Audio(format!("yandex http client: {err}")))?;

        let mut image_builder = Client::builder()
            .user_agent(USER_AGENT)
            .redirect(image_redirect_policy())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20));
        if let Some(proxy_url) = proxy {
            image_builder = image_builder.proxy(
                reqwest::Proxy::all(proxy_url)
                    .map_err(|_| AppError::Audio("invalid image proxy".into()))?,
            );
        }
        let image_client = image_builder
            .build()
            .map_err(|_| AppError::Audio("could not create image HTTP client".into()))?;
        let yandex_image_client = Client::builder()
            .no_proxy()
            .user_agent("Yandex-Music-API")
            .redirect(image_redirect_policy())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| AppError::Audio("could not create Yandex image HTTP client".into()))?;

        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("net-pool")
            .enable_all()
            .build()
            .map_err(|err| AppError::Audio(format!("async runtime: {err}")))?;

        Ok(Self {
            client,
            yandex_client,
            image_client,
            yandex_image_client,
            runtime: Arc::new(runtime),
        })
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn client_for_url(&self, url: &str) -> &Client {
        let yandex = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .is_some_and(|host| is_yandex_host(&host));
        if yandex {
            &self.yandex_client
        } else {
            &self.client
        }
    }

    pub fn image_client_for_url(&self, url: &str) -> &Client {
        let yandex = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .is_some_and(|host| is_yandex_host(&host));
        if yandex {
            &self.yandex_image_client
        } else {
            &self.image_client
        }
    }

    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn yandex_host_boundary_requires_domain_separator() {
        assert!(super::is_yandex_host("storage.mds.yandex.net"));
        assert!(!super::is_yandex_host("attackeryandex.net"));
        assert!(!super::is_yandex_host("yandex.net.example.org"));
    }
}
