//! Requests that can be stopped at any moment.

use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, Response, Url};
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
    // It may have been cancelled while the last of it was being passed on.
    cancel.check()?;
    result
}

/// As much of a reply's body as is worth reading, whatever a server sends.
pub async fn text(mut response: Response) -> reqwest::Result<String> {
    const LONGEST: usize = 4 << 20;
    let mut body = vec![];
    while let Some(chunk) = response.chunk().await? {
        body.extend_from_slice(&chunk[..chunk.len().min(LONGEST - body.len())]);
        if body.len() == LONGEST {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// A client for requests to `url`, good for one `run`.
pub fn client(url: &Url) -> reqwest::Result<Client> {
    // What the user looks up goes to the server they chose and no other, wherever it points.
    let same_server = Policy::custom(|attempt| {
        let is_same = attempt.previous().first().is_some_and(|first| first.origin() == attempt.url().origin());
        if is_same && attempt.previous().len() < 5 { attempt.follow() } else { attempt.stop() }
    });
    let mut client = Client::builder().connect_timeout(Duration::from_secs(10)).redirect(same_server);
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
