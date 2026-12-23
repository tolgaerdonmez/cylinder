# Spec Delta

## Purpose

How both approver apps use Liquid Glass the way Apple's guidance describes, on which OS versions, and how they stay usable with every accessibility setting.

## ADDED Requirements

### Requirement: System components carry the glass
The apps SHALL build navigation and controls from standard system components (tab view, navigation stack and toolbars, sheets, menus, alerts, the menu bar window, the glass button styles) and SHALL NOT give these a custom background, material or shape. No page SHALL hide a tab bar.

#### Scenario: Source check
- **WHEN** the appearance check script scans the app and UI sources
- **THEN** it finds no custom toolbar or tab bar background and no hand-built tab bar

### Requirement: No glass in the content layer
Request content, list rows, banners, the danger header and the key-check words SHALL sit on opaque or standard system backgrounds. A custom glass effect SHALL appear only in source files named in an allowlist, which holds the bar that floats on the iPhone's deck for some seconds after an answer and nothing else, and the clear glass variant SHALL NOT be used.

#### Scenario: Custom glass outside the allowlist
- **WHEN** a source file not on the allowlist calls the custom glass effect
- **THEN** the appearance check script fails and names the file

#### Scenario: Danger header
- **WHEN** a dangerous request is shown over any background
- **THEN** its header has an opaque fill and its text contrast does not depend on what is behind it

### Requirement: Danger is not carried by colour alone
A dangerous request SHALL differ from a harmless one by a symbol, the word "Strong" or "High-risk", and what approve asks for before it works, in addition to colour. In the Mac app its position in the list and the layout of its actions SHALL differ too.

#### Scenario: Colour removed
- **WHEN** the request screen is rendered in greyscale
- **THEN** the warning symbol, the word "Strong" or "High-risk" and the ticks on the capabilities are still present

### Requirement: Who speaks is not carried by colour alone
The agent's words SHALL differ from those of cylinder and the app in light and dark and at every text size: in the Mac app by the serif typeface and quotation marks, on the iPhone by the shape of a speech bubble and the line under it. The app's own text SHALL NOT use either. A command an agent wrote MAY be monospaced instead, in quotation marks and named as the agent's.

#### Scenario: Colour removed
- **WHEN** a request is rendered in greyscale
- **THEN** the agent's explanation is still told apart by its typeface and its quotation marks, or by its speech bubble

### Requirement: Exact strings are shown exactly
Capabilities, commands, keys and addresses SHALL wrap without a hyphen or any other sign that is not in them.

#### Scenario: Capability at the largest text size
- **WHEN** a word of a capability string is wider than the screen
- **THEN** it continues on the next line with no hyphen added

### Requirement: Accessibility settings are respected
The apps SHALL remain fully usable with Reduce Transparency, Increase Contrast, Reduce Motion, Differentiate Without Colour, dark mode, VoiceOver and every Dynamic Type size. At accessibility text sizes rows and action bars SHALL stack vertically, and VoiceOver SHALL read a request in the fixed order with each capability as one element.

#### Scenario: Largest text size
- **WHEN** the request screen is shown at the largest accessibility text size
- **THEN** no capability or risk text is truncated and both actions are reachable

#### Scenario: VoiceOver order
- **WHEN** VoiceOver moves through a dangerous request
- **THEN** it reads the danger header first, then the sections in the fixed order, and the explanation as the agent's words

#### Scenario: Reduce Motion
- **WHEN** Reduce Motion is on
- **THEN** state changes appear at once or fade, and no element morphs or slides; a card still follows the finger that pulls it, without leaning

### Requirement: Minimum OS versions
The apps SHALL require iOS 26.0 and macOS 26.0, the first versions with the Liquid Glass components, and SHALL contain no fallback path for older systems.

#### Scenario: Deployment target
- **WHEN** the package and both app targets are built
- **THEN** their deployment targets are iOS 26.0 and macOS 26.0 and the build has no availability warning for a glass API
