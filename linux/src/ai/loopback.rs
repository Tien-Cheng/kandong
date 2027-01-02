//! The small server on this computer that a browser sign-in comes back to.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use super::{Cancel, Error};

pub struct Loopback {
    listener: TcpListener,
    path: String,
}

impl Loopback {
    /// Listens on 127.0.0.1 only. `port` 0 takes any free one; `path` is like "/auth/callback".
    pub fn new(port: u16, path: &str) -> Result<Self, Error> {
        let failed = |e| Error::Failed(format!("Kandong couldn't wait for the browser: {e}"));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        Ok(Self { listener, path: path.to_owned() })
    }

    pub fn port(&self) -> u16 {
        self.listener.local_addr().map_or(0, |a| a.port())
    }

    /// The callback's query, once the browser sends one that `accepts` takes (its `state` matches,
    /// say). Others are refused and the wait goes on, so a stray page can't end the sign-in.
    pub fn wait(
        &self,
        timeout: Duration,
        cancel: &Cancel,
        accepts: impl Fn(&HashMap<String, String>) -> bool,
    ) -> Result<HashMap<String, String>, Error> {
        let start = Instant::now();
        loop {
            cancel.check()?;
            if start.elapsed() > timeout {
                return Err(Error::Failed("The sign-in wasn't finished in time. Try again.".into()));
            }
            let Ok((mut stream, _)) = self.listener.accept() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            _ = stream.set_nonblocking(false);
            _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut line = String::new();
            // A browser may open a connection it doesn't use.
            if BufReader::new((&mut stream).take(16 * 1024)).read_line(&mut line).is_err() {
                continue;
            }
            let query = self.query(&line).filter(|query| accepts(query));
            let (status, message) = match &query {
                Some(_) => ("200 OK", "You can close this tab and go back to Kandong."),
                None => ("404 Not Found", "This isn't the page Kandong is waiting for."),
            };
            let page = format!(
                "<!doctype html><meta charset=utf-8><title>Kandong</title><body style=\"font:18px system-ui;margin:20vh auto;max-width:30em;text-align:center\">{message}"
            );
            _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                page.len()
            );
            if let Some(query) = query {
                return Ok(query);
            }
        }
    }

    fn query(&self, line: &str) -> Option<HashMap<String, String>> {
        let target = line.strip_prefix("GET ")?.split(' ').next()?;
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let decode = |text: &str| Some(gtk::glib::Uri::unescape_string(&text.replace('+', " "), None)?.to_string());
        let pairs = query.split('&').filter_map(|pair| pair.split_once('=')).filter_map(|(k, v)| Some((decode(k)?, decode(v)?)));
        let mut fields = HashMap::new();
        // A field given twice could be read one way here and another way elsewhere.
        let is_clear = pairs.into_iter().all(|(name, value)| fields.insert(name, value).is_none());
        (path == self.path && is_clear).then_some(fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn waits_for_the_right_callback() {
        let server = Loopback::new(0, "/callback").unwrap();
        let port = server.port();
        let browser = std::thread::spawn(move || {
            ["/favicon.ico", "/callback?state=bad&code=x", "/callback?state=x&state=s&code=y", "/callback?state=s&code=a%2Bb+c"]
                .map(|target| {
                    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
                    write!(stream, "GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                    let mut answer = String::new();
                    _ = stream.read_to_string(&mut answer);
                    answer[9..12].to_owned()
                })
        });
        let query =
            server.wait(Duration::from_secs(5), &Cancel::default(), |q| q.get("state").is_some_and(|s| s == "s")).unwrap();
        assert_eq!(query["code"], "a+b c");
        assert_eq!(browser.join().unwrap(), ["404", "404", "404", "200"]);
        let cancel = Cancel::default();
        cancel.cancel();
        assert_eq!(server.wait(Duration::from_secs(5), &cancel, |_| true).unwrap_err(), Error::Cancelled);
    }
}
