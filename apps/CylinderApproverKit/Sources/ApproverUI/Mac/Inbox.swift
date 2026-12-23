#if os(macOS)
// The Mac's panel: a list of quiet lines, and one request at a time that takes all of it. What becomes of an
// answer is in `Answering`; the views only draw it.
//
// Three rules keep the mouse safe:
// - The two answers never move. After one the next request is there, with its answers in the same two places.
// - What has just come takes no click: a double click does one thing, never two.
// - While the pointer is on the list, nothing in it moves. What is new comes in below it, and what he denies there
//   keeps its place.
// A request whose answer is taken back is under the same rules: it opens only when he still waits for it.
import AppKit
import ApprovalProtocol
import ApproverCore
import Observation
import SwiftUI

/// One per app, held by the app itself. The app tells it when the panel opens and closes.
@MainActor @Observable
public final class Inbox: Answering {
    /// The rest of the app, behind the words below the list.
    enum Place: Hashable {
        case access, grant(GrantRef), automatic
        case earlier, happened
        case machines, addDevice
    }

    /// Adds and removes devices. `nil`: they are only shown.
    let admin: (any DeviceAdminProviding)?

    private(set) var openID: String?
    /// Over the list. The last one is in view.
    private(set) var pages: [Place] = []
    /// The denial he is writing a note for.
    private(set) var writing: Outcome?
    /// The line the keys are on. Without keys there is no frame.
    private(set) var cursor: String?
    private(set) var usesKeys = false
    /// The keys go into a note.
    var isTyping = false
    /// How much of the open request was in view, and of which view of it.
    private var reach = Reach()
    /// Rises whenever something else comes into view.
    private var visit = 0
    /// Rises when another page came that nobody has seen come: it is just there.
    private(set) var unseen = 0
    /// Rises when he wants to see the rest of it.
    private(set) var readsOn = 0
    /// How high the panel may get on this screen.
    public var room: CGFloat = 780
    /// A pairing link was opened, but this Mac is paired. The panel says so.
    public var showsAlreadyPaired = false

    /// One view of one request: opened again, or with other bytes, it is read again from its start.
    struct Sight: Hashable {
        let visit: Int
        let id: String
        let renewals: Int
        /// While it is still loaded there is nothing to read, and the end of nothing is always in view.
        let isLoaded: Bool
    }

    /// Belongs to the view that told it. So nothing has to be reset when another one comes: SwiftUI may draw
    /// that before a reset, and its word would be lost.
    private struct Reach {
        var sight: Sight?
        var isAtEnd = false
        var isRead = false
    }

    /// A place that changed waits this long for the next click: longer than a double click may take here.
    @ObservationIgnored var settles: TimeInterval = max(0.6, NSEvent.doubleClickInterval + 0.1)
    /// The time of a click. Tests hold it during one.
    @ObservationIgnored var clock: () -> Date = { .now }
    @ObservationIgnored private var changedAt = Date.distantPast
    @ObservationIgnored private var askedAt = Date.distantPast
    @ObservationIgnored private var openedAt = Date.distantPast
    @ObservationIgnored private var meaning: Meaning?
    /// A link asked for it before the panel was on the screen.
    @ObservationIgnored private var wanted: String?

    /// What the two answers were for at the last look.
    private struct Meaning: Equatable {
        let id: String
        let stand: Card.Stand
        let renewals: Int
    }

    public convenience init(session: any SessionProviding, admin: (any DeviceAdminProviding)?) {
        self.init(session: session, admin: admin, pace: Pace(told: .seconds(8)))
    }

    init(session: any SessionProviding, admin: (any DeviceAdminProviding)? = nil, pace: Pace) {
        self.admin = admin
        super.init(session: session, pace: pace)
        reduceMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    }

    // MARK: Where he is

    /// Not while he writes or looks something up: then nothing of it can be answered.
    override var current: Card? {
        guard writing == nil, pages.isEmpty, let openID else { return nil }
        return cards.first { $0.id == openID }
    }
    /// Loaded before he opens one, so that a click never shows an empty page.
    override var followed: [Card] {
        let ahead = isShown ? Array(cards.prefix(12)) : []
        return ahead + (current.map { card in ahead.contains { $0 === card } ? [] : [card] } ?? [])
    }
    var showsList: Bool { writing == nil && pages.isEmpty && current == nil }
    /// Those that still wait. One that is over can stand in the list until the pointer leaves it.
    var waiting: [Card] { cards.filter { !isOver($0) } }

    func isOver(_ card: Card) -> Bool {
        switch card.stand {
        case .over, .waitingForBox: true
        case .open: !card.isListed && !card.isAhead && card.id != openID
        case .loading, .notDelivered: false
        }
    }

    /// Touch ID is up, an answer is on its way, or a device is being added: the panel stays where it is.
    public var isAnswering: Bool {
        if cards.contains(where: { $0.motion == .asking }) { return true }
        return switch admin?.phase {
        case .starting?, .offer?, .claimed?, .removing?: true
        default: false
        }
    }

    /// Just before the panel is seen, so that nothing changes in front of him.
    public func willOpen() {
        guard !isShown, !isAnswering else { return }
        pages = []
        // Back to the request he had left, but not to one that is over, unless a link asked for just that. With
        // one that waits there is nothing to pick, unless something else has to be known first.
        let isAsked = openID != nil && openID == wanted
        if !isAsked, current.map(isOver) ?? true {
            openID = waiting.count == 1 && !SessionNotes.hasOne(session) ? waiting.first?.id : nil
            came()
        }
    }

    /// The panel is on the screen.
    public func opens() {
        willOpen()
        isShown = true
        wanted = nil
        changedAt = clock()
        openedAt = changedAt
        update()
    }

    /// It goes off the screen. The task ends when what he answered has arrived; `nil`: it has.
    @discardableResult
    public func closes() -> Task<Void, Never>? {
        let sending = appLeaves()
        // Takes a Touch ID that is up down with it.
        isShown = false
        return sending
    }

    public override func appLeaves() -> Task<Void, Never>? {
        if let writing {
            self.writing = nil
            dropNote(writing)
        }
        return super.appLeaves()
    }

    /// From a link or a notification. One that is over says how it ended.
    public func open(_ id: String) {
        guard !isAnswering else { return }
        endNote()
        // He answered it a moment ago, and can still take that back from the list.
        if outcomes.contains(where: { $0.card.id == id && $0.stage != .sent }) { return show(nil) }
        // Now the request says itself where it stands.
        withAnimation(change) { outcomes.removeAll { $0.card.id == id } }
        if !cards.contains(where: { $0.id == id }) {
            let card = answered.first { $0.id == id } ?? Card(id, session.pending.requests.first { $0.id == id })
            answered.removeAll { $0 === card }
            cards.append(card)
        }
        // The panel may still be on its way to the screen.
        wanted = isShown ? nil : id
        show(id)
    }

    public func openList() {
        guard !isAnswering else { return }
        endNote()
        show(nil)
    }

    /// A request, or `nil` for the list.
    func show(_ id: String?) {
        withAnimation(change) { (openID, pages, usesKeys) = (id, [], false) }
        if let id { cursor = id }
        came()
        update()
    }

    /// A click on a line. A list that is on its way out still gets clicks for a moment: they open nothing more.
    func pick(_ card: Card) {
        if showsList, isWaiting(card) { show(card.id) }
    }

    func go(to place: Place) {
        // The second half of a double click.
        guard pages.last != place else { return }
        withAnimation(change) { pages.append(place) }
        came()
        watch()
    }

    /// From a page to the one before it, from a request to the list.
    func back() {
        if pages.isEmpty { return show(nil) }
        if pages.last == .addDevice, let admin { Task { await stopAdding(admin) } }
        withAnimation(change) { _ = pages.removeLast() }
        came()
        update()
    }

    private func stopAdding(_ admin: any DeviceAdminProviding) async {
        await admin.cancel()
        admin.reset()
    }

    /// Something else stands where the pointer is.
    private func came() {
        visit += 1
        if !isSeen { unseen += 1 }
        changedAt = clock()
        meaning = nil
    }

    // MARK: The list

    /// The line under the pointer.
    var pointed: String?
    /// Denied from their lines, and where those are. They stay until the pointer leaves the list: else the next
    /// one would come under it, and a second click would deny that.
    private var left: [(card: Card, place: Int)] = []
    @ObservationIgnored private var deniedFromLine: Set<String> = []

    /// What the list shows, from top to bottom.
    var lines: [Card] {
        left.filter { !isWaiting($0.card) }.sorted { $0.place < $1.place }
            .reduce(into: cards) { $0.insert($1.card, at: min($1.place, $0.count)) }
    }
    private func isWaiting(_ card: Card) -> Bool { cards.contains { $0 === card } }

    /// Denied from its line, which is still there.
    func isLeft(_ card: Card) -> Bool { !isWaiting(card) && left.contains { $0.card === card } }

    func canDeny(_ card: Card) -> Bool {
        Choices.deniesFromTheLine && isWaiting(card) && card.motion == .resting && card.stand == .open && card.isListed
            && card.blockOfNo(session.connection) == nil
    }

    /// A no without opening it. It can be taken back like every other answer.
    func deny(_ card: Card) {
        guard showsList, !isTooSoon, canDeny(card), let place = lines.firstIndex(where: { $0 === card }) else { return }
        left.append((card, place))
        deniedFromLine.insert(card.id)
        refuse(card)
    }

    enum Pointer { case elsewhere, lines, foot }
    /// Where the pointer is. The views put their parts here; asked is the system, because it tells no view of a
    /// pointer that has not moved since the list came.
    @ObservationIgnored var parts: [Pointer: PointerPart] = [:]
    @ObservationIgnored lazy var pointer: () -> Pointer = { [weak self] in
        self?.parts.first { $0.value.isUnderPointer }?.key ?? .elsewhere
    }
    private var pointerOnList: Pointer { isShown && showsList ? pointer() : .elsewhere }

    /// Under the pointer none goes: the next line would come into its place.
    override func stays(_ card: Card) -> Bool { pointerOnList != .elsewhere }

    override func arrange(_ listed: [RequestModel]) {
        let new = newCards(listed)
        switch pointerOnList {
        // A new line would move the words below the list.
        case .foot: return
        case .lines: if !new.isEmpty { cards += new }
        case .elsewhere:
            if !left.isEmpty { withAnimation(change) { left = [] } }
            let places = Dictionary(listed.enumerated().map { ($1.id, $0) }) { first, _ in first }
            // First what he opened or answered himself, last what only another device may decide.
            func rank(_ card: Card, _ place: Int) -> (Int, Int) {
                guard card.isListed, let listedAt = places[card.id] else { return (0, place) }
                return (card.request?.canDeny == false ? 2 : 1, listedAt)
            }
            let next = (cards + new).enumerated().map { (card: $1, rank: rank($1, $0)) }.sorted { $0.rank < $1.rank }.map(\.card)
            if next.map(\.id) != cards.map(\.id) { cards = next }
        }
    }

    override func update() {
        super.update()
        let now = current.map { Meaning(id: $0.id, stand: $0.stand, renewals: $0.renewals) }
        guard now != meaning else { return }
        meaning = now
        changedAt = clock()
    }

    override func clear() {
        super.clear()
        (openID, pages, writing, cursor, pointed) = (nil, [], nil, nil, nil)
        left = []
    }

    // MARK: Answering

    /// While it still fades in, a link may bring another page than the one that was left here.
    private var isSeen: Bool { isShown && clock().timeIntervalSince(openedAt) > 0.25 }
    override var change: Animation? { reduceMotion || !isSeen ? nil : Motion.animation }
    /// Who listens needs longer.
    override var longerUndo: Duration? { hasVoiceOver() ? .seconds(30) : nil }
    @ObservationIgnored var hasVoiceOver: () -> Bool = { NSWorkspace.shared.isVoiceOverEnabled }

    private var isTooSoon: Bool { clock().timeIntervalSince(changedAt) < settles }

    func sight(of card: Card) -> Sight {
        Sight(visit: visit, id: card.id, renewals: card.renewals, isLoaded: card.drawn != nil)
    }

    /// Whether all of the open request was in view. `nil`: not known yet, and there is no yes before.
    var isRead: Bool? {
        guard let current, reach.sight == sight(of: current) else { return nil }
        return reach.isRead
    }

    /// Whether the end of a request is in view, told by the view that shows it.
    func reached(end isAtEnd: Bool, of sight: Sight) {
        guard sight.isLoaded else { return }
        // Once all of it was in view it stays read, also when he opens the exact permissions.
        let wasRead = reach.sight == sight && reach.isRead
        reach = Reach(sight: sight, isAtEnd: isAtEnd, isRead: isAtEnd || wasRead || !Choices.readsToTheEnd)
    }

    /// The second half of a double click on its line must not tick something.
    override func tick(_ position: Int, of card: Card) {
        guard card === current, card.stand == .open, !isTooSoon else { return }
        let wasAsApp = card.drawn?.answer.worksAsApp == true
        card.said = nil
        super.tick(position, of: card)
        if !wasAsApp, card.drawn?.answer.worksAsApp == true { readAgain() }
    }

    override func pick(_ scope: GrantScope, of card: Card) {
        guard card === current, card.stand == .open, !isTooSoon else { return }
        card.said = nil
        super.pick(scope, of: card)
    }

    /// A line has come in that has to be known before a yes. Where the end was in view, it still has to be,
    /// and the view tells that only after it was laid out again.
    private func readAgain() {
        guard reach.isRead, Choices.readsToTheEnd else { return }
        reach.isRead = false
        let sight = reach.sight
        Task {
            try? await Task.sleep(for: .milliseconds(80))
            if reach.sight == sight, reach.isAtEnd { reach.isRead = true }
        }
    }

    func approve() {
        guard let card = current, card.motion == .resting, card.stand == .open, !isTooSoon else { return }
        if card.request?.canApprove == true {
            guard let isRead else { return }
            guard isRead else {
                readsOn += 1
                changedAt = clock()
                return
            }
        }
        if let block = card.blockOfYes(session.connection) { return point(at: block, of: card) }
        askedAt = clock()
        ask(card)
    }

    func deny() {
        guard let card = current, card.motion == .resting, !isTooSoon, card.blockOfNo(session.connection) == nil else { return }
        refuse(card)
    }

    /// Stands where the no was, so it takes no second half of a double click.
    func cancel() {
        guard let card = current, card.motion == .asking, card.decision?.isSending != true,
            clock().timeIntervalSince(askedAt) > settles
        else { return }
        // The core takes the prompt down when the request leaves the screen.
        card.decision?.setOnScreen(false)
        card.decision?.setOnScreen(isShown)
    }

    /// On from a request that has nothing to decide here.
    func next() {
        guard let card = current, card.motion == .resting, !isTooSoon, hasNothingToDecide(card) else { return }
        putAway()
    }

    func hasNothingToDecide(_ card: Card) -> Bool {
        switch card.stand {
        case .over, .waitingForBox: true
        case .open: card.request?.canDeny == false
        case .loading, .notDelivered: false
        }
    }

    override func sendAgain() {
        if !isTooSoon { super.sendAgain() }
    }

    override func asks(_ card: Card, _ change: () -> Void) { withAnimation(self.change) { change() } }

    override func putBack(_ card: Card, saying text: String?) {
        withAnimation(change) {
            card.motion = .resting
            card.said = card === current ? text : nil
        }
        if let text, card === current { AccessibilityNotification.Announcement(text).post() }
        changedAt = clock()
    }

    private func point(at block: Block, of card: Card) {
        withAnimation(change) {
            card.bumps += 1
            (card.showsMissing, card.strainedBy, card.said) = (true, block, nil)
        }
        let bumps = card.bumps
        Task {
            try? await Task.sleep(for: .seconds(1.5))
            if card.bumps == bumps { withAnimation(change) { card.showsMissing = false } }
        }
    }

    override func leave(_ card: Card, _ verdict: DecisionVerdict) {
        let place = cards.firstIndex { $0 === card } ?? 0, wasOpen = card === current
        withAnimation(change) {
            card.motion = .resting
            settle(card, verdict)
            if wasOpen { goOn(from: place) }
        }
        let said = verdict == .deny ? "Denied" : Words.done(card.drawn)
        AccessibilityNotification.Announcement("\(said). \(waiting.count) waiting.").post()
        update()
    }

    override func putAway() {
        guard let card = current, let place = cards.firstIndex(where: { $0 === card }) else { return }
        withAnimation(change) {
            guard isOver(card) else { return goOn(from: place + 1) }
            if card.isListed { gone[card.id] = card.request?.digest }
            cards.removeAll { $0 === card }
            if card.stand == .waitingForBox { answered.append(card) }
            goOn(from: place)
        }
        update()
    }

    /// He goes through them in the order of the list, from where he is. Behind the last one is the list.
    private func goOn(from place: Int) {
        func canAnswer(_ card: Card) -> Bool { card.stand == .open && card.isListed && card.request?.canDeny == true }
        openID = (cards.dropFirst(place).first(where: canAnswer) ?? cards.first(where: canAnswer))?.id
        cursor = openID
        came()
    }

    // MARK: Afterwards

    @ObservationIgnored private var askedBack: Int?

    override func undo(_ outcome: Outcome) {
        askedBack = visit
        super.undo(outcome)
    }

    /// Its ticks are still as they were. It opens when he waited for it where he was. Else it is in the list again,
    /// and so is one that he had never opened, in its own line.
    override func bringBack(_ card: Card, isPrompt: Bool) -> Return {
        let line = left.first { $0.card === card }
        let isFromLine = deniedFromLine.contains(card.id) && showsList
        let opens = isShown && isPrompt && !isFromLine && askedBack == visit && writing == nil && current?.motion != .asking
        // A line more would move the words below the list.
        if !opens, line == nil, pointerOnList == .foot { return .notNow }
        let place = line.map { mine in mine.place - left.count { $0.place < mine.place && !isWaiting($0.card) } }
        left.removeAll { $0.card === card }
        deniedFromLine.remove(card.id)
        cards.insert(card, at: min(place ?? cards.count, cards.count))
        guard opens else { return showsList ? .inView : .elsewhere }
        (openID, pages, usesKeys, cursor) = (card.id, [], false, card.id)
        came()
        return .inView
    }

    /// Writing stops the time.
    func write(_ outcome: Outcome) {
        guard writing == nil, current?.motion != .asking, startNote(outcome) else { return }
        withAnimation(change) { writing = outcome }
        came()
        watch()
    }

    /// Back to where he was. Without a note it is still a no.
    func send(note: String) {
        guard let writing, !isTooSoon else { return }
        writing.card.note = NoteText.clean(note)
        endNote()
    }

    private func endNote() {
        guard let writing else { return }
        endNote(writing)
        withAnimation(change) { self.writing = nil }
        came()
        update()
    }

    // MARK: Keys

    /// Up and down: in the list from line to line, in a request to the next one.
    func step(_ way: Int) {
        guard writing == nil, pages.isEmpty, current?.motion != .asking, !cards.isEmpty else { return }
        let now = cards.firstIndex { $0.id == cursor } ?? (way > 0 ? -1 : cards.count)
        let card = cards[min(max(now + way, 0), cards.count - 1)]
        if current != nil { return card === current ? () : show(card.id) }
        (usesKeys, cursor) = (true, card.id)
    }

    /// Return, on a line.
    func openByKey() {
        if showsList, usesKeys, let cursor, cards.contains(where: { $0.id == cursor }) { show(cursor) }
    }

    /// Escape: out of where he is. `false`: that is out of the panel.
    public func escape() -> Bool {
        if let writing {
            writing.card.note = ""
            endNote()
        } else if current?.motion == .asking { cancel() } else if showsList { return false } else { back() }
        return true
    }
}

/// A part of the list in its window.
struct PointerPart {
    weak var view: NSView?
    @MainActor var isUnderPointer: Bool {
        guard let view, let window = view.window, window.isVisible else { return false }
        return view.bounds.contains(view.convert(window.mouseLocationOutsideOfEventStream, from: nil))
    }
}
#endif
