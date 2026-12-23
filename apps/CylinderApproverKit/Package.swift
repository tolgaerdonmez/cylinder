// swift-tools-version: 6.2
// Owned by the scaffold step (apps/README.md, "Shared files"): ask before you change it.
import PackageDescription

let package = Package(
    name: "CylinderApproverKit",
    defaultLocalization: "en",
    platforms: [.iOS("26.0"), .macOS("26.0")],
    products: [
        // What the apps and the widget link. FakeHub is not in any app.
        .library(name: "ApprovalProtocol", targets: ["ApprovalProtocol"]),
        .library(name: "ApprovalKeys", targets: ["ApprovalKeys"]),
        .library(name: "HubClient", targets: ["HubClient"]),
        .library(name: "ApproverCore", targets: ["ApproverCore"]),
        .library(name: "ApproverUI", targets: ["ApproverUI"]),
        .library(name: "FakeHub", targets: ["FakeHub"]),
        .executable(name: "fake-hub", targets: ["fake-hub"]),
    ],
    // No third-party package, on purpose: this code signs approvals.
    dependencies: [],
    targets: [
        .target(name: "ApprovalProtocol", resources: [.process("Resources")]),
        .target(name: "ApprovalKeys", dependencies: ["ApprovalProtocol"]),
        .target(name: "HubClient", dependencies: ["ApprovalProtocol"]),
        .target(name: "ApproverCore", dependencies: ["ApprovalProtocol", "ApprovalKeys", "HubClient"]),
        .target(
            name: "ApproverUI",
            dependencies: ["ApprovalProtocol", "HubClient", "ApproverCore"],
            resources: [.process("Resources")]
        ),
        .target(name: "FakeHub", dependencies: ["ApprovalProtocol", "ApprovalKeys", "HubClient"]),
        .executableTarget(name: "fake-hub", dependencies: ["FakeHub"]),

        .testTarget(name: "ApprovalProtocolTests", dependencies: ["ApprovalProtocol"]),
        .testTarget(name: "ApprovalKeysTests", dependencies: ["ApprovalKeys"]),
        .testTarget(name: "HubClientTests", dependencies: ["HubClient"]),
        .testTarget(name: "FakeHubTests", dependencies: ["FakeHub"]),
        // With ApproverUI for the deck on a real session.
        .testTarget(name: "ApproverCoreTests", dependencies: ["ApproverCore", "ApproverUI", "FakeHub"]),
        .testTarget(name: "ApproverUITests", dependencies: ["ApproverUI", "ApprovalKeys"]),
    ],
    swiftLanguageModes: [.v6]
)
