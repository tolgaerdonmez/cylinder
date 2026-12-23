import ApprovalProtocol
import ApproverCore
import SwiftUI

/// The bytes the box signed, for a careful look.
struct SignedRequestView: View {
    let request: RequestModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if request.failure != nil {
                        Banner(Wording.notVerified(request.failure)).padding(.horizontal, -Metrics.pad)
                    }
                    part("SHA-256 of the signed bytes", request.digest)
                    if let key = request.boxKeyFingerprint {
                        part("Key it says it is signed with", Fingerprint.grouped(key))
                    }
                    part("Signed bytes", request.rawJSON.isEmpty ? "Empty, or not readable as text" : request.rawJSON)
                }
                .padding(Metrics.pad)
            }
            .navigationTitle("Signed request")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
        #if os(macOS)
        .frame(width: 560, height: 480)
        #endif
    }

    private func part(_ name: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(name).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
            Text(verbatim: value).font(.caption.monospaced()).unhyphenated().textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
