//! A fake of the part of Tailscale's API that `plugins/samples/tailscale` uses, on one local port:
//! the token of an OAuth client and the auth keys of its tailnet, with the answers and limits that
//! <https://tailscale.com/api> documents. No test reaches Tailscale.

use std::net::TcpListener;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use crate::support::fake_github::{Req, json_response, read_request};

pub const CLIENT_ID: &str = "kPLANTEDclient";
pub const CLIENT_SECRET: &str = "tskey-client-kPLANTEDclient-PLANTEDsecret";
/// The tag the OAuth client may use.
pub const TAG: &str = "tag:agent-ci";
const TOKEN: &str = "tskey-api-PLANTEDtoken";

/// An auth key.
#[derive(Debug, Clone)]
pub struct Key {
    pub id: String,
    /// What it was created with.
    pub asked: Value,
}

#[derive(Debug, Default)]
pub struct State {
    /// The keys that still open the tailnet.
    pub keys: Vec<Key>,
    /// How many were made.
    pub made: usize,
    /// `METHOD path` of every request.
    pub requests: Vec<String>,
    /// Every request fails.
    pub down: bool,
    /// The next key is made, and the answer to it is lost.
    pub lose_answer: bool,
}

/// A running fake.
#[derive(Clone)]
pub struct FakeTailscale {
    pub url: String,
    state: Arc<Mutex<State>>,
}

impl FakeTailscale {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let fake = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            state: Arc::default(),
        };
        let shared = fake.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let fake = shared.clone();
                std::thread::spawn(move || {
                    let Ok(Some(req)) = read_request(&mut stream) else {
                        return;
                    };
                    if let Some((status, body)) = fake.answer(&req) {
                        let now = jiff::Timestamp::now().as_second();
                        let _ = json_response(&mut stream, status, &body, now);
                    }
                });
            }
        });
        fake
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// The answer to `req`; `None` closes the connection without one.
    fn answer(&self, req: &Req) -> Option<(u16, Value)> {
        let mut state = self.state();
        state.requests.push(format!("{} {}", req.method, req.path));
        let no = |status, message: &str| Some((status, json!({ "message": message })));
        if state.down {
            return no(500, "internal error");
        }
        if (req.method.as_str(), req.path.as_str()) == ("POST", "/api/v2/oauth/token") {
            let form = req.form();
            let sent = |name: &str| form.get(name).map(String::as_str);
            if sent("client_id") != Some(CLIENT_ID) || sent("client_secret") != Some(CLIENT_SECRET)
            {
                return no(401, "API token invalid");
            }
            return Some((
                200,
                json!({ "access_token": TOKEN, "token_type": "Bearer", "expires_in": 3600,
                        "scope": "auth_keys" }),
            ));
        }
        if req.header("authorization") != Some(&format!("Bearer {TOKEN}")) {
            return no(401, "API token invalid");
        }
        let Some(rest) = req.path.strip_prefix("/api/v2/tailnet/-/keys") else {
            return no(404, "tailnet not found");
        };
        match (req.method.as_str(), rest) {
            ("POST", "") => {
                let asked = req.json();
                let description = asked["description"].as_str().unwrap_or_default();
                if description.len() > 50
                    || !description
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ' ')
                {
                    return no(400, "invalid description");
                }
                let tags = &asked["capabilities"]["devices"]["create"]["tags"];
                if *tags != json!([TAG]) {
                    return no(400, "requested tags are invalid or not permitted");
                }
                state.made += 1;
                let id = format!("k{}CNTRL", state.made);
                let key = format!("tskey-auth-{id}-PLANTED");
                state.keys.push(Key {
                    id: id.clone(),
                    asked: asked.clone(),
                });
                if std::mem::take(&mut state.lose_answer) {
                    return None;
                }
                Some((
                    200,
                    json!({ "id": id, "key": key, "keyType": "auth", "description": description }),
                ))
            }
            ("GET", "?all=true") => {
                let listed = |key: &Key| json!({ "id": key.id, "keyType": "auth", "description": key.asked["description"] });
                let keys: Vec<Value> = state.keys.iter().map(listed).collect();
                Some((200, json!({ "keys": keys })))
            }
            ("DELETE", id) => {
                let id = id.trim_start_matches('/');
                let before = state.keys.len();
                state.keys.retain(|key| key.id != id);
                if state.keys.len() == before {
                    return no(404, "not found");
                }
                Some((200, Value::Null))
            }
            _ => no(404, "not found"),
        }
    }
}
