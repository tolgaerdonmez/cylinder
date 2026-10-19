// The conformance sample in TypeScript. See cylinder-plugin.toml.

import { type Context, Plugin, RpcError } from "./cylinder-plugin.ts";

const S = "ts";
const NAME = `conformance-${S}`;

async function codeOf(fn: () => Promise<unknown>): Promise<{ code: number | null }> {
  try {
    await fn();
  } catch (e) {
    if (e instanceof RpcError) return { code: e.code };
    throw e;
  }
  return { code: null };
}

const greeter = `greeter-${S}`;

new Plugin()
  .service(greeter, "greet", (ctx, params) => `${ctx.config?.greeting ?? "hello"}, ${params.name}`)
  .service(greeter, "remember", (ctx, params) =>
    ctx.call("state", "put", { key: params.key, value: params.value }),
  )
  .service(greeter, "recall", (ctx, params) => ctx.call("state", "get", { key: params.key }))
  .service(greeter, "forbidden", (ctx) => codeOf(() => ctx.call("secrets", "read", {})))
  .service(greeter, "ping", (ctx) => ctx.dispatch("sample/ping", { from: NAME }))
  .service(greeter, "undeclared_dispatch", (ctx) => codeOf(() => ctx.dispatch("sample/secret", {})))
  .service(greeter, "register", async (ctx) => ({
    declared: (await codeOf(() => ctx.register("listen", "sample/decide", "waterfall"))).code,
    undeclared: (await codeOf(() => ctx.register("listen", "other/event", "emit"))).code,
  }))
  .service(greeter, "journal_effect", async (ctx, params) => {
    const intent = await ctx.call("journal", "intent", {
      fiber: params.fiber,
      kind: `${NAME}.cleanup`,
      label: `cleanup ${params.item}`,
      payload: { item: params.item },
    });
    await ctx.call("journal", "commit", { intent: intent.intent, handle: { item: params.item } });
    return intent;
  })
  .service(greeter, "journal_undeclared", (ctx, params) =>
    codeOf(() =>
      ctx.call("journal", "intent", { fiber: params.fiber, kind: `${NAME}.other`, label: "x", payload: {} }),
    ),
  )
  .service(greeter, "crash", () => process.exit(3))
  .service(greeter, "hang", () => new Promise(() => {}))
  .service(greeter, "log", (_ctx, params) => {
    for (let i = 0; i < params.lines; i++) process.stderr.write(`log line ${i} ${"x".repeat(200)}\n`);
    return "logged";
  })
  .on("sample/decide", "waterfall", async (_ctx, args, next) => {
    if (args.value === "short") return `short:${S}`;
    if (args.value === "twice") {
      await next({ value: "twice" });
      return `twice:${(await codeOf(() => next.raw({ value: "again" }))).code}`;
    }
    return `${await next({ value: `${args.value}+${S}` })}!${S}`;
  })
  .on("sample/approve", "serial", (_ctx, args) => (args.who === S ? `approved-by-${S}` : null))
  .on("sample/collect", "parallel", async (ctx: Context, args) => {
    await ctx.call("state", "put", { key: `shared/collect/${S}`, value: args.n });
  })
  .on("sample/notify", "emit", async (ctx: Context, args) => {
    await ctx.call("state", "put", { key: `shared/notified/${S}`, value: args.n });
  })
  .command(`hello-${S}`, (_ctx, args) =>
    args[0] === "fail" ? { exit: 5, output: "failing" } : { exit: 0, output: `hello from ${NAME}: ${args.join(" ")}` },
  )
  .provider(`sample-${S}`, (_ctx, params) => {
    if (params.capability.includes("crash")) process.exit(3);
    return { lease: { token: `tok-${params.capability}` }, handle: { token_ref: params.capability } };
  })
  .compensator(`${NAME}.sample-${S}.revoke`, async (ctx, params) => {
    await ctx.call("state", "put", {
      key: `shared/revoked/${S}/${params.effect_id}`,
      value: { payload: params.payload, handle: params.handle },
    });
  })
  .compensator(`${NAME}.cleanup`, async (ctx, params) => {
    await ctx.call("state", "put", { key: `shared/cleaned/${S}/${params.payload.item}`, value: true });
  })
  .serve();
