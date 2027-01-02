//! Requests that can be stopped at any moment.

use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::{Client, Url};
use tokio::runtime::Builder;

use super::{BackendError, Cancel};

/// Waits for `work` on this thread, or until cancelled. Stopping closes its connections, which is how
/// a local server learns to stop generating.
pub fn run<T>(cancel: &Cancel, work: impl Future<Output = Result<T, BackendError>>) -> Result<T, BackendError> {
    let runtime = Builder::new_current_thread().enable_all().build().map_err(|error| BackendError::Failed(error.to_string()))?;
    let result = runtime.block_on(async {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(BackendError::Cancelled),
            result = work => result,
        }
    });
    // Dropping it would wait for a name still being looked up.
    runtime.shutdown_background();
    result
}

/// A client for requests to `url`, good for one `run`.
pub fn client(url: &Url) -> reqwest::Result<Client> {
    let mut client = Client::builder().connect_timeout(Duration::from_secs(10));
    if is_this_computer(url) {
        // A proxy can't reach this computer's own servers. LM Studio and Ollama listen on IPv4 only, and
        // Windows gives `localhost` as IPv6 first, which would hold up each connection.
        client = client.no_proxy().resolve_to_addrs(
            "localhost",
            &[SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), SocketAddr::from((Ipv6Addr::LOCALHOST, 0))],
        );
    }
    client.build()
}

pub fn is_this_computer(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}
