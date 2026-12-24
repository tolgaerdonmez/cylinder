// The cylinder plugin SDK for TypeScript (Bun or Node, no dependencies).
//
// Implement handlers, then call `serve()`:
//
//   import { Plugin } from "./cylinder-plugin.ts";
//   new Plugin()
//     .service("greeter", "greet", (ctx, params) => `hello, ${params.name}`)
//     .serve();
//
// Handlers may be async and may call back into the host (`ctx.call`, `next(...)`,
// `ctx.dispatch`) while the host waits for them. stdout carries protocol messages only; logs go
// to stderr. Copy this file and `protocol.gen.ts` next to the plugin: a plugin tree is
// self-contained. Run with `bun --no-install run plugin.ts`.

import { createInterface } from "node:readline";
import { CODE, METHOD, PROTOCOL_VERSION } from "./protocol.gen.ts";

export { CODE, METHOD, PROTOCOL_VERSION };

/** A JSON-RPC error: throw it from a handler, or catch it from a host call. */
export class RpcError extends Error {
  code: number;
  data?: unknown;
  constructor(code: number, message: string, data?: unknown) {
    super(message);
    this.code = code;
    this.data = data;
  }
  toJSON(): Record<string, unknown> {
    const out: Record<string, unknown> = { code: this.code, message: this.message };
    if (this.data !== undefined) out.data = this.data;
    return out;
  }
}

type Json = any;

/** A handler's view of the host. */
export interface Context {
  readonly plugin: string;
  readonly config: Json;
  /** Calls a host service the manifest injects. */
  call(service: string, method: string, params?: Json): Promise<Json>;
  /** Dispatches an event the manifest lists under `dispatch`. */
  dispatch(event: string, args: Json, defaultValue?: Json): Promise<Json>;
  /** Asks the host to confirm a registration; refused unless the manifest declares it. */
  register(what: string, name: string, mode?: string): Promise<Json>;
  log(level: string, message: string): void;
}

/** The rest of a waterfall chain. Call it at most once; not calling it short-circuits. */
export interface Next {
  (args: Json): Promise<Json>;
  /** Invokes the token even if it was used (for tests of the host's refusal). */
  raw(args: Json): Promise<Json>;
}

type Handler<A extends unknown[], R> = (...args: A) => R | Promise<R>;

class Conn {
  next = 1;
  pending = new Map<number, { resolve: (v: Json) => void; reject: (e: RpcError) => void }>();
  plugin = "";
  config: Json = null;

  send(message: Record<string, unknown>): void {
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
  }

  request(method: string, params: Json): Promise<Json> {
    const id = this.next++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.send({ id, method, params });
    });
  }

  resolve(message: Json): void {
    const slot = this.pending.get(message.id);
    if (!slot) return;
    this.pending.delete(message.id);
    if (message.error) {
      const e = message.error;
      slot.reject(new RpcError(e.code ?? CODE.INTERNAL_ERROR, e.message ?? "", e.data));
    } else {
      slot.resolve(message.result ?? null);
    }
  }
}

function context(conn: Conn): Context {
  return {
    get plugin() {
      return conn.plugin;
    },
    get config() {
      return conn.config;
    },
    call: (service, method, params = null) =>
      conn.request(METHOD.HOST_CALL, { service, method, params }),
    dispatch: (event, args, defaultValue) =>
      conn.request(
        METHOD.EVENT_DISPATCH,
        defaultValue === undefined ? { event, args } : { event, args, default: defaultValue },
      ),
    register: (what, name, mode) =>
      conn.request(METHOD.REGISTER, mode === undefined ? { what, name } : { what, name, mode }),
    log: (level, message) => conn.send({ method: METHOD.LOG, params: { level, message } }),
  };
}

function nextFor(conn: Conn, token: string): Next {
  let used = false;
  const raw = (args: Json) => conn.request(METHOD.NEXT_INVOKE, { token, args });
  const next = ((args: Json) => {
    if (used) return Promise.reject(new RpcError(CODE.NEXT_TOKEN, "next was already called"));
    used = true;
    return raw(args);
  }) as Next;
  next.raw = raw;
  return next;
}

/** What a guard answers: `levels` maps a capability to `word`, `strong` or `deny`. */
export interface Verdicts {
  levels?: Record<string, "word" | "strong" | "deny">;
  /** A shorter longest lifetime, at least five minutes. */
  max_ttl_ms?: number;
  /** Why, in one plain line of at most 200 characters. */
  reason?: string;
}

/** What a kind hands out: the variables and files its manifest declares for the access. */
export interface HandedOut {
  variables?: Record<string, string>;
  files?: Record<string, string>;
  /** What the take-back step needs: an id at the other system, never a credential. */
  handle?: Json;
}

type Mode = "emit" | "parallel" | "serial" | "waterfall";

/** A plugin under construction: register handlers, then `serve()`. */
export class Plugin {
  private services = new Map<string, Handler<[Context, Json], Json>>();
  private listeners = new Map<string, { mode: Mode; fn: (...a: any[]) => any }>();
  private commands = new Map<string, Handler<[Context, string[]], Json>>();
  private providers = new Map<string, Handler<[Context, Json], HandedOut>>();
  private compensators = new Map<string, Handler<[Context, Json], void>>();
  private review?: Handler<[Context, Json], Verdicts | null | undefined | void>;
  protocolVersion: string = PROTOCOL_VERSION;

  service(service: string, method: string, fn: Handler<[Context, Json], Json>): this {
    this.services.set(`${service}\u0000${method}`, fn);
    return this;
  }

  on(event: string, mode: "waterfall", fn: Handler<[Context, Json, Next], Json>): this;
  on(event: string, mode: "emit" | "parallel" | "serial", fn: Handler<[Context, Json], Json>): this;
  on(event: string, mode: Mode, fn: (...a: any[]) => any): this {
    this.listeners.set(event, { mode, fn });
    return this;
  }

  command(name: string, fn: Handler<[Context, string[]], Json>): this {
    this.commands.set(name, fn);
    return this;
  }

  /**
   * Hands out access for one capability of a kind. `params` has `capability`, `run`, `expires_at`,
   * `fiber.record` (the grant, the job, the box) and `secrets`. It is taken back by the compensator
   * of `<plugin>.<name>.revoke`, which gets the handle.
   */
  provider(name: string, fn: Handler<[Context, Json], HandedOut>): this {
    this.providers.set(name, fn);
    return this;
  }

  compensator(kind: string, fn: Handler<[Context, Json], void>): this {
    this.compensators.set(kind, fn);
    return this;
  }

  /**
   * Judges every new request (the manifest needs a `[guard]`). It can only make the request
   * stricter; nothing or `{}` is no objection.
   */
  guard(fn: Handler<[Context, Json], Verdicts | null | undefined | void>): this {
    this.review = fn;
    return this;
  }

  private async handle(conn: Conn, ctx: Context, method: string, params: Json): Promise<Json> {
    const missing = (what: string) => new RpcError(CODE.METHOD_NOT_FOUND, `no handler for ${what}`);
    switch (method) {
      case METHOD.INITIALIZE: {
        const offered: string[] = params.protocol_versions ?? [];
        if (this.protocolVersion === PROTOCOL_VERSION && !offered.includes(PROTOCOL_VERSION)) {
          throw new RpcError(CODE.INVALID_PARAMS, `host does not offer ${PROTOCOL_VERSION}`);
        }
        conn.plugin = params.plugin ?? "";
        conn.config = params.config ?? null;
        return { protocol_version: this.protocolVersion };
      }
      case METHOD.SERVICE_CALL: {
        const fn = this.services.get(`${params.service}\u0000${params.method}`);
        if (!fn) throw missing(`${params.service}.${params.method}`);
        return await fn(ctx, params.params ?? null);
      }
      case METHOD.EVENT_PARALLEL:
      case METHOD.EVENT_SERIAL:
      case METHOD.EVENT_WATERFALL: {
        const entry = this.listeners.get(params.event);
        if (!entry) throw missing(params.event);
        if (entry.mode === "waterfall") return await entry.fn(ctx, params.args, nextFor(conn, params.next));
        const out = await entry.fn(ctx, params.args);
        return entry.mode === "parallel" ? null : (out ?? null);
      }
      case METHOD.COMMAND_RUN: {
        const fn = this.commands.get(params.command);
        if (!fn) throw missing(params.command);
        const out = await fn(ctx, params.args ?? []);
        return typeof out === "string" ? { exit: 0, output: out } : out;
      }
      case METHOD.PROVIDER_ISSUE: {
        const fn = this.providers.get(params.provider);
        if (!fn) throw missing(params.provider);
        return await fn(ctx, params);
      }
      case METHOD.COMPENSATE: {
        const fn = this.compensators.get(params.kind);
        if (!fn) throw missing(params.kind);
        await fn(ctx, params);
        return null;
      }
      case METHOD.GUARD_REVIEW: {
        if (!this.review) throw missing("the guard");
        return (await this.review(ctx, params)) ?? {};
      }
      default:
        throw missing(method);
    }
  }

  /** Serves the protocol on stdin and stdout until `shutdown` or end of input. */
  serve(): void {
    const conn = new Conn();
    const ctx = context(conn);
    const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
    lines.on("line", (line: string) => {
      if (!line.trim()) return;
      let message: Json;
      try {
        message = JSON.parse(line);
      } catch (e) {
        conn.send({ id: null, error: { code: CODE.PARSE_ERROR, message: String(e) } });
        return;
      }
      if (message.method === undefined) {
        conn.resolve(message);
        return;
      }
      if (message.id === undefined || message.id === null) {
        if (message.method === METHOD.EVENT_EMIT) {
          const entry = this.listeners.get(message.params?.event);
          if (entry) {
            Promise.resolve()
              .then(() => entry.fn(ctx, message.params.args))
              .catch((e) => process.stderr.write(`emit listener failed: ${e}\n`));
          }
        }
        return;
      }
      if (message.method === METHOD.SHUTDOWN) {
        conn.send({ id: message.id, result: null });
        process.stdout.write("", () => process.exit(0));
        return;
      }
      this.handle(conn, ctx, message.method, message.params ?? {}).then(
        (result) => conn.send({ id: message.id, result: result ?? null }),
        (e) =>
          conn.send({
            id: message.id,
            error: e instanceof RpcError ? e.toJSON() : { code: CODE.HANDLER_FAILED, message: String(e?.message ?? e) },
          }),
      );
    });
    lines.on("close", () => process.exit(0));
  }
}
