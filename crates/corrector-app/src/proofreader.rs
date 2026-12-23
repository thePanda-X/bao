//! Corrects whole texts: with the network inside Corrector, and with a larger model in Ollama if the user names one.
//! Nothing leaves this computer.

use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use corrector_core::tagger::{MARGINS, Network};
use corrector_core::{Draft, Proposal};
use serde::Deserialize;
use serde_json::json;
use ureq::Agent;

use crate::Result;
use crate::platform::{self, Focus};
use crate::worker::Worker;

const DEFAULT_PORT: u16 = 11434;
const PROMPT: &str = include_str!("prompt.txt");
/// Texts and their corrections, which teach by example what to leave alone.
const EXAMPLES: [(&str, &str); 5] = [
    (
        "oye estoy escribiend opero no me sale bien, me ayudas con esto",
        "Oye, estoy escribiendo, pero no me sale bien. ¿Me ayudas con esto?",
    ),
    (
        "Luego tengo una call con el manager, idk cuánto va a durar.",
        "Luego tengo una call con el manager, idk cuánto va a durar.",
    ),
    (
        "thx for teh help,my brother have a new car and he like it alot",
        "Thx for the help, my brother has a new car and he likes it a lot",
    ),
    (
        "las chico me a dicho que es un abuena idea y que ellos quiere venir",
        "Los chicos me han dicho que es una buena idea y que ellos quieren venir",
    ),
    ("Run git pull and check whether the build still fails.", "Run git pull and check whether the build still fails."),
];

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
/// The first answer also waits until the model is loaded from disk.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the model stays in memory after its last use.
const KEEP_LOADED: Duration = Duration::from_secs(15 * 60);
/// Ollama needs a second or more for longer texts, so the network's fixes are shown until its answer is there.
const LONG_TEXT: usize = 400;
/// Time between attempts to find or start Ollama.
const RETRY: Duration = Duration::from_secs(30);

/// What reads the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checker {
    /// Only the quick engine, for spelling.
    None,
    BuiltIn,
    /// The network, and then this model.
    Ollama(String),
}

/// Whether the larger model can be used, for the user to see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready,
    NoOllama,
    NoModel,
}

struct Request {
    draft: Option<Draft>,
    /// What the quick engine found, for when there is no answer.
    fallback: Option<Proposal>,
    focus: Focus,
    turn: u64,
}

/// Works on its own thread, because an answer can take seconds.
#[derive(Clone)]
pub struct Proofreader {
    requests: Sender<Request>,
    /// Counts up whenever earlier requests are of no more use.
    turn: Arc<AtomicU64>,
    checker: Arc<Mutex<Checker>>,
}

impl Proofreader {
    /// Sends proposals on to `worker`, which finds out where to show them.
    pub fn start(worker: Worker, report: impl Fn(Status) + Send + 'static) -> Self {
        let (requests, waiting) = channel();
        let proofreader = Self { requests, turn: Arc::default(), checker: Arc::new(Mutex::new(Checker::None)) };
        let (turn, checker) = (proofreader.turn.clone(), proofreader.checker.clone());
        std::thread::spawn(move || run(&waiting, &turn, &checker, &worker, &report));
        proofreader
    }

    pub fn set_checker(&self, checker: Checker) {
        *self.checker.lock().unwrap_or_else(PoisonError::into_inner) = checker;
        // An empty request, so that the network is loaded and a missing model reported at once.
        self.send(None, None, Focus::current());
    }

    pub fn ask(&self, draft: Option<Draft>, fallback: Option<Proposal>, focus: Focus) {
        self.send(draft, fallback, focus);
    }

    fn send(&self, draft: Option<Draft>, fallback: Option<Proposal>, focus: Focus) {
        let turn = self.turn.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.requests.send(Request { draft, fallback, focus, turn });
    }

    /// The text has changed, so any answer would come too late.
    pub fn cancel(&self) {
        self.turn.fetch_add(1, Ordering::Relaxed);
    }
}

fn run(
    requests: &Receiver<Request>,
    turn: &AtomicU64,
    checker: &Mutex<Checker>,
    worker: &Worker,
    report: &dyn Fn(Status),
) {
    let mut network = None;
    let mut ollama = Ollama::new();
    let mut reported = None;
    while let Ok(Request { draft, mut fallback, focus, turn: asked }) = requests.recv() {
        let is_wanted = || turn.load(Ordering::Relaxed) == asked;
        let is_start = draft.is_none() && fallback.is_none();
        if !is_wanted() && !is_start {
            continue;
        }
        let checker = checker.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if checker != Checker::None {
            let network = network.get_or_insert_with(Network::built_in);
            if let Some(draft) = &draft {
                // The quick engine knows more ways to mistype a word, and the network knows what fits the sentence.
                let text = fallback.as_ref().map_or_else(|| draft.text(), |fixes| draft.text_with(fixes));
                let Some(answer) = network.correct(&text, &MARGINS, &is_wanted) else { continue };
                fallback = draft.compare(&answer).or(fallback);
            }
        }
        let place = |proposal: Option<Proposal>| {
            if let Some(proposal) = proposal {
                worker.place(proposal, focus);
            }
        };
        let Checker::Ollama(model) = checker else {
            place(fallback);
            continue;
        };

        let status = ollama.status(&model);
        if reported != Some(status) {
            reported = Some(status);
            report(status);
        }
        let Some(draft) = draft.filter(|_| status == Status::Ready) else {
            place(fallback);
            continue;
        };
        let is_quick = ollama.is_loaded() && draft.text().len() <= LONG_TEXT;
        if !is_quick {
            place(fallback.clone());
        }
        match ollama.correct(&model, &draft.text(), &is_wanted) {
            Ok(Some(answer)) => place(draft.compare(&answer)),
            Ok(None) => {}
            Err(error) => {
                eprintln!("Cannot proofread: {error}");
                ollama.forget();
                if is_quick {
                    place(fallback);
                }
            }
        }
    }
}

struct Ollama {
    agent: Agent,
    address: String,
    /// The model last found, so that it is not looked for each time.
    found: Option<String>,
    last_answer: Option<Instant>,
    last_problem: Option<(Instant, String, Status)>,
    was_started: bool,
}

#[derive(Deserialize)]
struct Models {
    models: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    name: String,
    /// Set for models that run on someone else's computer.
    #[serde(default)]
    remote_host: Option<String>,
}

#[derive(Deserialize)]
struct Part {
    message: Message,
    done: bool,
    #[serde(default)]
    done_reason: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    content: String,
}

impl Ollama {
    fn new() -> Self {
        let config = Agent::config_builder()
            .proxy(None)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(ANSWER_TIMEOUT))
            .timeout_recv_body(Some(ANSWER_TIMEOUT));
        Self {
            agent: config.build().into(),
            address: format!("http://127.0.0.1:{}", port(std::env::var("OLLAMA_HOST").ok().as_deref())),
            found: None,
            last_answer: None,
            last_problem: None,
            was_started: false,
        }
    }

    fn forget(&mut self) {
        self.found = None;
        self.last_answer = None;
    }

    fn is_loaded(&self) -> bool {
        self.last_answer.is_some_and(|at| at.elapsed() < KEEP_LOADED)
    }

    fn status(&mut self, model: &str) -> Status {
        if self.found.as_deref() == Some(model) {
            return Status::Ready;
        }
        if let Some((at, name, status)) = &self.last_problem
            && name == model
            && at.elapsed() < RETRY
        {
            return *status;
        }
        self.forget();
        let mut models = self.models();
        if models.is_err() && !self.was_started && platform::start_ollama() {
            self.was_started = true;
            let started = Instant::now();
            while models.is_err() && started.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(250));
                models = self.models();
            }
        }
        let status = match models {
            Err(_) => Status::NoOllama,
            Ok(models) if models.iter().any(|name| name == model) => Status::Ready,
            Ok(_) => Status::NoModel,
        };
        if status == Status::Ready {
            self.found = Some(model.to_owned());
            self.last_problem = None;
        } else {
            self.last_problem = Some((Instant::now(), model.to_owned(), status));
        }
        status
    }

    fn models(&self) -> Result<Vec<String>> {
        let text = self.agent.get(format!("{}/api/tags", self.address)).call()?.body_mut().read_to_string()?;
        let models: Models = serde_json::from_str(&text)?;
        Ok(models.models.into_iter().filter(|model| model.remote_host.is_none()).map(|model| model.name).collect())
    }

    /// The corrected text, or `None` if it was no longer wanted.
    fn correct(&mut self, model: &str, text: &str, is_wanted: &dyn Fn() -> bool) -> Result<Option<String>> {
        let message = |role: &str, content: &str| json!({ "role": role, "content": content });
        let mut messages = vec![message("system", PROMPT)];
        for (typed, corrected) in EXAMPLES {
            messages.extend([message("user", typed), message("assistant", corrected)]);
        }
        messages.push(message("user", text));
        let body = json!({
            "model": model,
            "messages": messages,
            "stream": true,
            "think": false,
            "keep_alive": KEEP_LOADED.as_secs(),
            // Room for the longest text twice.
            "options": { "temperature": 0, "num_ctx": 4096, "num_predict": 60 + text.len() },
        });
        let response = self
            .agent
            .post(format!("{}/api/chat", self.address))
            .header("Content-Type", "application/json")
            .send(body.to_string())?;

        let mut answer = String::new();
        for line in BufReader::new(response.into_body().into_reader()).lines() {
            // Hanging up makes Ollama stop.
            if !is_wanted() {
                return Ok(None);
            }
            let part: Part = serde_json::from_str(&line?)?;
            self.last_answer = Some(Instant::now());
            answer += &part.message.content;
            if part.done {
                let is_whole = part.done_reason.as_deref() != Some("length");
                return if is_whole { Ok(Some(answer)) } else { Err("The answer was cut off.".into()) };
            }
        }
        Err("The answer ended early.".into())
    }
}

/// Only the port of Ollama's own setting counts: typed text must never go to another computer.
fn port(ollama_host: Option<&str>) -> u16 {
    let host = ollama_host.unwrap_or_default().trim_end_matches('/');
    host.rsplit_once(':').and_then(|(_, port)| port.parse().ok()).unwrap_or(DEFAULT_PORT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_the_port_from_ollama_host() {
        for (host, expected) in [
            (None, 11434),
            (Some("0.0.0.0"), 11434),
            (Some("127.0.0.1:5000"), 5000),
            (Some("http://example.com:8080/"), 8080),
            (Some("http://example.com"), 11434),
        ] {
            assert_eq!(port(host), expected);
        }
    }
}
