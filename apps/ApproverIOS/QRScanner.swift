import ApproverCore
import AVFoundation
import SwiftUI
import VisionKit

/// Looks for the pairing code that the Mac shows. Any other code is only named, not opened.
struct QRScanner: View {
    let found: (String) -> Void

    private enum Camera { case asking, on, denied, failed }
    @State private var camera = Camera.asking
    @State private var sawOther = false

    var body: some View {
        switch camera {
        case .asking:
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                .task { camera = await AVCaptureDevice.requestAccess(for: .video) ? .on : .denied }
        case .on:
            CameraView(read: read, failed: { camera = .failed })
                .ignoresSafeArea(edges: .bottom)
                .accessibilityLabel("Camera, looking for the pairing code")
                .safeAreaInset(edge: .bottom) {
                    Text(sawOther ? "That is not a pairing code" : "Point the camera at the code on your Mac")
                        .font(.callout.weight(.medium)).multilineTextAlignment(.center)
                        .padding(.horizontal, 16).padding(.vertical, 10)
                        .background(Color(.systemBackground), in: .capsule)
                        .padding()
                }
        case .denied:
            ContentUnavailableView {
                Label("No camera", systemImage: "video.slash")
            } description: {
                Text("This app may not use the camera. Allow it in Settings, or go back and paste the link.")
            } actions: {
                if let settings = URL(string: UIApplication.openSettingsURLString) {
                    Link("Open Settings", destination: settings).buttonStyle(.glassProminent)
                }
            }
        case .failed:
            ContentUnavailableView(
                "The camera does not start", systemImage: "video.slash",
                description: Text("Go back and paste the link."))
        }
    }

    private func read(_ text: String) {
        guard let url = URL(string: text), case .pair = ApproverLink.parse(url) else {
            sawOther = true
            return
        }
        found(text)
    }
}

private struct CameraView: UIViewControllerRepresentable {
    let read: (String) -> Void
    let failed: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(read: read, failed: failed) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])], recognizesMultipleItems: false,
            isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        // In the next turn, when the view is in its window.
        Task { do { try scanner.startScanning() } catch { failed() } }
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        scanner.stopScanning()
    }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        private let read: (String) -> Void
        private let failed: () -> Void

        init(read: @escaping (String) -> Void, failed: @escaping () -> Void) {
            self.read = read
            self.failed = failed
        }

        func dataScanner(
            _ dataScanner: DataScannerViewController, didAdd addedItems: [RecognizedItem], allItems: [RecognizedItem]
        ) {
            for case .barcode(let code) in addedItems {
                if let text = code.payloadStringValue { read(text) }
            }
        }

        func dataScanner(
            _ dataScanner: DataScannerViewController,
            becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable
        ) { failed() }
    }
}
