//! The conformance sample as a prebuilt Rust binary (built with the Rust SDK). Same behaviour as
//! `plugins/samples/conformance-py` and `conformance-ts`, with the suffix `rs`.

use cylinder_plugin_sdk::protocol::{
    CommandRunResult, GuardReviewResult, Hidden, ProviderIssueResult,
};
use cylinder_plugin_sdk::rpc::RpcError;
use cylinder_plugin_sdk::serve::{Context, HandlerResult, Plugin};
use serde_json::{Value, json};

const S: &str = "rs";
const NAME: &str = "conformance-rs";

fn code_of(r: HandlerResult) -> Value {
    match r {
        Ok(_) => json!({ "code": null }),
        Err(e) => json!({ "code": e.code }),
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the callers build the value inline with json!"
)]
fn put(ctx: &Context, key: &str, value: Value) -> HandlerResult<()> {
    ctx.call("state", "put", json!({ "key": key, "value": value }))
        .map(|_| ())
}

#[expect(
    clippy::too_many_lines,
    reason = "the whole sample plugin, one handler after the other"
)]
fn main() {
    let greeter = format!("greeter-{S}");
    Plugin::new()
        .service(&greeter, "greet", |ctx, params| {
            let config = ctx.config();
            let greeting = config["greeting"].as_str().unwrap_or("hello");
            Ok(json!(format!("{greeting}, {}", str_of(&params, "name"))))
        })
        .service(&greeter, "remember", |ctx, params| {
            ctx.call(
                "state",
                "put",
                json!({ "key": params["key"], "value": params["value"] }),
            )
        })
        .service(&greeter, "recall", |ctx, params| {
            ctx.call("state", "get", json!({ "key": params["key"] }))
        })
        .service(&greeter, "forbidden", |ctx, _| {
            Ok(code_of(ctx.call("secrets", "read", json!({}))))
        })
        .service(&greeter, "ping", |ctx, _| {
            ctx.dispatch("sample/ping", json!({ "from": NAME }))
        })
        .service(&greeter, "undeclared_dispatch", |ctx, _| {
            Ok(code_of(ctx.dispatch("sample/secret", json!({}))))
        })
        .service(&greeter, "register", |ctx, _| {
            let declared = code_of(ctx.register("listen", "sample/decide", Some("waterfall")));
            let undeclared = code_of(ctx.register("listen", "other/event", Some("emit")));
            Ok(json!({ "declared": declared["code"], "undeclared": undeclared["code"] }))
        })
        .service(&greeter, "journal_effect", |ctx, params| {
            let item = str_of(&params, "item");
            let intent = ctx.call(
                "journal",
                "intent",
                json!({
                    "fiber": params["fiber"],
                    "kind": format!("{NAME}.cleanup"),
                    "label": format!("cleanup {item}"),
                    "payload": { "item": item },
                }),
            )?;
            ctx.call(
                "journal",
                "commit",
                json!({ "intent": intent["intent"], "handle": { "item": item } }),
            )?;
            Ok(intent)
        })
        .service(&greeter, "journal_undeclared", |ctx, params| {
            Ok(code_of(ctx.call(
                "journal",
                "intent",
                json!({
                    "fiber": params["fiber"],
                    "kind": format!("{NAME}.other"),
                    "label": "x",
                    "payload": {},
                }),
            )))
        })
        .service(&greeter, "crash", |_, _| std::process::exit(3))
        .service(&greeter, "hang", |_, _| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        })
        .service(&greeter, "log", |_, params| {
            for i in 0..params["lines"].as_u64().unwrap_or(0) {
                eprintln!("log line {i} {}", "x".repeat(200));
            }
            Ok(json!("logged"))
        })
        .on_waterfall("sample/decide", |_, args, next| {
            let value = str_of(&args, "value");
            match value {
                "short" => Ok(json!(format!("short:{S}"))),
                "twice" => {
                    next.call(json!({ "value": "twice" }))?;
                    let code = code_of(next.call_raw(json!({ "value": "again" })));
                    Ok(json!(format!("twice:{}", code["code"])))
                }
                _ => {
                    let inner = next.call(json!({ "value": format!("{value}+{S}") }))?;
                    Ok(json!(format!("{}!{S}", inner.as_str().unwrap_or_default())))
                }
            }
        })
        .on_serial("sample/approve", |_, args| {
            Ok((str_of(&args, "who") == S).then(|| json!(format!("approved-by-{S}"))))
        })
        .on_parallel("sample/collect", |ctx, args| {
            put(ctx, &format!("shared/collect/{S}"), args["n"].clone())
        })
        .on_emit("sample/notify", |ctx, args| {
            let _ = put(ctx, &format!("shared/notified/{S}"), args["n"].clone());
        })
        .command(&format!("hello-{S}"), |_, args| {
            if args.first().map(String::as_str) == Some("fail") {
                return Ok(CommandRunResult {
                    exit: 5,
                    output: "failing".to_owned(),
                });
            }
            Ok(CommandRunResult {
                exit: 0,
                output: format!("hello from {NAME}: {}", args.join(" ")),
            })
        })
        .guard(|_, request| {
            let names: Vec<String> = request
                .capabilities
                .into_iter()
                .map(|c| c.capability)
                .collect();
            let has = |word: &str| names.iter().any(|n| n.contains(word));
            if has("crash") {
                std::process::exit(3);
            }
            if has("hang") {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(3600));
                }
            }
            if has("flood") {
                let line = "x".repeat(65536);
                loop {
                    print!("{line}");
                }
            }
            let levels: std::collections::BTreeMap<String, String> = names
                .into_iter()
                .filter(|n| n.contains("forbidden"))
                .map(|n| (n, "deny".to_owned()))
                .collect();
            if levels.is_empty() {
                return Ok(GuardReviewResult::default());
            }
            Ok(GuardReviewResult {
                levels,
                max_ttl_ms: Some(600_000),
                reason: Some(format!("refused by {S}")),
            })
        })
        .provider(&format!("sample-{S}"), |_, params| {
            if params.capability.contains("crash") {
                std::process::exit(3);
            }
            let token = format!("tok-{}", params.capability);
            Ok(ProviderIssueResult {
                variables: Hidden([("SAMPLE_TOKEN".to_owned(), token)].into()),
                handle: json!({ "token_ref": params.capability, "run": params.run }),
                ..ProviderIssueResult::default()
            })
        })
        .compensator(&format!("{NAME}.sample-{S}.revoke"), |ctx, params| {
            put(
                ctx,
                &format!("shared/revoked/{S}/{}", params.effect_id),
                json!({ "payload": params.payload, "handle": params.handle }),
            )
        })
        .compensator(&format!("{NAME}.cleanup"), |ctx, params| {
            let item = str_of(&params.payload, "item").to_owned();
            if item.is_empty() {
                return Err(RpcError::new(-32602, "no item"));
            }
            put(ctx, &format!("shared/cleaned/{S}/{item}"), json!(true))
        })
        .serve();
}
