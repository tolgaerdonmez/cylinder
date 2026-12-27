# plugin-runtime Specification

## Purpose
A generic, reusable Cordis-style plugin runtime (`cylinder-core`) on which every cylinder feature is built as a plugin: typed services, scopes, plugin lifecycle with dependency waiting, reversible effects, compile-time event modes and code-free configuration.

## Requirements

### Requirement: Generic core crate
The runtime SHALL be a separate crate `cylinder-core` that contains no cylinder domain types (grants, policy, verdicts, GitHub, secrets) and depends on no other workspace crate except its own macro crate.

#### Scenario: Core has no cylinder types
- **WHEN** the `cylinder-core` sources and manifest are inspected
- **THEN** they reference no `cylinder` crate and define no grant, verdict, policy, GitHub or secret type

### Requirement: Typed service registry
The runtime SHALL let a plugin provide a service under a typed key and let any context retrieve it as that type. Providing a name that is already provided in the same storage scope SHALL fail. A provided service SHALL be removed when the providing plugin unloads.

#### Scenario: Provide and get
- **WHEN** a plugin provides a service under key `greeter` and another context asks for `greeter`
- **THEN** it receives the same service instance with its declared type

#### Scenario: Duplicate provide is refused
- **WHEN** a second plugin provides `greeter` in the same scope
- **THEN** the second plugin fails to load with an error naming `greeter`

### Requirement: Isolated scopes
A context SHALL be able to create a child scope that isolates chosen service names: a service with an isolated name provided inside the child SHALL be visible only inside it, and a lookup of a non-isolated name SHALL resolve to the shared registry.

#### Scenario: Isolated name stays local
- **WHEN** a child scope isolates `workspace` and a plugin inside it provides `workspace`
- **THEN** contexts in that child see it and the root context and sibling scopes do not

#### Scenario: Non-isolated name is shared
- **WHEN** a plugin inside the child provides a name the child does not isolate
- **THEN** the root context sees it

### Requirement: Dependency waiting
A plugin SHALL declare its required and optional service dependencies. Loading it SHALL create a fiber that stays pending until every required dependency is available and then becomes active. When a required dependency is removed, the dependent SHALL unload and wait again.

#### Scenario: Pending until the dependency appears
- **WHEN** plugin B requires `store` and is loaded before any provider of `store`, and then plugin A providing `store` is loaded
- **THEN** B is pending after its own load and active after A's load

#### Scenario: Unload and wait again
- **WHEN** A is disposed while B is active
- **THEN** B's effects are torn down, B is pending again, and loading A again makes B active

### Requirement: Failed plugin start
A plugin whose start returns an error or panics SHALL end in a failed state carrying that error, with every effect it registered before failing torn down.

#### Scenario: Failed start is torn down
- **WHEN** a plugin registers an effect and then fails
- **THEN** the plugin is failed with its error and the effect was undone

### Requirement: Readiness diagnostics
Asking for a pending plugin to be ready SHALL fail with an error naming each missing service and the known plugins that declare they provide it. A dependency cycle among pending plugins SHALL be reported with the cycle path.

#### Scenario: Missing service is named
- **WHEN** B is pending and the caller requires B to be ready
- **THEN** the error names `store` and the plugin that declares it provides `store`

#### Scenario: Cycle is reported
- **WHEN** plugin X provides `x` and requires `y`, and plugin Y provides `y` and requires `x`
- **THEN** diagnostics report the cycle `x -> y -> x` (or its rotation)

### Requirement: Reversible in-memory effects
Registering a listener, providing a service, loading a child plugin and any explicit effect SHALL register a disposer on the current plugin's fiber. Disposing a fiber SHALL run its disposers in reverse registration order, one at a time, each at most once; a disposer that fails or panics SHALL be recorded and the remaining disposers SHALL still run.

#### Scenario: Reverse order, one at a time
- **WHEN** a plugin registers effects e1, e2, e3 whose disposers record their start and end
- **THEN** disposal records e3 start, e3 end, e2 start, e2 end, e1 start, e1 end

#### Scenario: Failure and panic are contained
- **WHEN** e2's disposer returns an error and e3's disposer panics
- **THEN** e1 still runs, and the fiber's diagnostics list both failures

#### Scenario: Disposal runs once
- **WHEN** the same fiber is disposed twice
- **THEN** each disposer ran exactly once

### Requirement: Event dispatch modes
Every event type SHALL declare exactly one dispatch mode: emit (synchronous, no result, listener errors isolated and recorded), parallel (awaited concurrently, first error propagated), serial (awaited in order, first non-empty result returned), bail (synchronous, in order, first non-empty result returned) or waterfall (around-middleware where each listener may call `next` or short-circuit).

#### Scenario: Waterfall short-circuit and delegation
- **WHEN** a waterfall event has listeners L1 then L2 and an inner default, L1 calls `next` and L2 returns without calling `next`
- **THEN** the result is L2's value as transformed by L1, and the inner default does not run

#### Scenario: Serial and bail stop at the first result
- **WHEN** listeners return nothing, then a value, then a value
- **THEN** the dispatch returns the first value and the third listener does not run

#### Scenario: Emit isolates errors
- **WHEN** an emit listener fails
- **THEN** later emit listeners still run and the failure is recorded in diagnostics

### Requirement: Modes checked at compile time
Dispatching an event with a different mode than it declares, registering a listener of the wrong mode, or declaring two modes for one event SHALL fail to compile.

#### Scenario: Wrong mode fails to compile
- **WHEN** code dispatches a waterfall event with the parallel dispatcher, registers an emit listener on a serial event, or declares two modes for one event
- **THEN** the code fails to compile

### Requirement: Listener registration
Listener registration SHALL be reversible and a listener SHALL be able to request to run first. Dispatch SHALL use a snapshot of the listener list, so listeners registered or removed during a dispatch do not affect that dispatch.

#### Scenario: Snapshot during dispatch
- **WHEN** a listener registers another listener while the event is being dispatched
- **THEN** the new listener does not run in that dispatch and runs in the next one

### Requirement: Layered TOML configuration
The runtime SHALL load configuration layers from TOML files, merging per field with later layers overriding earlier ones. Each enabled plugin's config SHALL be validated against that plugin's config type before the plugin starts, and the plugin's JSON Schema SHALL be available. A config that names an unknown plugin SHALL be refused.

#### Scenario: Later layer overrides
- **WHEN** the built-in layer sets `[plugins.p.config] a = 1, b = 1` and the owner layer sets `b = 2`
- **THEN** plugin `p` starts with `a = 1, b = 2`

#### Scenario: Unknown plugin is refused
- **WHEN** a layer configures a plugin no catalog entry declares
- **THEN** loading fails with an error naming that plugin and file

### Requirement: Configuration never executes code
The loader SHALL never evaluate, interpolate or execute any value: strings such as `!!js ...`, `${HOME}` or `$(cmd)` SHALL be passed to the plugin literally.

#### Scenario: Values are literal
- **WHEN** a config string is `${HOME}` or `!!js process.exit()`
- **THEN** the plugin receives exactly that string and nothing is executed

### Requirement: Located configuration errors
A TOML syntax error or a config that fails validation SHALL be reported with the file, the line and the key path, and no plugin of that configuration SHALL start.

#### Scenario: Invalid config is located
- **WHEN** the owner layer sets a field to a value of the wrong type on line 7
- **THEN** loading fails with an error naming that file, line 7 and the key path, and the plugin is not started
