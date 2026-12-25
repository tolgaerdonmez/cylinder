# Implementation Plan

## Technical Decisions

Use the approved Graphite Icon Composer document for both targets. XcodeGen 2.44.1 needs an explicit `icon` file type so it adds the document to each target's resource phase as one package.

## File / Module Layout

- `apps/Brand/AppIcon.icon` contains the shared icon and its three SVG layers.
- `apps/project.yml` assigns the package to both app targets under the existing `AppIcon` name.
- The previous icon sets are removed from both asset catalogs.
- `apps/README.md` records where to edit and preview the shared icon.

## Data & Migrations

No app data migration. Revert the icon resource and target wiring together to restore the prior artwork.

## Build Steps

Copy the approved package, wire it into the two app targets, then regenerate the project.

## Test Plan

Review the native renders for legibility. Build both app targets without signing and inspect their compiled icon resources and icon names. Distribution archive validation belongs to the release workflow.

## Verification

Run the pinned OpenSpec status and strict validation commands, `apps/scripts/gen.sh` and `apps/scripts/test.sh`. Confirm that the generated project references the shared package for both targets and that each built app contains the compiled layered icon.
