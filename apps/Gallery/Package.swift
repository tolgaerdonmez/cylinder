// swift-tools-version: 6.2
// Shows the screens of ApproverUI with made-up content, for looking at them and for pictures. A
// package of its own, so that no app and no test depends on it. See scripts/gallery.sh.
import PackageDescription

let package = Package(
    name: "Gallery",
    platforms: [.iOS("26.0"), .macOS("26.0")],
    dependencies: [.package(path: "../CylinderApproverKit")],
    targets: [
        .executableTarget(
            name: "Gallery",
            dependencies: ["ApproverCore", "ApproverUI", "FakeHub", "ApprovalKeys"].map {
                .product(name: $0, package: "CylinderApproverKit")
            }, path: "Sources")
    ],
    swiftLanguageModes: [.v6]
)
