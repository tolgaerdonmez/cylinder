//! `cy-hub dev device`: plays an approver device with software keys. It checks the roster and the
//! box signature and computes the digest itself, as the contract asks of an app.

use std::path::Path;

use clap::Subcommand;
use cylinder_approval::hubauth::{Call, CallAuth};
use cylinder_approval::pairing::{Claim, NewDevice, Offer};
use cylinder_approval::partial;
use cylinder_approval::soft::P256Key;
use cylinder_approval::{
    Command as Order, CommandKind, Constraints, Decision, MAX_COMMAND_LIFETIME_MS, Platform,
    Presence, PublicKey, Request, Roster, Scope, Signed, Signer, Verb, Verified, accept_roster,
    b64_decode, b64_encode, verify_request,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Answer, Api, DevResult, Saved, hex, now, say, text};

/// What `cy-hub dev device` does.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Make keys, claim a pairing link and wait for the owner
    Pair {
        /// The `cylinder-approver://pair?…` link
        link: String,
        /// The device's name
        #[arg(long, default_value = "dev phone")]
        name: String,
        /// `ios` or `macos`
        #[arg(long, default_value = "ios")]
        platform: String,
        /// `biometry`, `passcode` or `none`: what the device claims its decide key needs
        #[arg(long, default_value = "biometry")]
        presence: String,
    },
    /// List requests
    Requests {
        /// `pending`, `resolved` or `all`
        #[arg(long, default_value = "pending")]
        state: String,
    },
    /// Show one request from its signed bytes
    Show {
        /// The request; else the newest pending one
        id: Option<String>,
    },
    /// Approve a request with the decide key
    Approve {
        /// The request; else the newest pending one
        id: Option<String>,
        /// A line the agent will see
        #[arg(long)]
        note: Option<String>,
        /// Shorten the lifetime to this many minutes
        #[arg(long)]
        minutes: Option<i64>,
        /// `once` (only this run) or `job` (until the job ends), when the request offers it
        #[arg(long, value_parser = parse_scope)]
        scope: Option<Scope>,
        /// Allow only this capability and refuse the others (repeatable), when the request offers it
        #[arg(long, value_name = "CAPABILITY")]
        only: Vec<String>,
        /// Sign with the auth key instead, which the hub must refuse
        #[arg(long)]
        with_auth_key: bool,
    },
    /// Deny a request with the auth key
    Deny {
        /// The request; else the newest pending one
        id: Option<String>,
        /// A line the agent will see
        #[arg(long)]
        note: Option<String>,
    },
    /// Take an answer back while its box holds it
    Undo {
        /// The request; else the newest one with an answer that is not final
        id: Option<String>,
    },
    /// Keep a denial from counting for longer, as an app does while its owner writes a note
    Hold {
        /// The request; else the newest one with an answer that is not final
        id: Option<String>,
        /// How long after the box took the denial, 1000 to 120000
        #[arg(long, default_value_t = 120_000)]
        ms: i64,
    },
    /// List grants
    Grants {
        /// List ended grants too
        #[arg(long)]
        all: bool,
    },
    /// End a grant
    End {
        /// Its box
        name: String,
        /// Its id
        grant: String,
    },
    /// Show the feed
    Activity {
        /// `attention`, `notable` or `routine`
        #[arg(long, default_value = "notable")]
        level: String,
    },
    /// Follow the event stream
    Events {
        /// Resume after this number
        #[arg(long)]
        since: Option<i64>,
        /// Stop after this many events
        #[arg(long)]
        count: Option<usize>,
    },
    /// Send any signed call, such as `GET /v1/summary`
    Call {
        /// The method
        method: String,
        /// The path with its query
        target: String,
        /// The JSON body
        #[arg(long)]
        body: Option<String>,
    },
    /// Leave the hub (`DELETE /v1/devices/self`)
    Leave,
}

#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    hub: String,
    auth: String,
    decide: String,
    kem: String,
    owner_key: Option<PublicKey>,
}

/// A development device's folder and keys.
pub struct DevDevice {
    saved: Saved,
    api: Api,
    auth: P256Key,
    decide: P256Key,
    owner_key: Option<PublicKey>,
}

impl std::fmt::Debug for DevDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DevDevice({})", self.id())
    }
}

/// The headers of a call signed by `auth`.
///
/// # Errors
///
/// The system gives no random bytes.
pub fn sign_call(
    auth: &dyn Signer,
    method: &str,
    target: &str,
    body: &[u8],
) -> DevResult<Vec<(&'static str, String)>> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(text)?;
    let call = Call {
        method,
        target,
        body,
    };
    let device = cylinder_approval::device_id(&auth.public_key());
    Ok(CallAuth::sign(&call, &device, auth, now(), nonce, None).headers())
}

impl DevDevice {
    /// Opens the device kept in `dir`.
    ///
    /// # Errors
    ///
    /// Nothing was paired there.
    pub fn open(dir: &Path) -> DevResult<Self> {
        let saved = Saved::new(dir.join("dev-device.json"));
        let kept: Kept = saved
            .load()
            .map_err(|e| format!("{e}; pair a device first"))?;
        Self::from(saved, &kept)
    }

    fn from(saved: Saved, kept: &Kept) -> DevResult<Self> {
        let key = |seed: &str| {
            let seed: [u8; 32] = b64_decode(seed)
                .map_err(text)?
                .try_into()
                .map_err(|_| "a stored key has the wrong length".to_owned())?;
            P256Key::from_bytes(&seed).map_err(text)
        };
        Ok(Self {
            api: Api::new(&kept.hub)?,
            auth: key(&kept.auth)?,
            decide: key(&kept.decide)?,
            owner_key: kept.owner_key.clone(),
            saved,
        })
    }

    /// The device's id.
    #[must_use]
    pub fn id(&self) -> String {
        cylinder_approval::device_id(&self.auth.public_key())
    }

    /// Makes keys, claims `link` and keeps the device in `dir`. Returns the device and its six
    /// words; [`DevDevice::confirmed`] waits for the owner.
    ///
    /// # Errors
    ///
    /// A bad link, or a hub that refuses the claim.
    pub async fn claim(
        dir: &Path,
        link: &str,
        name: &str,
        platform: Platform,
        presence: Presence,
    ) -> DevResult<(Self, Offer, [&'static str; 6])> {
        let offer = Offer::parse(link).map_err(text)?;
        let (auth, decide, kem) = (
            P256Key::generate().map_err(text)?,
            P256Key::generate().map_err(text)?,
            P256Key::generate().map_err(text)?,
        );
        let new = NewDevice {
            name: name.to_owned(),
            platform,
            model: Some("development device".to_owned()),
            kem_key: Some(kem.public_key()),
            presence,
        };
        let claim = Claim::new(&offer, new, &auth, &decide).map_err(text)?;
        let kept = Kept {
            hub: offer.hub.clone(),
            auth: b64_encode(&auth.to_bytes()),
            decide: b64_encode(&decide.to_bytes()),
            kem: b64_encode(&kem.to_bytes()),
            owner_key: None,
        };
        let saved = Saved::new(dir.join("dev-device.json"));
        let device = Self::from(saved, &kept)?;
        let body = serde_json::to_vec(&claim).map_err(text)?;
        device
            .api
            .call("POST", &format!("/v1/pair/{}/claim", offer.id), &[], body)
            .await?
            .ok()?;
        device.saved.create(&kept)?;
        Ok((device, offer, claim.words()))
    }

    /// Waits for the owner's answer and pins the owner key.
    ///
    /// # Errors
    ///
    /// The owner said no, the offer ran out, or the roster does not check.
    pub async fn confirmed(&mut self, offer: &Offer) -> DevResult<Verified<Roster>> {
        loop {
            let target = format!("/v1/pair/{}?wait=25", offer.id);
            let answer = self.call("GET", &target, Vec::new()).await?.ok()?;
            match answer["state"].as_str() {
                Some("claimed") => {}
                Some("confirmed") => {
                    let owner: PublicKey =
                        serde_json::from_value(answer["owner_key"].clone()).map_err(text)?;
                    if owner.fingerprint() != offer.owner {
                        return Err("the owner key is not the one in the link".to_owned());
                    }
                    let signed: Signed =
                        serde_json::from_value(answer["roster"].clone()).map_err(text)?;
                    let roster = accept_roster(&signed, &owner, None).map_err(text)?;
                    self.saved.update(|kept: &mut Kept| {
                        kept.owner_key = Some(owner.clone());
                        Ok(())
                    })?;
                    self.owner_key = Some(owner);
                    return Ok(roster);
                }
                other => return Err(format!("not paired: {}", other.unwrap_or("?"))),
            }
        }
    }

    /// Sends a signed call.
    ///
    /// # Errors
    ///
    /// The hub cannot be reached.
    pub async fn call(&self, method: &str, target: &str, body: Vec<u8>) -> DevResult<Answer> {
        let headers = sign_call(&self.auth, method, target, &body)?;
        self.api.call(method, target, &headers, body).await
    }

    /// A signed `GET` that must succeed.
    ///
    /// # Errors
    ///
    /// The hub cannot be reached or answers with an error.
    pub async fn get(&self, target: &str) -> DevResult<Value> {
        self.call("GET", target, Vec::new()).await?.ok()
    }

    /// A request read from its signed bytes, after the roster and the box signature were checked.
    ///
    /// # Errors
    ///
    /// Something does not verify.
    pub async fn request(&self, id: &str) -> DevResult<Verified<Request>> {
        let owner = self.owner_key.as_ref().ok_or("not paired yet")?;
        let answer = self.get("/v1/roster").await?;
        let signed: Signed = serde_json::from_value(answer["roster"].clone()).map_err(text)?;
        let roster = accept_roster(&signed, owner, None).map_err(text)?;
        let answer = self.get(&format!("/v1/requests/{id}")).await?;
        let signed: Signed = serde_json::from_value(answer["signed"].clone()).map_err(text)?;
        verify_request(&signed, &roster).map_err(text)
    }

    /// The request `id`, else the newest pending one.
    ///
    /// # Errors
    ///
    /// The id of a grant, or nothing is pending.
    pub async fn newest(&self, id: Option<String>) -> DevResult<String> {
        self.newest_in(id, "pending").await
    }

    async fn newest_in(&self, id: Option<String>, state: &str) -> DevResult<String> {
        if let Some(id) = id {
            if id.starts_with("g_") {
                return Err(format!(
                    "`{id}` is a grant; name its request (`ar_…`): `requests` lists them, and \
                     without an id the newest pending one is taken"
                ));
            }
            return Ok(id);
        }
        let list = self.get("/v1/requests").await?;
        list["requests"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["state"] == state)
            .and_then(|r| r["id"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| format!("nothing is {state}"))
    }

    /// Signs a decision about `request`: `approve` with the decide key unless `auth_key`, `deny`
    /// with the auth key.
    ///
    /// # Errors
    ///
    /// A note that is too long.
    pub fn sign_decision(
        &self,
        request: &Verified<Request>,
        decision: Verb,
        note: Option<String>,
        constraints: Option<Constraints>,
        auth_key: bool,
    ) -> DevResult<Signed> {
        let body = Decision {
            v: 1,
            request: request.id.clone(),
            request_digest: request.digest(),
            box_name: request.box_name.clone(),
            decision,
            device: self.id(),
            decided_at: now(),
            constraints,
            note,
        };
        let key = if decision == Verb::Approve && !auth_key {
            &self.decide
        } else {
            &self.auth
        };
        let signed = Signed::seal(&body, key).map_err(text)?;
        Ok(signed.signed().clone())
    }

    /// Posts a signed decision.
    ///
    /// # Errors
    ///
    /// The hub cannot be reached.
    pub async fn post_decision(&self, id: &str, signed: &Signed) -> DevResult<Answer> {
        let body = serde_json::to_vec(signed).map_err(text)?;
        self.call("POST", &format!("/v1/requests/{id}/decision"), body)
            .await
    }

    /// Checks, signs and posts a decision.
    ///
    /// # Errors
    ///
    /// Something does not verify, or the hub cannot be reached.
    pub async fn decide(&self, id: &str, decision: Verb, note: Option<&str>) -> DevResult<Answer> {
        let request = self.request(id).await?;
        let note = note.map(str::to_owned);
        let signed = self.sign_decision(&request, decision, note, None, false)?;
        self.post_decision(id, &signed).await
    }

    /// Signs and posts a command that ends a grant.
    ///
    /// # Errors
    ///
    /// The hub cannot be reached.
    pub async fn end(&self, name: &str, grant: &str) -> DevResult<Answer> {
        let mut body = self.order(CommandKind::GrantEnd, name)?;
        body.grant = Some(grant.to_owned());
        self.command(&body).await
    }

    /// Signs and posts `decision.undo` for the answer to `id` that waits for its box or is held by
    /// it, or `decision.hold` with `hold_ms`.
    ///
    /// # Errors
    ///
    /// No such answer is there, or the hub cannot be reached.
    pub async fn about(&self, id: &str, hold_ms: Option<i64>) -> DevResult<Answer> {
        let row = self.get(&format!("/v1/requests/{id}")).await?;
        let answer = &row["resolution"]["signed"];
        if answer.is_null() {
            return Err(format!("no answer of a device to `{id}` is at the hub"));
        }
        let answer: Signed = serde_json::from_value(answer.clone()).map_err(text)?;
        let kind = match hold_ms {
            Some(_) => CommandKind::DecisionHold,
            None => CommandKind::DecisionUndo,
        };
        let mut body = self.order(kind, row["box"].as_str().unwrap_or_default())?;
        body.request = Some(id.to_owned());
        body.decision = Some(cylinder_approval::digest(
            &answer.body_bytes().map_err(text)?,
        ));
        body.hold_ms = hold_ms;
        self.command(&body).await
    }

    fn order(&self, command: CommandKind, name: &str) -> DevResult<Order> {
        let issued_at = now();
        // A take-back may wait for its box as long as the answer does.
        let lives = match command {
            CommandKind::DecisionUndo => MAX_COMMAND_LIFETIME_MS,
            CommandKind::GrantEnd | CommandKind::DecisionHold => 600_000,
        };
        Ok(Order {
            v: 1,
            id: format!("cm_{}", hex(10)?),
            command,
            box_name: name.to_owned(),
            grant: None,
            request: None,
            decision: None,
            hold_ms: None,
            device: self.id(),
            issued_at,
            expires_at: issued_at + lives,
        })
    }

    async fn command(&self, body: &Order) -> DevResult<Answer> {
        let signed = Signed::seal(body, &self.auth).map_err(text)?;
        let bytes = serde_json::to_vec(signed.signed()).map_err(text)?;
        self.call("POST", "/v1/commands", bytes).await
    }

    /// Opens the event stream, resuming after `since`.
    ///
    /// # Errors
    ///
    /// The hub cannot be reached.
    pub async fn events(&self, since: Option<i64>) -> DevResult<reqwest::Response> {
        let mut headers = sign_call(&self.auth, "GET", "/v1/events", b"")?;
        if let Some(since) = since {
            headers.push(("Last-Event-ID", since.to_string()));
        }
        self.api
            .open("GET", "/v1/events", &headers, Vec::new())
            .await
    }
}

fn pretty(value: &Value) -> DevResult<()> {
    say(&serde_json::to_string_pretty(value).map_err(text)?);
    Ok(())
}

fn parse_scope(name: &str) -> Result<Scope, String> {
    serde_json::from_value(json!(name)).map_err(|_| "`once` or `job`".to_owned())
}

fn show(request: &Verified<Request>) {
    let who = &request.requester;
    say(&format!(
        "{} from {} ({:?})",
        request.id, request.box_name, request.tier
    ));
    say(&format!("  {}", request.title));
    say(&format!(
        "  asked by {} with {}",
        who.job.as_deref().unwrap_or("?"),
        who.harness.as_deref().unwrap_or("?")
    ));
    for c in &request.prompt.capabilities {
        say(&format!(
            "  can: {} [{}, {:?}]",
            c.text, c.capability, c.verdict
        ));
    }
    for r in &request.prompt.risk {
        say(&format!("  risk: {}", r.text));
    }
    let says = &request.prompt.explanation;
    say(&format!(
        "  the agent says: {} - why: {}",
        says.what, says.why
    ));
    if let Some(command) = &request.subject.command {
        say(&format!("  the agent will run: {command:?}"));
    }
    if let Some(scopes) = &request.subject.scopes {
        say(&format!("  approve with --scope {}", scopes.join(" or ")));
    }
    if let Some(partial) = &request.subject.partial {
        say("  approve a part with --only <capability> (repeatable)");
        for c in &partial.required {
            say(&format!("  comes along: {c}"));
        }
    }
    say(&format!("  digest {}", request.digest()));
}

fn outcome(answer: Answer) -> DevResult<()> {
    let body = answer.ok()?;
    let by = body["resolution"]["device_name"]
        .as_str()
        .map(|n| format!(" by {n}"))
        .unwrap_or_default();
    say(&format!(
        "{} is {}{by}",
        body["id"].as_str().unwrap_or("?"),
        body["state"].as_str().unwrap_or("?")
    ));
    if let Some(left) = body["resolution"]["held"]["left_ms"].as_i64() {
        say(&format!("the box holds it: `undo` within {left} ms"));
    }
    if !body["last_refusal"].is_null() {
        say(&format!(
            "the box refused: {}",
            body["last_refusal"]["message"]
        ));
    }
    Ok(())
}

async fn list_requests(device: &DevDevice, state: &str) -> DevResult<()> {
    let list = device
        .get(&format!("/v1/requests?state={state}&limit=200"))
        .await?;
    for r in list["requests"].as_array().into_iter().flatten() {
        let of = |key: &str| r[key].as_str().unwrap_or("?").to_owned();
        say(&format!(
            "{} {:<9} {:<6} {}: {}",
            of("id"),
            of("state"),
            of("tier"),
            of("box"),
            of("title")
        ));
    }
    Ok(())
}

async fn list_grants(device: &DevDevice, all: bool) -> DevResult<()> {
    let state = if all { "all" } else { "active" };
    let list = device
        .get(&format!("/v1/grants?state={state}&limit=200"))
        .await?;
    for g in list["grants"].as_array().into_iter().flatten() {
        let of = |key: &str| g[key].as_str().unwrap_or("?").to_owned();
        say(&format!(
            "{} {} {:<8} {:<6} {} for {}",
            of("box"),
            of("id"),
            of("state"),
            of("tier"),
            of("title"),
            of("job")
        ));
    }
    say(&format!("active: {}", list["counts"]));
    Ok(())
}

async fn follow(device: &DevDevice, since: Option<i64>, count: Option<usize>) -> DevResult<()> {
    let mut stream = device.events(since).await?;
    if !stream.status().is_success() {
        return Err(stream.text().await.map_err(text)?);
    }
    let mut left = count.unwrap_or(usize::MAX);
    while left > 0
        && let Some(chunk) = stream.chunk().await.map_err(text)?
    {
        let part = String::from_utf8_lossy(&chunk);
        for line in part.lines().filter(|l| l.starts_with("data: ")) {
            say(line);
            left = left.saturating_sub(1);
        }
    }
    Ok(())
}

/// Shows a request and approves it; what comes along with the picked capabilities is added.
async fn approve(
    device: &DevDevice,
    id: Option<String>,
    note: Option<String>,
    mut constraints: Constraints,
    with_auth_key: bool,
) -> DevResult<()> {
    let id = device.newest(id).await?;
    let request = device.request(&id).await?;
    show(&request);
    let partial = request.subject.partial.clone().unwrap_or_default();
    constraints.capabilities = constraints
        .capabilities
        .map(|only| partial::complete(&partial.required, &only));
    let constraints = (constraints != Constraints::default()).then_some(constraints);
    let signed = device.sign_decision(&request, Verb::Approve, note, constraints, with_auth_key)?;
    outcome(device.post_decision(&id, &signed).await?)
}

/// Takes an answer back or keeps it from counting, and says what the box made of it.
async fn about(device: &DevDevice, id: Option<String>, hold_ms: Option<i64>) -> DevResult<()> {
    let id = device.newest_in(id, "submitted").await?;
    let answer = device.about(&id, hold_ms).await?.ok()?;
    let why = answer["message"].as_str();
    say(&format!(
        "{id}: {}{}",
        answer["state"].as_str().unwrap_or("?"),
        why.map(|w| format!(" ({w})")).unwrap_or_default()
    ));
    Ok(())
}

/// Runs one `cy-hub dev device` command.
///
/// # Errors
///
/// What went wrong, for people.
pub async fn run(dir: &Path, command: Command) -> DevResult<()> {
    if let Command::Pair {
        link,
        name,
        platform,
        presence,
    } = command
    {
        let platform = serde_json::from_value(json!(platform)).map_err(text)?;
        let presence = serde_json::from_value(json!(presence)).map_err(text)?;
        let (mut device, offer, words) =
            DevDevice::claim(dir, &link, &name, platform, presence).await?;
        say(&format!(
            "the Mac asks for these words: {}",
            words.join(" ")
        ));
        let roster = device.confirmed(&offer).await?;
        say(&format!(
            "paired as {} (roster {})",
            device.id(),
            roster.version
        ));
        return Ok(());
    }
    let device = DevDevice::open(dir)?;
    match command {
        Command::Pair { .. } => {}
        Command::Requests { state } => list_requests(&device, &state).await?,
        Command::Show { id } => {
            let id = device.newest(id).await?;
            show(&device.request(&id).await?);
        }
        Command::Approve {
            id,
            note,
            minutes,
            scope,
            only,
            with_auth_key,
        } => {
            let constraints = Constraints {
                max_ttl_ms: minutes.map(|m| m * 60_000),
                scope,
                capabilities: (!only.is_empty()).then_some(only),
            };
            approve(&device, id, note, constraints, with_auth_key).await?;
        }
        Command::Deny { id, note } => {
            let id = device.newest(id).await?;
            outcome(device.decide(&id, Verb::Deny, note.as_deref()).await?)?;
        }
        Command::Undo { id } => about(&device, id, None).await?,
        Command::Hold { id, ms } => about(&device, id, Some(ms)).await?,
        Command::Grants { all } => list_grants(&device, all).await?,
        Command::End { name, grant } => {
            let answer = device.end(&name, &grant).await?.ok()?;
            say(&format!(
                "{grant}: {}",
                answer["state"].as_str().unwrap_or("?")
            ));
        }
        Command::Activity { level } => {
            let list = device.get(&format!("/v1/activity?level={level}")).await?;
            for i in list["items"].as_array().into_iter().flatten() {
                let of = |key: &str| i[key].as_str().unwrap_or("").to_owned();
                say(&format!(
                    "{} {:<9} {}: {} {}",
                    i["seq"],
                    of("level"),
                    of("box"),
                    of("title"),
                    of("detail")
                ));
            }
        }
        Command::Events { since, count } => follow(&device, since, count).await?,
        Command::Call {
            method,
            target,
            body,
        } => {
            let body = body.unwrap_or_default().into_bytes();
            let answer = device.call(&method.to_uppercase(), &target, body).await?;
            say(&answer.status.to_string());
            pretty(&answer.body)?;
        }
        Command::Leave => {
            device
                .call("DELETE", "/v1/devices/self", Vec::new())
                .await?
                .ok()?;
            say("left; pair again to come back");
        }
    }
    Ok(())
}
