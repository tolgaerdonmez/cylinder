// Requests that are over, and the page of everything that happened, on the iPhone.
import ApprovalProtocol
import ApproverCore
import HubClient
import SwiftUI

/// Requests that are over, for reading.
struct EarlierPage: View {
    let session: any SessionProviding
    let navigation: PhoneNavigation

    var body: some View {
        let earlier = session.pending.earlier
        PhonePageBody(title: "Earlier") {
            await session.pending.refresh()
        } content: {
            Rows {
                LinkRow(symbol: "list.bullet", name: "Everything that happened", value: "", isLast: true) {
                    navigation.path.append(.activity)
                }
            }
            if earlier.isEmpty {
                Text("No request is over yet.").font(Letters.plain).foregroundStyle(Ink.quiet).padding(Space.l)
            }
            ForEach(earlier) { EarlierCard(request: $0) }
        }
    }
}

struct EarlierCard: View {
    let request: EarlierRequestModel

    private var mark: (symbol: String, tone: Ink) {
        switch request.resolution.state {
        case .approved: ("checkmark", .yes)
        case .denied: ("xmark", .no)
        default: ("clock", .quiet)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Line(symbol: mark.symbol, tone: AnyShapeStyle(mark.tone)) {
                VStack(alignment: .leading, spacing: Space.xs) {
                    Text(verbatim: Wording.earlier(request.resolution)).font(Letters.strong)
                    Live(every: 60) { now in
                        Text(verbatim: "\(Wording.moment(request.resolution.at, now: now)), on \(request.box)")
                            .font(Letters.small).foregroundStyle(Ink.quiet)
                    }
                }
                .whole()
            }
            .accessibilityElement(children: .combine)
            // Only from bytes that verify. Else cylinder's title, and nothing an agent wrote.
            if let content = request.content {
                Speech(
                    what: content.explanation.what, why: nil,
                    speaker: "\(content.requester.claimedJob.quoted) said this.", isSmall: true)
            }
            Text(verbatim: request.title).font(Letters.small).foregroundStyle(Ink.quiet).whole()
            if let reason = request.resolution.orchestratorReason {
                Speech(what: nil, why: reason, speaker: "Your orchestrator's reason. It is an agent too.", isSmall: true)
            }
        }
        .padding(Space.l)
        .frame(maxWidth: .infinity, alignment: .leading)
        .card(lifted: 0)
    }
}

struct ActivityPage: View {
    let session: any SessionProviding
    let openRequest: (String) -> Void

    var body: some View {
        PhonePageBody(title: "What happened", isReport: true) {
            await session.activity.refresh()
        } content: {
            ActivityList(session: session, openRequest: openRequest)
        }
        .toolbar { ToolbarItem(placement: .primaryAction) { MachineFilter(session: session) } }
    }
}
