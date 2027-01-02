//! A stand-in for LM Studio and Ollama, so that no test needs a model.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

/// Answers one request: the path, the body, and where to write the reply.
type Answer = dyn Fn(&str, &Value, &mut Connection) + Send + Sync;

pub struct Server {
    pub port: u16,
    asked: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Server {
    pub fn start(answer: impl Fn(&str, &Value, &mut Connection) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(vec![]));
        let (log, answer): (_, Arc<Answer>) = (asked.clone(), Arc::new(answer));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (log, answer) = (log.clone(), answer.clone());
                thread::spawn(move || serve(stream, &log, &*answer));
            }
        });
        Self { port, asked }
    }

    /// The bodies posted to `/chat/completions`, in order.
    pub fn chats(&self) -> Vec<Value> {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|(path, _)| path.ends_with("/chat/completions")).map(|(_, body)| body.clone()).collect()
    }
}

fn serve(stream: TcpStream, log: &Mutex<Vec<(String, Value)>>, answer: &Answer) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut connection = Connection(stream);
    loop {
        let mut first = String::new();
        if reader.read_line(&mut first).unwrap_or(0) == 0 {
            return;
        }
        let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                break;
            }
            if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        let body = serde_json::from_slice(&body).unwrap_or_default();
        log.lock().unwrap().push((path.clone(), body));
        let body = log.lock().unwrap().last().unwrap().1.clone();
        answer(&path, &body, &mut connection);
        if connection.0.take_error().is_err() {
            return;
        }
    }
}

pub struct Connection(TcpStream);

impl Connection {
    pub fn json(&mut self, status: u16, body: &Value) {
        let body = body.to_string();
        let head = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len());
        let _ = self.0.write_all((head + &body).as_bytes());
    }

    /// Starts a stream of events, which ends when the connection does.
    pub fn stream(&mut self) {
        let _ = self.0.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
    }

    pub fn raw(&mut self, bytes: &[u8]) {
        let _ = self.0.write_all(bytes);
    }

    pub fn event(&mut self, event: &Value) {
        self.raw(format!("data: {event}\n\n").as_bytes());
    }

    pub fn text(&mut self, text: &str) {
        self.event(&json!({"choices": [{"delta": {"content": text}}]}));
    }

    /// The end of a reply, and of its connection.
    pub fn done(&mut self, reason: &str) {
        self.event(&json!({"choices": [{"delta": {}, "finish_reason": reason}]}));
        self.raw(b"data: [DONE]\n\n");
        self.hang_up();
    }

    pub fn hang_up(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Write);
    }

    /// Waits for the client to close the connection; whether it did within `limit`.
    pub fn is_closed_within(&mut self, limit: Duration) -> bool {
        self.0.set_read_timeout(Some(limit)).unwrap();
        // Closing with unread data resets the connection instead of ending it.
        match self.0.read(&mut [0; 16]) {
            Ok(read) => read == 0,
            Err(error) => error.kind() == std::io::ErrorKind::ConnectionReset,
        }
    }
}
