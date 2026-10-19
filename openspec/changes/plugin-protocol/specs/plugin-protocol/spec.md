# Spec Delta

## Purpose

Lets any executable - a prebuilt binary, a TypeScript or a Python program - extend and replace parts of cylinder through one versioned protocol, reaching as deep as an in-process plugin within the kernel invariants, without rebuilding `cy`.

## ADDED Requirements

### Requirement: Protocol transport and version
A protocol plugin SHALL be an executable that speaks JSON-RPC 2.0 over its standard input and output, one JSON message per line, in both directions; standard output SHALL carry only protocol messages and standard error SHALL carry the plugin's logs, which the host drains continuously. The host SHALL offer the protocol versions it supports at `initialize` and SHALL refuse a plugin that answers with a version it did not offer. After `shutdown` the plugin SHALL exit.

#### Scenario: Version negotiated
- **WHEN** a plugin answers `initialize` with `cylinder-plugin/1`
- **THEN** the plugin becomes active and its handlers can be called

#### Scenario: Unknown version refused
- **WHEN** a plugin answers `initialize` with a version the host did not offer
- **THEN** the plugin fails with an error naming both versions and none of its handlers are reachable

#### Scenario: Logs do not break the protocol
- **WHEN** a plugin writes many lines to standard error while handling calls
- **THEN** the calls complete and the lines reach the host's plugin log

### Requirement: Manifest read without starting the plugin
Each protocol plugin SHALL ship a `cylinder-plugin.toml` manifest naming its command line, protocol version, provided and injected services, listened events with their modes, dispatched events, commands, capability providers, compensator kinds with their payload fields and version, config fields and informative intents. The host SHALL build the plugin's registrations from the manifest without starting its process. An invalid manifest SHALL be rejected with the file and the failing key.

#### Scenario: Manifest registrations without a process
- **WHEN** a plugin is loaded and nothing calls into it
- **THEN** its services, listeners, commands and compensators are registered and no process was started

#### Scenario: Invalid manifest located
- **WHEN** a manifest declares a listener with an unknown mode
- **THEN** loading it fails naming the manifest file and the failing key

### Requirement: Plugin config validated against the manifest
The host SHALL validate a protocol plugin's configuration (`[plugins.<name>.config]`) against the config fields its manifest declares before the plugin starts, rejecting unknown fields, missing required fields and wrong types, and SHALL pass the validated config to the plugin at `initialize`.

#### Scenario: Wrong config type refused
- **WHEN** a plugin declares a string field and the config sets it to a number
- **THEN** the plugin fails before its process starts, naming the field

#### Scenario: Config reaches the plugin
- **WHEN** the config sets a declared field
- **THEN** the plugin receives that value at `initialize`

### Requirement: Plugin-provided services
A protocol plugin SHALL be able to provide services: the host registers a proxy under each provided name and a call on it reaches the plugin as a request. When the host has a typed adapter for that service name, native code SHALL consume the plugin's service through its ordinary typed contract.

#### Scenario: Plugin service called from the host
- **WHEN** host code calls `greeter.greet` provided by a protocol plugin
- **THEN** it receives the plugin's answer

#### Scenario: Typed consumer of a plugin service
- **WHEN** a protocol plugin provides a service the host has a typed adapter for
- **THEN** native code obtains it under its typed key and its calls reach the plugin

### Requirement: Host services called by plugins
A protocol plugin SHALL be able to call each host service it injects, and a call to a service it did not inject SHALL be refused without reaching the service. A protocol plugin whose injected services are missing SHALL stay pending like any other plugin.

#### Scenario: Plugin calls an injected host service
- **WHEN** a plugin handling a request calls the injected `state` service
- **THEN** the call returns while the plugin's own request is still in flight

#### Scenario: Undeclared service call refused
- **WHEN** a plugin calls a host service its manifest does not inject
- **THEN** the host answers with the "undeclared" error code and the service is not called

### Requirement: Event modes across the boundary
Protocol listeners SHALL keep the event's dispatch mode: `emit` is a fire-and-forget notification and never security-relevant; `parallel` and `serial` are awaited requests (a non-null `serial` result stops dispatch); `waterfall` is a request carrying a single-use `next` token the plugin may invoke to delegate or ignore to short-circuit. Reusing or inventing a token SHALL be refused.

#### Scenario: Cross-process waterfall delegates and short-circuits
- **WHEN** a waterfall runs through a protocol listener that calls `next` for one input and not for another
- **THEN** the first result includes the inner default and the plugin's change, and the second is the plugin's value with the inner default never run

#### Scenario: Waterfall chained across plugins
- **WHEN** two protocol plugins listen to the same waterfall
- **THEN** the chain runs host listener order through both plugins to the inner default

#### Scenario: Spent next token refused
- **WHEN** a plugin invokes the same `next` token twice
- **THEN** the second invocation is refused with the token error code

#### Scenario: Serial and parallel results
- **WHEN** a serial event's protocol listener returns a value and a parallel event runs protocol and native listeners
- **THEN** the serial dispatch returns that value and the parallel dispatch waits for every listener

#### Scenario: Emit is fire-and-forget
- **WHEN** an emit event with a protocol listener is dispatched
- **THEN** dispatch returns without waiting for the plugin and the plugin still receives the notification

### Requirement: Bail events refuse protocol listeners
A synchronous `bail` event SHALL NOT accept protocol listeners: bridging it SHALL fail to compile and a manifest listening to it SHALL be refused at registration.

#### Scenario: Bail listener refused
- **WHEN** a manifest listens to an event the host registered as `bail`
- **THEN** the plugin fails to load with an error naming the event and its synchronous mode

### Requirement: Listeners on events the host does not have
A manifest listener on an event the host neither bridges nor records as host-only SHALL be left unwired with a note in the plugin log, and the rest of the plugin SHALL load; nothing in that host can fire the event.

#### Scenario: Unknown event left unwired
- **WHEN** a manifest listens to an event the host has never heard of
- **THEN** the plugin is active, its other registrations work, and the log names the unwired listener

### Requirement: Plugin dispatch limited to declared events
A plugin SHALL be able to dispatch only the events its manifest lists under `dispatch`, with the event's own mode.

#### Scenario: Undeclared dispatch refused
- **WHEN** a plugin dispatches an event its manifest does not list
- **THEN** the host refuses it with the "undeclared" error code

### Requirement: Undeclared registrations refused
The host SHALL refuse any registration a plugin requests at run time (a listener, service, command, provider or compensator) that its manifest does not declare; a registration the manifest declares SHALL be accepted as already in place.

#### Scenario: Undeclared listener refused
- **WHEN** a running plugin asks to listen to an event not in its manifest
- **THEN** the host answers with the "undeclared" error code and no listener is added

### Requirement: Plugin commands and providers
A protocol plugin SHALL be able to register commands that `cy` runs with the remaining arguments, and capability providers that issue leases for grants.

#### Scenario: Plugin command
- **WHEN** `cy hello a b` runs and an installed plugin declares the command `hello`
- **THEN** the plugin's handler receives `["a", "b"]` and its output is printed

### Requirement: Plugin compensators and journaling
Compensators of the durable-effect kinds a plugin declares SHALL be registered with the journal from the manifest alone, so a later process that disposes a grant starts the plugin only to call them. A plugin SHALL journal intents and commits only for its declared kinds, with payloads checked against the declared fields and version and never carrying paths. Unloading a plugin SHALL NOT dispose any durable effect.

#### Scenario: Compensator called by a later process
- **WHEN** one host issues a lease from a protocol provider and a second host, in a new runtime, disposes the grant
- **THEN** the second host starts the plugin, its compensator receives the payload and handle, and the effect is disposed

#### Scenario: Undeclared kind refused
- **WHEN** a plugin journals an intent for a kind it does not declare
- **THEN** the host refuses it and no row is written

#### Scenario: Unload leaves durable effects
- **WHEN** a plugin with an open durable effect is disposed
- **THEN** the effect row is still open

### Requirement: Shared state service
The host SHALL provide a `state` service: transactional JSON documents stored in the cylinder database, keyed by path, where a plugin may read and write its own namespace (`<plugin>/...`) and the `shared/...` namespace only. It SHALL support get, put with an optional expected version, delete, list by prefix and an all-or-nothing transaction, and SHALL emit `state/changed` after each committed write. Native and protocol plugins SHALL use the same service.

#### Scenario: Namespaces enforced
- **WHEN** plugin `a` writes `b/key`
- **THEN** the write is refused and nothing is stored

#### Scenario: Transaction is all or nothing
- **WHEN** a transaction's second operation fails its expected-version check
- **THEN** its first operation is not applied either

#### Scenario: Shared between plugins
- **WHEN** a protocol plugin writes `shared/k` and a native plugin reads it
- **THEN** the native plugin sees the value and a `state/changed` event was emitted

### Requirement: Lazy start and eager security listeners
A plugin's process SHALL start only when the current command calls into it (a service call, a listener dispatch, a command, a provider or a compensator). Listeners on security events (`policy/decide`, `grant/approve`, `render/output`, `cy/command`, `lease/minted`) SHALL start eagerly for every command that fires those events, before the command acts; failing to start them, or a listener error or timeout there, SHALL fail closed. A command that needs no plugin SHALL start none.

#### Scenario: Only the plugin on the path starts
- **WHEN** three plugins are installed and the command calls a service of one of them
- **THEN** exactly that plugin's process was started

#### Scenario: No plugin off the path
- **WHEN** a command calls no plugin and fires no event a plugin listens to
- **THEN** no plugin process was started

#### Scenario: Security listener starts eagerly
- **WHEN** a command declares it fires `policy/decide` and a plugin listens to it
- **THEN** that plugin is running before the event is dispatched

#### Scenario: Crashing redaction plugin fails output closed
- **WHEN** a plugin listening to `render/output` crashes and a command prints output
- **THEN** nothing of that output is printed and the command fails with a structured error

### Requirement: Crash and hang mid-call
When a plugin process exits while calls are pending, every pending call SHALL fail with a structured error naming the plugin and its exit status, and a later call SHALL be able to start a fresh process. A call that does not answer within the configured timeout SHALL fail with a structured timeout error; on a security event that error SHALL deny. A grant whose provider crashed mid-issue SHALL be rolled back, including the crashed provider's own journaled intent.

#### Scenario: Crash during issue rolls back
- **WHEN** a grant's first capability issues and the second capability's protocol provider crashes during `issue`
- **THEN** the grant fails with a structured "plugin crashed" error and both effects are compensated

#### Scenario: Hung policy listener denies
- **WHEN** a protocol `policy/decide` listener never answers
- **THEN** the decision is `deny` with a timeout reason after the configured timeout

### Requirement: Kernel invariants hold for protocol plugins
Protocol plugins SHALL be bound by the same kernel invariants as native plugins: a `policy/decide` answer can only make the verdict stricter, and providing `policy` or `approvals` from a plugin other than the owner-designated one SHALL be refused unless the owner config allows it and a `strong` factor record backs it.

#### Scenario: Looser plugin answer overridden
- **WHEN** a protocol listener answers `auto` for a capability whose floor is `strong`
- **THEN** the final verdict is `strong`

#### Scenario: Replacement policy provider refused
- **WHEN** a protocol plugin provides `policy` and the owner config does not allow replacement
- **THEN** the plugin fails with the kernel's refusal

### Requirement: No privileged first-party plugin
A first-party plugin SHALL be replaceable: disabling it in the owner config and installing a protocol plugin that provides the same service and capability provider SHALL let the grant flow work end to end unchanged.

#### Scenario: Replace the GitHub plugin
- **WHEN** the native `github-app` plugin is disabled and a protocol plugin provides `github` and the `github` capability provider
- **THEN** a grant for a `github:` capability is issued by the protocol plugin and ending it runs that plugin's compensator

### Requirement: SDKs and schema
The protocol's message types SHALL have one source, from which `cy plugin schema` prints a JSON Schema and from which the constants of the TypeScript and Python SDKs are generated. Rust, TypeScript and Python SDKs SHALL let an author implement handlers and call `serve()` without reading cylinder's source.

#### Scenario: Generated constants are current
- **WHEN** the generated SDK constant files are regenerated from the protocol types
- **THEN** they equal the checked-in files

#### Scenario: Schema printed
- **WHEN** `cy plugin schema` runs
- **THEN** it prints a JSON Schema containing the manifest and every protocol message type

### Requirement: Conformance suite
One conformance suite SHALL run the same scenarios against a native plugin and against protocol plugins written in TypeScript, in Python and as a prebuilt binary, covering services, host calls, all bridged event modes, dispatch, commands, providers, compensators, shared state, undeclared calls, crashes and hangs.

#### Scenario: TypeScript and Python samples pass
- **WHEN** the conformance suite runs against the TypeScript and Python samples
- **THEN** every scenario passes for both

#### Scenario: Native twin passes the same scenarios
- **WHEN** the suite's in-process scenarios run against the native twin
- **THEN** they pass with the same results as the protocol samples
