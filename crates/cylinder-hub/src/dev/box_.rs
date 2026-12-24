//! `cy-hub dev box`: plays the owner's Mac and its boxes. It holds a made-up owner key, signs the
//! roster and requests, reports grants and activity, and checks and applies decisions the way a
//! real box does, all in one JSON file.

use std::collections::BTreeMap;
use std::io::BufRead as _;
use std::path::Path;
use std::time::Duration;

use clap::{Args, Subcommand};
use cylinder_approval::pairing::{
    BoxPairing, BoxPairingAnswer, Claim, MAX_OFFER_MS, Offer, PairingAction, PairingState,
    RejectReason, Secret,
};
use cylinder_approval::sync::SyncAnswer;
use cylinder_approval::{
    BoxKind, Device, Hub, Presence, Roster, RosterBox, Signed, Tier, b64_encode,
};
use serde_json::{Value, json};

use super::world::{
    BoxState, HOLD_MS, World, auto_grant, automatic, build, fill, key, make_request, take,
};
use super::{Api, DevResult, Saved, hex, now, say, scenarios, seed, text};

/// What `cy-hub dev box` does.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Make an owner key and boxes, and publish the first roster to an empty hub
    Init {
        /// The hub: `http://127.0.0.1:<port>`, `unix:<path>` or `https://…`
        #[arg(long, default_value = "http://127.0.0.1:7717")]
        hub: String,
        /// A box, as `name` (Linux, enforced) or `name:macos` (advisory); may repeat
        #[arg(long = "box", default_values_t = ["mac:macos".to_owned(), "devbox".to_owned()])]
        boxes: Vec<String>,
        /// The address devices get in the pairing link and the roster, when it is another one
        #[arg(long)]
        public_hub: Option<String>,
        /// How long the boxes hold a device's answer before it counts, 1000 to 30000; 0 for boxes
        /// that do not
        #[arg(long, default_value_t = HOLD_MS, value_name = "MS")]
        hold_ms: i64,
    },
    /// Offer a pairing, show the six words and add the device to the roster
    Pair {
        /// Confirm without asking
        #[arg(long)]
        yes: bool,
        /// Print the lines of `cy device pair --json`
        #[arg(long)]
        json: bool,
        /// How long the offer stands
        #[arg(long, default_value_t = 600)]
        seconds: i64,
    },
    /// Create a pending request
    Request(#[command(flatten)] Ask),
    /// Report grants that policy allowed without asking
    Grant {
        /// The box
        #[arg(long = "box")]
        name: Option<String>,
        /// How many
        #[arg(long, default_value_t = 1)]
        count: u32,
    },
    /// Report a few days of made-up history, live grants and two pending requests
    Seed {
        /// The box
        #[arg(long = "box")]
        name: Option<String>,
    },
    /// Decide or withdraw a request at the box, as if someone was faster than the app
    Decide {
        /// The request; else the newest pending one
        #[arg(long)]
        request: Option<String>,
        /// `approved`, `denied` or `withdrawn`
        state: String,
        /// `orchestrator`, `local-presence`, `local-passphrase` or `owner-key`
        #[arg(long, default_value = "orchestrator")]
        by: String,
    },
    /// Remove a device from the roster
    RemoveDevice {
        /// Its name
        name: String,
    },
    /// Sync every box once
    Sync,
    /// Sync every second and apply what arrives, until stopped
    Run {
        /// Refuse every decision, to see `last_refusal`
        #[arg(long)]
        refuse: bool,
    },
    /// Print the requests, grants and devices of the made-up boxes
    Status,
    /// Print the names of the made-up requests
    Scenarios,
}

/// The parts of a made-up request.
#[derive(Debug, Clone, Default, Args)]
pub struct Ask {
    /// The box
    #[arg(long = "box")]
    pub name: Option<String>,
    /// Which made-up request; see `scenarios`
    #[arg(long, default_value = "parser-fix")]
    pub scenario: String,
    /// `word` or `strong` instead of the scenario's
    #[arg(long)]
    pub tier: Option<String>,
    /// What the agent says it wants to do
    #[arg(long)]
    pub what: Option<String>,
    /// Why the agent says it needs this
    #[arg(long)]
    pub why: Option<String>,
    /// The job
    #[arg(long)]
    pub job: Option<String>,
    /// Seconds until it expires
    #[arg(long, default_value_t = 3600)]
    pub seconds: i64,
    /// Wait for the answer, as `cy grant wait` does
    #[arg(long)]
    pub wait: bool,
    /// The active grant whose job asks; its box and job are used
    #[arg(long, conflicts_with_all = ["name", "job"])]
    pub parent: Option<String>,
    /// The command the job names, after `--`
    #[arg(last = true)]
    pub command: Vec<String>,
}

/// A development box's folder.
#[derive(Debug)]
pub struct DevBox {
    saved: Saved,
}

impl DevBox {
    /// The box world in `dir`.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            saved: Saved::new(dir.join("dev-box.json")),
        }
    }

    /// Makes the owner key, the boxes and the first roster, and publishes it.
    ///
    /// # Errors
    ///
    /// The folder already has a world, or the hub refuses the roster.
    pub async fn init(
        &self,
        hub: &str,
        public_hub: Option<&str>,
        boxes: &[String],
        hold_ms: i64,
    ) -> DevResult<()> {
        if hold_ms != 0 && !(1000..=30_000).contains(&hold_ms) {
            return Err("--hold-ms is 0 or 1000 to 30000".to_owned());
        }
        if self.saved.exists() {
            return Err("this folder already has made-up boxes; use an empty one".to_owned());
        }
        let owner_seed = b64_encode(&seed()?);
        let owner = key(&owner_seed)?;
        let mut states = BTreeMap::new();
        let mut listed = Vec::new();
        for spec in boxes {
            let (name, kind) = match spec.split_once(':') {
                None | Some((_, "linux")) => {
                    (spec.split(':').next().unwrap_or_default(), BoxKind::Linux)
                }
                Some((name, "macos")) => (name, BoxKind::Macos),
                Some((_, other)) => return Err(format!("`{other}` is not `linux` or `macos`")),
            };
            let state = BoxState {
                key: b64_encode(&seed()?),
                ..BoxState::default()
            };
            listed.push(RosterBox {
                name: name.to_owned(),
                key: key(&state.key)?.public_key(),
                kind,
                enforced: kind == BoxKind::Linux,
            });
            states.insert(name.to_owned(), state);
        }
        let roster = Roster {
            v: 1,
            version: 1,
            issued_at: now(),
            owner_key: owner.public_key(),
            hub: Hub {
                urls: vec![public_hub.unwrap_or(hub).to_owned()],
            },
            boxes: listed,
            devices: Vec::new(),
        };
        let signed = Signed::seal(&roster, &*owner).map_err(text)?;
        publish(hub, signed.signed()).await?;
        self.saved.create(&World {
            hub: hub.to_owned(),
            owner: owner_seed,
            roster: signed.signed().clone(),
            boxes: states,
            hold_ms,
        })
    }

    fn names(&self) -> DevResult<Vec<String>> {
        let world: World = self.saved.load()?;
        let roster = world.roster()?;
        Ok(roster.boxes.iter().map(|b| b.name.clone()).collect())
    }

    /// The named box, else the enforced one a device would mostly see, else the first.
    fn pick(&self, name: Option<&str>) -> DevResult<String> {
        let world: World = self.saved.load()?;
        let roster = world.roster()?;
        let found = match name {
            Some(name) => roster.box_named(name),
            None => roster
                .boxes
                .iter()
                .find(|b| b.enforced)
                .or(roster.boxes.first()),
        };
        found
            .map(|b| b.name.clone())
            .ok_or_else(|| "no such box here".to_owned())
    }

    /// Creates a pending request and hands it to the hub. Returns its id.
    ///
    /// # Errors
    ///
    /// An unknown scenario or box, text that is too long, or a hub that does not answer.
    pub async fn request(&self, ask: &Ask) -> DevResult<String> {
        let picked = match &ask.parent {
            Some(_) => None,
            None => Some(self.pick(ask.name.as_deref())?),
        };
        let (name, id) = self.saved.update(|world: &mut World| {
            let name = match (picked, &ask.parent) {
                (Some(name), _) => name,
                (None, parent) => world.box_of(parent.as_deref().unwrap_or_default())?,
            };
            let id = make_request(world, &name, ask, now())?;
            Ok((name, id))
        })?;
        self.sync(&name, None, false).await?;
        Ok(id)
    }

    /// Reports `count` automatic grants.
    ///
    /// # Errors
    ///
    /// An unknown box, or a hub that does not answer.
    pub async fn grant(&self, name: Option<&str>, count: u32) -> DevResult<String> {
        let name = self.pick(name)?;
        self.saved.update(|world: &mut World| {
            let state = world.state(&name)?;
            for i in 0..count {
                let scenario = automatic(i);
                let id = format!("g_{}", hex(4)?);
                auto_grant(state, &name, scenario, &id, now());
            }
            Ok(())
        })?;
        self.sync(&name, None, false).await?;
        Ok(name)
    }

    /// Reports made-up history, live grants and pending requests.
    ///
    /// # Errors
    ///
    /// As [`DevBox::request`].
    pub async fn seed(&self, name: Option<&str>) -> DevResult<String> {
        let name = self.pick(name)?;
        self.saved
            .update(|world: &mut World| fill(world, &name, now()))?;
        for scenario in ["read-lib", "deploy-key"] {
            self.request(&Ask {
                name: Some(name.clone()),
                scenario: scenario.to_owned(),
                seconds: 3600,
                ..Ask::default()
            })
            .await?;
        }
        Ok(name)
    }

    /// Settles a request at the box; `None` takes the newest pending one.
    ///
    /// # Errors
    ///
    /// No such pending request, or an unknown state or decider.
    pub async fn decide(&self, request: Option<&str>, state: &str, by: &str) -> DevResult<String> {
        let (name, id) = self.saved.update(|world: &mut World| {
            let mut found: Option<(i64, String, String)> = None;
            for (name, held) in &world.boxes {
                let key = key(&held.key)?.public_key();
                for (id, asked) in held.requests.iter().filter(|(_, a)| a.pending()) {
                    let at = asked.open(&key)?.created_at;
                    let newest = found.as_ref().is_none_or(|(before, _, _)| at >= *before);
                    if request.map_or(newest, |r| r == id) {
                        found = Some((at, name.clone(), id.clone()));
                    }
                }
            }
            let (_, name, id) = found.ok_or("no such pending request")?;
            if state != "withdrawn" && world.boxes[&name].requests[&id].answer.is_some() {
                return Err("a device answered it, and its answer is held".to_owned());
            }
            let signed = if by == "owner-key" && state != "withdrawn" {
                Some(world.owner_decision(&name, &id, state)?)
            } else {
                None
            };
            let held = world.state(&name)?;
            let grant = held.requests[&id].grant.clone();
            let by = if state == "withdrawn" {
                "requester"
            } else {
                by
            };
            held.close(&id, &grant, state, by, now())?;
            if let Some(resolution) = held
                .requests
                .get_mut(&id)
                .and_then(|r| r.resolution.as_mut())
            {
                resolution.signed = signed;
            }
            Ok((name, id))
        })?;
        self.sync(&name, None, false).await?;
        Ok(id)
    }

    /// Syncs one box until nothing more is to be said. `wait` waits for a request's decision.
    ///
    /// # Errors
    ///
    /// A hub that does not answer or refuses the box.
    pub async fn sync(
        &self,
        name: &str,
        wait: Option<(&str, u32)>,
        refuse: bool,
    ) -> DevResult<Vec<String>> {
        let mut lines = Vec::new();
        let mut wait = wait;
        loop {
            let (hub, body, signed) = self
                .saved
                .update(|world: &mut World| build(world, name, wait.take(), &mut lines))?;
            let bytes = serde_json::to_vec(&signed).map_err(text)?;
            let answer = Api::new(&hub)?
                .call("POST", "/v1/box/sync", &[], bytes)
                .await?
                .ok()?;
            let answer: SyncAnswer = serde_json::from_value(answer).map_err(text)?;
            let more = self.saved.update(|world: &mut World| {
                take(world, name, &body, &answer, refuse, &mut lines)
            })?;
            if !more {
                return Ok(lines);
            }
        }
    }

    /// Syncs every box once.
    ///
    /// # Errors
    ///
    /// As [`DevBox::sync`].
    pub async fn sync_all(&self, refuse: bool) -> DevResult<Vec<String>> {
        let mut lines = Vec::new();
        for name in self.names()? {
            lines.extend(self.sync(&name, None, refuse).await?);
        }
        Ok(lines)
    }

    /// Waits like `cy grant wait` until a request is settled. Returns its state.
    ///
    /// # Errors
    ///
    /// As [`DevBox::sync`].
    pub async fn wait(&self, id: &str) -> DevResult<(String, Vec<String>)> {
        let mut lines = Vec::new();
        loop {
            let world: World = self.saved.load()?;
            let (name, asked) = world
                .boxes
                .iter()
                .find_map(|(name, b)| Some((name, b.requests.get(id)?)))
                .ok_or("no such request")?;
            if !asked.pending() {
                let state = asked.resolution.as_ref().map(|r| json!(r.state));
                let state = state.and_then(|s| s.as_str().map(str::to_owned));
                return Ok((state.unwrap_or_default(), lines));
            }
            lines.extend(self.sync(name, Some((id, 25)), false).await?);
        }
    }

    async fn pairing_call(
        &self,
        name: &str,
        id: &str,
        action: PairingAction,
        expires_at: Option<i64>,
        reason: Option<RejectReason>,
    ) -> DevResult<BoxPairingAnswer> {
        let world: World = self.saved.load()?;
        let state = world.boxes.get(name).ok_or("no such box here")?;
        let time = now();
        let body = BoxPairing {
            v: 1,
            box_name: name.to_owned(),
            time,
            nonce: hex(16)?,
            pairing: id.to_owned(),
            action,
            expires_at: expires_at.map(|at| at.min(time + MAX_OFFER_MS)),
            wait_s: (action == PairingAction::Poll).then_some(25),
            reason,
        };
        let signed = Signed::seal(&body, &*key(&state.key)?).map_err(text)?;
        let bytes = serde_json::to_vec(signed.signed()).map_err(text)?;
        let answer = Api::new(&world.hub)?
            .call("POST", &format!("/v1/box/pairings/{id}"), &[], bytes)
            .await?
            .ok_text()?;
        serde_json::from_str(&answer).map_err(text)
    }

    /// Opens a pairing offer and returns it.
    ///
    /// # Errors
    ///
    /// A hub that does not answer.
    pub async fn offer(&self, seconds: i64) -> DevResult<Offer> {
        let name = self.first()?;
        let world: World = self.saved.load()?;
        let roster = world.roster()?;
        let offer = Offer {
            id: format!("pr_{}", hex(8)?),
            secret: Secret(seed()?),
            owner: roster.owner_key.fingerprint(),
            expires_at: now() + (seconds * 1000).clamp(1000, MAX_OFFER_MS),
            hub: roster.hub.urls.first().cloned().unwrap_or(world.hub),
        };
        let open = PairingAction::Open;
        self.pairing_call(&name, &offer.id, open, Some(offer.expires_at), None)
            .await?;
        Ok(offer)
    }

    /// Waits for the claim on `offer` and checks it. `None` when the offer ran out.
    ///
    /// # Errors
    ///
    /// A hub that does not answer, or a claim that does not check; the pairing is ended then.
    pub async fn claimed(&self, offer: &Offer) -> DevResult<Option<Claim>> {
        let name = self.first()?;
        loop {
            let answer = self
                .pairing_call(&name, &offer.id, PairingAction::Poll, None, None)
                .await?;
            let claim = match (answer.state, answer.claim) {
                (PairingState::Open, _) => continue,
                (PairingState::Claimed, Some(claim)) => claim,
                _ => return Ok(None),
            };
            let checked = Claim::parse(claim.as_str().as_bytes())
                .map_err(|_| RejectReason::Signature)
                .and_then(|claim| {
                    // Software keys have no presence check, so a Mac without one is let in.
                    claim
                        .check(&offer.id, &offer.secret, true)
                        .map(|()| claim)
                        .map_err(|e| {
                            serde_json::from_value(json!(e.code()))
                                .unwrap_or(RejectReason::Signature)
                        })
                });
            return match checked {
                Ok(claim) => Ok(Some(claim)),
                Err(reason) => {
                    self.reject(offer, reason).await?;
                    Err(format!("rejected: {}", json!(reason)))
                }
            };
        }
    }

    /// Ends a pairing.
    ///
    /// # Errors
    ///
    /// A hub that does not answer.
    pub async fn reject(&self, offer: &Offer, reason: RejectReason) -> DevResult<()> {
        let name = self.first()?;
        self.pairing_call(&name, &offer.id, PairingAction::Reject, None, Some(reason))
            .await?;
        Ok(())
    }

    /// Puts a claimed device on the roster, which is what confirms the pairing. It replaces a
    /// device of the same name. Returns the roster version.
    ///
    /// # Errors
    ///
    /// A hub that refuses the roster.
    pub async fn confirm(&self, claim: &Claim) -> DevResult<u64> {
        let (hub, roster, version) = self.saved.update(|world: &mut World| {
            let roster = world.next_roster(|r| {
                r.devices.retain(|d| d.name != claim.name);
                r.devices.push(Device {
                    id: claim.device_id(),
                    name: claim.name.clone(),
                    platform: claim.platform,
                    auth_key: claim.auth_key.clone(),
                    decide_key: claim.decide_key.clone(),
                    kem_key: claim.kem_key.clone(),
                    presence: claim.presence,
                    tiers: if claim.presence == Presence::None {
                        vec![Tier::Word]
                    } else {
                        vec![Tier::Word, Tier::Strong]
                    },
                    added_at: now(),
                });
            })?;
            Ok((world.hub.clone(), roster, world.roster()?.version))
        })?;
        publish(&hub, &roster).await?;
        Ok(version)
    }

    /// The box that stands for the owner's Mac.
    fn first(&self) -> DevResult<String> {
        self.names()?
            .into_iter()
            .next()
            .ok_or_else(|| "no box here".to_owned())
    }

    /// The whole pairing on the owner's side, with the lines of `cy device pair`.
    async fn pair(&self, seconds: i64, yes: bool, as_json: bool) -> DevResult<()> {
        let offer = self.offer(seconds).await?;
        let line = |value: Value, words: String| {
            say(&if as_json { value.to_string() } else { words });
        };
        line(
            json!({ "step": "offer", "id": offer.id, "link": offer.link(),
                    "expires_at": offer.expires_at }),
            format!("open this link on the device:\n{}", offer.link()),
        );
        let claim = match self.claimed(&offer).await {
            Ok(Some(claim)) => claim,
            Ok(None) => {
                line(json!({ "step": "expired" }), "nobody claimed it".to_owned());
                return Ok(());
            }
            Err(e) => {
                let reason = e.trim_start_matches("rejected: ").trim_matches('"');
                line(json!({ "step": "rejected", "reason": reason }), e.clone());
                return Ok(());
            }
        };
        let world: World = self.saved.load()?;
        let roster = world.roster()?;
        let replaces = roster.devices.iter().find(|d| d.name == claim.name);
        let words = claim.words();
        line(
            json!({ "step": "claimed", "device_id": claim.device_id(), "name": claim.name,
                    "platform": claim.platform, "presence": claim.presence, "words": words,
                    "replaces": replaces.map(|d| &d.id) }),
            format!(
                "add an approver device {}: {}{}",
                claim.name,
                words.join(" "),
                if replaces.is_some() {
                    " (replaces the old one)"
                } else {
                    ""
                }
            ),
        );
        if !yes {
            eprint!("same words on the device? [y/N] ");
            let mut answer = String::new();
            std::io::stdin()
                .lock()
                .read_line(&mut answer)
                .map_err(text)?;
            if !matches!(answer.trim(), "y" | "yes") {
                self.reject(&offer, RejectReason::Declined).await?;
                line(
                    json!({ "step": "rejected", "reason": "declined" }),
                    "declined".to_owned(),
                );
                return Ok(());
            }
        }
        let version = self.confirm(&claim).await?;
        line(
            json!({ "step": "confirmed", "device_id": claim.device_id(),
                    "roster_version": version }),
            format!("paired {} ({})", claim.name, claim.device_id()),
        );
        Ok(())
    }

    /// Removes a device from the roster.
    ///
    /// # Errors
    ///
    /// No device of this name, or a hub that refuses the roster.
    pub async fn remove_device(&self, name: &str) -> DevResult<()> {
        let (hub, roster) = self.saved.update(|world: &mut World| {
            if !world.roster()?.devices.iter().any(|d| d.name == name) {
                return Err(format!("no device `{name}`"));
            }
            let roster = world.next_roster(|r| r.devices.retain(|d| d.name != name))?;
            Ok((world.hub.clone(), roster))
        })?;
        publish(&hub, &roster).await
    }
}

async fn publish(hub: &str, roster: &Signed) -> DevResult<()> {
    let body = serde_json::to_vec(roster).map_err(text)?;
    Api::new(hub)?
        .call("PUT", "/v1/box/roster", &[], body)
        .await?
        .ok()?;
    Ok(())
}

fn say_all(lines: &[String]) {
    for line in lines {
        say(line);
    }
}

/// Runs one `cy-hub dev box` command.
///
/// # Errors
///
/// What went wrong, for people.
pub async fn run(dir: &Path, command: Command) -> DevResult<()> {
    let world = DevBox::new(dir);
    match command {
        Command::Init {
            hub,
            boxes,
            public_hub,
            hold_ms,
        } => {
            world
                .init(&hub, public_hub.as_deref(), &boxes, hold_ms)
                .await?;
            say(&format!("made {} and published roster 1", boxes.join(", ")));
        }
        Command::Pair { yes, json, seconds } => {
            world.pair(seconds, yes, json).await?;
        }
        Command::Request(ask) => {
            let id = world.request(&ask).await?;
            say(&format!("request {id} is pending"));
            if ask.wait {
                let (state, lines) = world.wait(&id).await?;
                say_all(&lines);
                say(&format!("request {id} is {state}"));
            }
        }
        Command::Grant { name, count } => {
            let name = world.grant(name.as_deref(), count).await?;
            say(&format!("{name}: reported {count} automatic grant(s)"));
        }
        Command::Seed { name } => {
            let name = world.seed(name.as_deref()).await?;
            say(&format!("{name}: reported five days of made-up history"));
        }
        Command::Decide { request, state, by } => {
            let id = world.decide(request.as_deref(), &state, &by).await?;
            say(&format!("request {id} is {state}"));
        }
        Command::RemoveDevice { name } => {
            world.remove_device(&name).await?;
            say(&format!("removed device {name}"));
        }
        Command::Sync => say_all(&world.sync_all(false).await?),
        Command::Run { refuse } => {
            say("syncing every second; stop with Ctrl-C");
            let mut down = false;
            loop {
                match world.sync_all(refuse).await {
                    Ok(lines) => {
                        say_all(&lines);
                        down = false;
                    }
                    Err(e) if !down => {
                        say(&format!("not synced: {e}; trying again"));
                        down = true;
                    }
                    Err(_) => {}
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        Command::Status => status(&world)?,
        Command::Scenarios => {
            for s in scenarios::ALL {
                say(&format!(
                    "{:<14} {:<7} {}: {}",
                    s.name,
                    s.tier,
                    s.title(),
                    s.what
                ));
            }
        }
    }
    Ok(())
}

fn status(world: &DevBox) -> DevResult<()> {
    let world: World = world.saved.load()?;
    let roster = world.roster()?;
    say(&format!("roster {} at {}", roster.version, world.hub));
    for d in &roster.devices {
        say(&format!(
            "device {} {} tiers {}",
            d.id,
            d.name,
            json!(d.tiers)
        ));
    }
    for (name, state) in &world.boxes {
        for (id, asked) in &state.requests {
            let resolution = asked.resolution.as_ref();
            let now = resolution.map_or(json!("pending"), |r| json!(r.state));
            let held = asked.answer.as_ref().map_or("", |_| ", its answer is held");
            say(&format!(
                "{name}: request {id} for {}: {now}{held}",
                asked.grant
            ));
        }
        for (id, held) in state
            .grants
            .iter()
            .filter(|(_, g)| g.body["state"] == "active")
        {
            let (tier, title) = (&held.body["tier"], &held.body["title"]);
            say(&format!("{name}: active grant {id} {tier} {title}"));
        }
    }
    Ok(())
}
