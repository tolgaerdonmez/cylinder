# Spec Delta

## Purpose

Lets contributors build and test the Mac and iPhone apps from a fresh macOS clone without installing Nix or any global project generator.

## ADDED Requirements

### Requirement: A fresh clone builds without Nix
The app test entrypoint SHALL run its package tests, check scripts, and unsigned Release compiles of every app target on macOS without invoking Nix. The required tools SHALL be limited to documented Apple/Xcode tools and ordinary download/checksum utilities; a Rust toolchain is needed only for tasks that build `cy`, `cy-hub`, or the real-hub integration fixture.

#### Scenario: Nix is unavailable
- **WHEN** `apps/scripts/test.sh` runs on a fresh macOS clone with no `nix` executable on `PATH` and no signing configuration
- **THEN** all tests and unsigned app compiles succeed without asking the contributor to install Nix

### Requirement: XcodeGen is pinned and repository-local
The build SHALL obtain XcodeGen 2.44.1 as its first-party release archive, verify SHA-256 `a2e905fb68446e9bb4008cdfe2e13e3f176d0cbcca828b71770f8e53fca91b73` before unpacking or executing it, and keep it under ignored `apps/build/tools`. It SHALL NOT require a global install. An explicit `XCODEGEN` path SHALL override the download only when that executable reports exactly version 2.44.1.

#### Scenario: Cached generator
- **WHEN** the verified generator and its resource files already exist under `apps/build/tools`
- **THEN** project generation uses them without network access or Nix

#### Scenario: Corrupt download
- **WHEN** the downloaded archive does not match the pinned checksum
- **THEN** generation stops before executing its contents and leaves no apparently valid cached tool

#### Scenario: Unsupported override
- **WHEN** `XCODEGEN` names an executable of another version
- **THEN** generation stops and names the required version instead of silently generating with it

### Requirement: App CI uses the contributor path
The app workflow SHALL run the same test entrypoint on macOS without a Nix installation action or `nix shell`. A generator checksum/version failure or an unsigned build failure SHALL fail the workflow.

#### Scenario: Inspect and run app CI
- **WHEN** the app workflow runs for an app change
- **THEN** its log shows the repository-local generator path and successful package/check/unsigned-build stages, with no Nix setup or invocation

### Requirement: Local ad-hoc CLI signing remains available
Contributors SHALL still be able to build `cy` with the pinned Rust toolchain and use `scripts/sign-macos.sh` for an ad-hoc, hardened-runtime local binary without Apple Developer credentials. This local path SHALL NOT be represented as public release signing, and the Nix package SHALL remain a parallel development/install channel.

#### Scenario: Sign a contributor build
- **WHEN** a contributor with the documented Xcode command-line tools builds `cy` and runs the local signing script
- **THEN** the result starts and reports itself hardened, while the documentation distinguishes it from a notarized Developer ID release

### Requirement: Missing tools produce actionable failures
The contributor documentation SHALL state the minimum Xcode/iOS SDK and Rust toolchain requirements and which commands need each. A missing required tool SHALL stop the affected command with the tool and installation step named; it SHALL NOT silently install a global package or fall back to Nix.

#### Scenario: XcodeGen cannot be obtained
- **WHEN** the generator is neither cached nor available through a valid override and its download fails
- **THEN** the command names the pinned tool/cache location and network failure, leaving source files unchanged
