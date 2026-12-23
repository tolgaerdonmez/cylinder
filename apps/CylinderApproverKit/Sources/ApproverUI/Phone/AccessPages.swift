// Who has access now, with ending it, and the things that are looked up less often below it.
import ApprovalProtocol
import ApproverCore
import SwiftUI

/// The pages over the deck, in a stack of their own.
struct PhonePages: View {
    let deck: Deck
    @Bindable var navigation: PhoneNavigation

    private var session: any SessionProviding { deck.session }

    var body: some View {
        NavigationStack(path: $navigation.path) {
            AccessPage(deck: deck, navigation: navigation)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) { Button("Done") { navigation.showsPages = false } }
                }
                .navigationDestination(for: PhonePage.self) { page in
                    switch page {
                    case .grant(let grant):
                        PhonePageBody(title: "Access", isReport: true) {
                            await session.grants.refresh()
                        } content: {
                            GrantDetails(session: session, reference: grant)
                        }
                    case .automatic:
                        PhonePageBody(title: "Automatic", isReport: true) {
                            await session.grants.refresh()
                        } content: {
                            AutomaticList(session: session) { navigation.path.append(.grant($0)) }
                        }
                    case .earlier: EarlierPage(session: session)
                    case .activity:
                        ActivityPage(session: session) { id in
                            navigation.showsPages = false
                            deck.show(id)
                        }
                    case .machines:
                        PhonePageBody(title: "Machines") {
                            await session.roster.refresh()
                        } content: {
                            MachineList(session: session)
                            Text("Devices are added and removed on your Mac: in the Mac app under Machines, or with cy device pair.")
                                .font(Letters.small).foregroundStyle(Ink.quiet).whole().padding(.horizontal, Space.l)
                        }
                    case .settings:
                        SettingsView(session: session).scrollContentBackground(.hidden).background(Ink.page)
                    }
                }
        }
    }
}

/// A page of cards that scrolls.
struct PhonePageBody<Content: View>: View {
    let title: String
    /// Under a list that nobody signed.
    var isReport = false
    var asOf: Date?
    let refresh: () async -> Void
    @ViewBuilder let content: Content

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Space.m) {
                content
                if isReport {
                    Text(ReportNote.text).font(Letters.small).foregroundStyle(Ink.quiet).whole()
                        .padding(.horizontal, Space.l)
                }
            }
            .padding(Space.m)
        }
        .scrollIndicators(.never)
        .refreshable { await refresh() }
        .background(Ink.page)
        .navigationTitle(title)
        .inlineTitle()
    }
}

struct AccessPage: View {
    let deck: Deck
    let navigation: PhoneNavigation

    private var session: any SessionProviding { deck.session }

    var body: some View {
        let grants = session.grants
        // A tier this app does not know is shown with those that were asked for.
        let asked = grants.grants.filter { $0.tier != .auto }
        PhonePageBody(title: "Access now", isReport: !asked.isEmpty) {
            await grants.refresh()
        } content: {
            if case .unavailable(let problem, _) = session.connection {
                Live { now in
                    CareNote(message: Message(
                        look: .caution, symbol: "wifi.exclamationmark", title: Wording.problem(problem, now: now).title,
                        lines: [Wording.age(grants.state.asOf, now: now)]))
                }
            }
            ForEach(deck.underWay) { UnderWayCard(card: $0) }
            ForEach(GrantModel.underTheirParents(asked), id: \.grant.id) { grant, _ in
                AccessCard(session: session, grant: grant) { navigation.path.append(.grant(grant.id)) }
            }
            if asked.isEmpty {
                Text(grants.state.asOf == nil ? "Asking your Mac…" : "Nobody has access that was approved.")
                    .font(Letters.plain).foregroundStyle(Ink.quiet).padding(Space.l)
            }
            Rows {
                row("checklist", "Automatic", "\(grants.counts.auto), by your rules", .automatic)
                row("clock.arrow.circlepath", "Earlier", earlier, .earlier)
                row("list.bullet", "Activity", "", .activity)
                row("desktopcomputer", "Machines", machines, .machines)
                row("gearshape", "Settings", "", .settings, isLast: true)
            }
        }
    }

    private var earlier: String {
        let days = session.activity.days
        let count = days.filter { $0.day == days.first?.day }.reduce(0) { $0 + $1.asked }
        return count == 0 ? "" : "\(count) asked today"
    }

    private var machines: String {
        let silent = session.roster.boxes.filter { !$0.isFresh }
        return silent.count == 1 ? "\(silent[0].id) silent" : silent.isEmpty ? "" : "\(silent.count) silent"
    }

    private func row(_ symbol: String, _ name: String, _ value: String, _ page: PhonePage, isLast: Bool = false)
        -> some View
    {
        LinkRow(symbol: symbol, name: name, value: value, isLast: isLast) { navigation.path.append(page) }
    }
}

/// An answer that the box has not picked up.
private struct UnderWayCard: View {
    let card: Card
    var body: some View {
        Live { now in
            if let message = Wording.outcome(card.phase, box: card.request?.box ?? "the box", now: now) {
                VStack(alignment: .leading, spacing: Space.xs) {
                    Text(verbatim: message.title).font(Letters.title)
                    Text(verbatim: card.content?.requester.claimedJob.quoted ?? "").font(Letters.plain)
                    ForEach(message.lines, id: \.self) { Text(verbatim: $0).font(Letters.small).foregroundStyle(Ink.quiet) }
                }
                .whole()
                .padding(Space.l)
                .frame(maxWidth: .infinity, alignment: .leading)
                .card(lifted: 0)
            }
        }
    }
}

/// What it may do, and what it asked for and did not get.
private struct AccessCard: View {
    let session: any SessionProviding
    let grant: GrantModel
    let open: () -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(alignment: .leading, spacing: Space.m) {
            Button(action: open) {
                VStack(alignment: .leading, spacing: Space.m) {
                    HStack(alignment: .firstTextBaseline) {
                        VStack(alignment: .leading, spacing: Space.xs) {
                            Text(verbatim: grant.claimedJob.quoted).font(Letters.title).whole()
                            Live { now in GrantLine(session: session, grant: grant, now: now) }
                        }
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right").font(Letters.smallStrong).foregroundStyle(Ink.quiet)
                            .accessibilityHidden(true)
                    }
                    GrantThings(grant: grant)
                }
                .multilineTextAlignment(.leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens it")
            EndLine(session: session, grant: grant)
        }
        .padding(Space.l)
        .frame(maxWidth: .infinity, alignment: .leading)
        .card(lifted: 0)
    }
}
