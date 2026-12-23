// Generated from crates/cylinder-plugin-sdk (protocol.rs). Do not edit; run `CYLINDER_REGENERATE=1 cargo test -p cylinder-plugin-sdk --test generated`.

export const PROTOCOL_VERSION = "cylinder-plugin/1";
export const SUPPORTED: readonly string[] = ["cylinder-plugin/1"];

export const METHOD = {
  INITIALIZE: "initialize",
  SHUTDOWN: "shutdown",
  SERVICE_CALL: "service/call",
  EVENT_EMIT: "event/emit",
  EVENT_PARALLEL: "event/parallel",
  EVENT_SERIAL: "event/serial",
  EVENT_WATERFALL: "event/waterfall",
  COMMAND_RUN: "command/run",
  PROVIDER_ISSUE: "provider/issue",
  COMPENSATE: "compensate",
  GUARD_REVIEW: "guard/review",
  HOST_CALL: "host/call",
  NEXT_INVOKE: "next/invoke",
  EVENT_DISPATCH: "event/dispatch",
  REGISTER: "register",
  LOG: "log",
} as const;

export const CODE = {
  PARSE_ERROR: -32700,
  INVALID_REQUEST: -32600,
  METHOD_NOT_FOUND: -32601,
  INVALID_PARAMS: -32602,
  INTERNAL_ERROR: -32603,
  NEXT_TOKEN: -32001,
  UNDECLARED: -32002,
  UNAVAILABLE: -32003,
  HANDLER_FAILED: -32004,
  REFUSED: -32005,
} as const;

export const MODES = ["emit", "parallel", "serial", "bail", "waterfall"] as const;
export type Mode = (typeof MODES)[number];
