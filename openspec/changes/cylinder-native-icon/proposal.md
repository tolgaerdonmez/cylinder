# Proposal

## Why

Cylinder’s flat mark needs dimensional cues suited to Apple’s current app icon rendering.

## What Changes

Use the approved Graphite interpretation of Cylinder’s hex frame, C and red core as the layered app icon on iOS and macOS.

## Capabilities

### New Capabilities

- `approver-app-icon`: A layered app icon for Cylinder Approver on Apple platforms.

### Modified Capabilities

None.

## Impact

The two XcodeGen app targets share a single Icon Composer document. Xcode compiles the corresponding app icon resources for each platform.
