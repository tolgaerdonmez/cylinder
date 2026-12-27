# service-macros Specification

## Purpose
Lets crates built on the runtime declare services and dependency sets with little boilerplate while keeping misuse a compile-time error.

## Requirements

### Requirement: Explicit optional dependencies
`#[derive(Inject)]` SHALL accept `#[inject(optional)]` on a field of type `Option<Arc<T>>`, marking it optional exactly like an unmarked `Option<Arc<T>>`, and SHALL fail to compile when the marker is used on any other field type or when an unknown `inject` argument is given.

#### Scenario: Optional marker
- **WHEN** a deps struct marks `notifier: Option<Arc<dyn Notifier>>` with `#[inject(optional)]`
- **THEN** its requirement is optional and the plugin starts without a notifier

#### Scenario: Marker on a required field
- **WHEN** `#[inject(optional)]` is put on a field of type `Arc<dyn Store>`
- **THEN** compilation fails with a message asking for `Option<Arc<T>>`

### Requirement: Service declaration macro
A `service!` macro SHALL declare a service type's registry name and generate an extension trait giving `Ctx` an accessor method that returns the service visible from that context.

#### Scenario: Generated accessor
- **WHEN** `service!(dyn Greeter => "greeter", GreeterExt::greeter)` is declared and a plugin provides `greeter`
- **THEN** `ctx.greeter()` returns that service and `#[derive(Inject)]` resolves `Arc<dyn Greeter>` fields by the name `greeter`
