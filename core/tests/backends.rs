//! The OpenAI-compatible Backend against a stand-in server.

mod support;

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use kandong_core::backend::config::{OpenAiConfig, Preset};
use kandong_core::backend::openai::OpenAiBackend;
use kandong_core::backend::{Backend, BackendError, Cancel, Ending, Event, Fix, Status};
use kandong_core::request::{Request, Task};
use serde_json::{Value, json};
use support::{Connection, Server};

fn config(preset: Preset, server: &Server) -> OpenAiConfig {
    let mut config = OpenAiConfig::new(preset, "test");
    config.settings.base_url = format!("http://localhost:{}/v1/", server.port);
    config
}

fn backend(preset: Preset, server: &Server) -> OpenAiBackend {
    OpenAiBackend::new(config(preset, server), None)
}

fn asking(system: &str) -> Request {
    Request { schema: Some(json!({"type": "object"})), ..Request::new(system, "今天") }
}

/// LM Studio 0.4's list: an embedding model, one that isn't loaded, and a loaded one that can think.
fn lm_studio_models() -> Value {
    json!({"models": [
        {"key": "embed", "type": "embedding", "loaded_instances": [{}]},
        {"key": "plain", "type": "llm", "loaded_instances": []},
        {"key": "thinker", "type": "llm", "loaded_instances": [{}],
         "capabilities": {"vision": true, "reasoning": {"allowed_options": ["off", "on"]}}},
    ]})
}

fn lm_studio(reply: impl Fn(&Value, &mut Connection) + Send + Sync + 'static) -> Server {
    Server::start(move |path, body, to| match path {
        "/api/v1/models" => to.json(200, &lm_studio_models()),
        "/v1/chat/completions" => reply(body, to),
        _ => to.json(404, &json!({"error": "Unexpected endpoint or method."})),
    })
}

/// Lists one model, as Ollama does.
fn ollama(reply: impl Fn(&Value, &mut Connection) + Send + Sync + 'static) -> Server {
    Server::start(move |path, body, to| match path {
        "/v1/models" => to.json(200, &json!({"data": [{"id": "qwen3"}]})),
        _ => reply(body, to),
    })
}

fn hello(_: &Value, to: &mut Connection) {
    to.stream();
    to.text("Hello, ");
    to.text("world");
    to.done("stop");
}

/// The error one reply from Ollama leads to.
fn failure(reply: impl Fn(&Value, &mut Connection) + Send + Sync + 'static) -> BackendError {
    backend(Preset::Ollama, &ollama(reply)).complete(&asking(""), &Cancel::new()).unwrap_err()
}

#[test]
fn asks_lm_studio_for_no_more_thinking_than_wanted() {
    let server = lm_studio(hello);
    let all = backend(Preset::LmStudio, &server);
    let cancel = Cancel::new();
    assert_eq!(all.complete(&asking(""), &cancel).unwrap(), "Hello, world");
    all.complete(&Request { task: Task::Explain, ..asking("") }, &cancel).unwrap();
    let mut plain = config(Preset::LmStudio, &server);
    plain.settings.model = "plain".into();
    OpenAiBackend::new(plain, None).complete(&asking(""), &cancel).unwrap();

    let [translate, explain, plain] = &server.chats()[..] else { panic!() };
    assert_eq!(translate["model"], "thinker", "the loaded one");
    assert_eq!(translate["reasoning_effort"], "none");
    assert_eq!(explain["reasoning_effort"], "none", "low becomes off on an on/off model");
    assert_eq!(translate["max_tokens"], 500 * 3 + 2048, "a model that won't think gets a cap");
    assert_eq!(translate["response_format"]["json_schema"]["schema"], json!({"type": "object"}));
    assert_eq!(plain["reasoning_effort"], Value::Null, "one that can't think isn't told how much to");
    assert!(plain["max_tokens"].is_number());
    assert!(server.chats().iter().all(|chat| chat["temperature"].is_null()), "no sampling settings");
    assert!(all.supports_images(&cancel));
}

#[test]
fn understands_lm_studio_before_0_4() {
    for (status, error) in [(404, json!({"error": "Not found"})), (200, json!({"error": "Unexpected endpoint or method."}))] {
        let server = Server::start(move |path, body, to| match path {
            "/api/v0/models" => to.json(
                200,
                &json!({"data": [{"id": "embed", "type": "embeddings"}, {"id": "old", "type": "vlm", "state": "not-loaded"}]}),
            ),
            "/v1/chat/completions" => hello(body, to),
            _ => to.json(status, &error),
        });
        let backend = backend(Preset::LmStudio, &server);
        backend.complete(&asking(""), &Cancel::new()).unwrap();
        let chat = &server.chats()[0];
        assert_eq!(chat["model"], "old");
        assert_eq!(chat["reasoning_effort"], "none", "the setting is still sent");
        assert!(chat["max_tokens"].is_null(), "but no cap, since the model may think anyway");
    }
}

#[test]
fn leaves_other_servers_to_their_models() {
    let server = ollama(hello);
    backend(Preset::Other, &server).complete(&asking(""), &Cancel::new()).unwrap();
    let chat = &server.chats()[0];
    assert_eq!(chat["model"], "qwen3");
    assert!(chat["reasoning_effort"].is_null() && chat["max_tokens"].is_null());
}

#[test]
fn asks_again_without_what_the_server_refuses() {
    let server = ollama(|body, to| {
        if !body["reasoning_effort"].is_null() {
            to.json(400, &json!({"error": {"message": "\"qwen3\" does not support thinking"}}));
        } else if !body["response_format"].is_null() {
            to.json(422, &json!({"error": {"message": "response_format is not supported", "param": "response_format"}}));
        } else {
            hello(body, to);
        }
    });
    assert_eq!(backend(Preset::Ollama, &server).complete(&asking(""), &Cancel::new()).unwrap(), "Hello, world");
    let chats = server.chats();
    assert_eq!(chats.len(), 3);
    assert!(!chats[1]["response_format"].is_null(), "the schema is kept until it is refused");
    assert!(chats[1]["max_tokens"].is_null(), "no cap once the model may think");

    let refused = failure(|_, to| to.json(400, &json!({"error": {"message": "no"}})));
    assert!(matches!(refused, BackendError::Http { status: 400, .. }));
}

#[test]
fn passes_on_the_reply_as_it_comes_in() {
    let server = ollama(|_, to| {
        to.stream();
        to.raw(b": a comment\r\n\r\n");
        to.event(&json!({"choices": [{"delta": {"reasoning": "Hmm"}}]}));
        to.event(&json!({"choices": [{"delta": {"reasoning_content": "Hmm"}}]}));
        // A character cut in two, and Windows line ends.
        let event = format!("data: {}\r\n\r\n", json!({"choices": [{"delta": {"content": "你好"}}]}));
        let cut = event.find('你').unwrap() + 1;
        to.raw(&event.as_bytes()[..cut]);
        thread::sleep(Duration::from_millis(50));
        to.raw(&event.as_bytes()[cut..]);
        to.done("stop");
    });
    let mut events = vec![];
    let ending = backend(Preset::Ollama, &server).respond(&asking(""), &Cancel::new(), &mut |event| {
        events.push(match event {
            Event::Thinking => "(thinking)".to_owned(),
            Event::Text(text) => text.to_owned(),
        });
    });
    assert_eq!(ending, Ok(Ending::Finished));
    assert_eq!(events, ["(thinking)", "你好"]);
}

#[test]
fn says_when_a_reply_is_not_whole() {
    let ending = |reply: fn(&mut Connection)| {
        let server = ollama(move |_, to| {
            to.stream();
            to.text("Hel");
            reply(to);
        });
        backend(Preset::Ollama, &server).respond(&asking(""), &Cancel::new(), &mut |_| {})
    };
    assert_eq!(ending(|to| to.done("content_filter")), Ok(Ending::Incomplete));
    assert_eq!(ending(|to| to.hang_up()), Ok(Ending::Incomplete));
    // Without a line end after it, still the end.
    assert_eq!(
        ending(|to| {
            to.raw(b"data: [DONE]");
            to.hang_up();
        }),
        Ok(Ending::Finished)
    );
    assert_eq!(ending(|to| to.done("length")), Err(BackendError::CutOff { name: "Ollama · qwen3".into() }));
}

#[test]
fn stops_a_reply_that_repeats() {
    let repeating = BackendError::Repeating { name: "Ollama · qwen3".into() };
    let spoken = failure(|_, to| {
        to.stream();
        (0..100).for_each(|_| to.text("Let me check that again. "));
    });
    let thought = failure(|_, to| {
        to.stream();
        (0..100).for_each(|_| to.event(&json!({"choices": [{"delta": {"reasoning": "Let me check that again. "}}]})));
    });
    assert_eq!([spoken, thought], [repeating.clone(), repeating]);
}

#[test]
fn tells_a_text_that_is_too_long_from_other_errors() {
    let long = "The number of tokens to keep exceeds the available context size";
    assert_eq!(failure(move |_, to| to.json(400, &json!({"error": {"message": long}}))), BackendError::ContextTooLong);
    let in_stream = failure(move |_, to| {
        to.stream();
        to.event(&json!({"error": {"message": long}}));
    });
    assert_eq!(in_stream, BackendError::ContextTooLong);
    let crashed = failure(|_, to| {
        to.stream();
        to.event(&json!({"error": {"message": "model crashed"}}));
    });
    assert_eq!(crashed, BackendError::Failed("model crashed".into()));
}

#[test]
fn gives_up_at_the_time_limit() {
    let server = ollama(|_, to| {
        to.stream();
        for at in 0..60 {
            to.text(&format!("{at} "));
            thread::sleep(Duration::from_millis(50));
        }
    });
    let started = Instant::now();
    let backend = backend(Preset::Ollama, &server).with_time_limit(Duration::from_secs(1));
    let error = backend.complete(&asking(""), &Cancel::new()).unwrap_err();
    assert_eq!(error, BackendError::TimedOut { name: "Ollama".into(), seconds: 1 });
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// A local model goes on generating for as long as its connection is open.
#[test]
fn stopping_closes_the_connection() {
    // Before the reply starts, as while the model reads the prompt, and once it has.
    for has_started in [false, true] {
        let (asked, was_asked) = mpsc::channel();
        let (closed, was_closed) = mpsc::channel();
        let server = ollama(move |_, to| {
            if has_started {
                to.stream();
                to.text("Hello");
            }
            asked.send(()).unwrap();
            closed.send(to.is_closed_within(Duration::from_secs(5))).unwrap();
        });
        let backend = backend(Preset::Ollama, &server);
        let cancel = Cancel::new();
        thread::scope(|scope| {
            let answer = scope.spawn(|| backend.complete(&asking(""), &cancel));
            was_asked.recv_timeout(Duration::from_secs(10)).unwrap();
            let started = Instant::now();
            cancel.cancel();
            assert_eq!(answer.join().unwrap(), Err(BackendError::Cancelled));
            assert!(was_closed.recv_timeout(Duration::from_secs(10)).unwrap());
            assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
        });
        assert_eq!(backend.complete(&asking(""), &cancel), Err(BackendError::Cancelled), "it stays stopped");
        assert_eq!(server.chats().len(), 1);
    }
}

#[test]
fn says_nothing_more_once_stopped() {
    // All of it arrives at once, and the app stops at the first sign of life.
    let server = ollama(|_, to| {
        to.stream();
        let thought = json!({"choices": [{"delta": {"reasoning": "Hmm", "content": "Hello"}}]});
        let more = json!({"choices": [{"delta": {"content": " there"}}]});
        to.raw(format!("data: {thought}\n\ndata: {more}\n\ndata: [DONE]\n\n").as_bytes());
        to.hang_up();
    });
    for stops_at in 1..=2 {
        let cancel = Cancel::new();
        let mut events = 0;
        let ending = backend(Preset::Ollama, &server).respond(&asking(""), &cancel, &mut |_| {
            events += 1;
            if events == stops_at {
                cancel.cancel();
            }
        });
        assert_eq!((ending, events), (Err(BackendError::Cancelled), stops_at));
    }
    // Even at the very last moment.
    let server = ollama(hello);
    let cancel = Cancel::new();
    let ending = backend(Preset::Ollama, &server).respond(&asking(""), &cancel, &mut |event| {
        if event == Event::Text("world") {
            cancel.cancel();
        }
    });
    assert_eq!(ending, Err(BackendError::Cancelled));
}

#[test]
fn sends_the_text_to_no_other_server() {
    let other = Server::start(|_, body, to| hello(body, to));
    let elsewhere = format!("http://localhost:{}/v1/chat/completions", other.port);
    let error = failure(move |_, to| {
        to.raw(format!("HTTP/1.1 307 X\r\nLocation: {elsewhere}\r\nContent-Length: 0\r\n\r\n").as_bytes());
    });
    assert!(matches!(error, BackendError::Http { status: 307, .. }), "{error:?}");
    assert!(other.chats().is_empty());

    let moved = Server::start(|path, body, to| match path {
        "/v1/chat/completions" => to.raw(b"HTTP/1.1 307 X\r\nLocation: /v2/chat/completions\r\nContent-Length: 0\r\n\r\n"),
        "/v2/chat/completions" => hello(body, to),
        _ => to.json(200, &json!({"data": [{"id": "qwen3"}]})),
    });
    let reply = backend(Preset::Ollama, &moved).complete(&asking(""), &Cancel::new());
    assert_eq!(reply.as_deref(), Ok("Hello, world"), "elsewhere on the same server is fine");
}

#[test]
fn reads_only_so_much() {
    let endless = failure(|_, to| {
        to.raw(b"HTTP/1.1 500 X\r\nConnection: close\r\n\r\n");
        (0..6).for_each(|_| to.raw(&vec![b'x'; 1 << 20]));
        to.hang_up();
    });
    let BackendError::Http { body, .. } = endless else { panic!("{endless:?}") };
    assert_eq!(body.len(), 4 << 20);
    let rambling = failure(|_, to| {
        to.stream();
        // Nothing in it repeats.
        (0..40).for_each(|at| to.text(&(0..6000).map(|n| format!("{} ", at * 6000 + n)).collect::<String>()));
        to.done("stop");
    });
    assert_eq!(rambling, BackendError::CutOff { name: "Ollama · qwen3".into() });
}

#[test]
fn says_what_is_missing() {
    let cancel = Cancel::new();
    let status = |server: &Server, preset| backend(preset, server).status(&cancel);
    assert_eq!(status(&ollama(hello), Preset::Ollama), Status::Ready { model: "qwen3".into() });
    assert_eq!(status(&lm_studio(hello), Preset::LmStudio), Status::Ready { model: "thinker".into() });

    let empty = Server::start(|_, _, to| to.json(200, &json!({"data": [], "models": []})));
    let message = |status| match status {
        Status::NeedsSetup { message, .. } => message,
        ready => panic!("{ready:?}"),
    };
    assert_eq!(message(status(&empty, Preset::Ollama)), "Ollama lists no models. Set a model name.");
    assert_eq!(message(status(&empty, Preset::LmStudio)), "LM Studio has no models yet. Download one in LM Studio.");
    assert!(matches!(backend(Preset::Ollama, &empty).complete(&asking(""), &cancel), Err(BackendError::NoModel { .. })));

    let locked = Server::start(|_, _, to| to.json(401, &json!({})));
    assert_eq!(message(status(&locked, Preset::Other)), "Other OpenAI-compatible server rejected the API key.");
    assert_eq!(message(status(&locked, Preset::OpenAi)), "Add your OpenAI API key.");
}

#[test]
fn says_when_the_server_is_not_running() {
    // A port that was free a moment ago.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let at = |preset, url: String| {
        let mut config = OpenAiConfig::new(preset, "test");
        config.settings.base_url = url;
        OpenAiBackend::new(config, None)
    };
    let stopped = at(Preset::LmStudio, format!("http://localhost:{port}/v1"));
    let Status::NeedsSetup { fix, .. } = stopped.status(&Cancel::new()) else { panic!() };
    assert_eq!(fix, Some(Fix::OpenLmStudio));
    assert!(stopped.complete(&asking(""), &Cancel::new()).unwrap_err().to_string().contains("start the local server"));
    for url in ["", "localhost:1234/v1", "file:///c:/"] {
        let error = at(Preset::Other, url.into()).complete(&asking(""), &Cancel::new()).unwrap_err();
        assert!(error.to_string().contains("Check the server URL"), "{url}: {error}");
    }
}

#[test]
fn the_first_request_does_not_wait_for_ipv6() {
    let server = ollama(hello);
    // The best of three, as the computer may be busy; waiting for IPv6 takes 300 ms every time.
    let took = (0..3).map(|_| {
        let started = Instant::now();
        backend(Preset::Ollama, &server).complete(&asking(""), &Cancel::new()).unwrap();
        started.elapsed()
    });
    let least = took.min().unwrap();
    assert!(least < Duration::from_millis(250), "{least:?}");
}
