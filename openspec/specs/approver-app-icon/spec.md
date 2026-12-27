# approver-app-icon Specification

## Purpose
Define Cylinder Approver’s app icon identity across Apple platforms and supported icon appearances.

## Requirements

### Requirement: Layered Cylinder icon

Cylinder Approver SHALL provide an Apple layered app icon for iOS and macOS with a recognizable hexagonal frame, C and central core.

#### Scenario: Standard appearance

- **WHEN** the system uses the default or dark appearance
- **THEN** the app icon shows the frame, C and red core

#### Scenario: Monochrome appearances

- **WHEN** the system uses a tinted or clear appearance
- **THEN** the same frame, C and core remain distinguishable in the system palette
