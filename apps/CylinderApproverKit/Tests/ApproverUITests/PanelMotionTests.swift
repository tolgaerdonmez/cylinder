#if os(macOS)
import ApproverCore
import Foundation
import Testing

@testable import ApproverUI

/// How the panel gets from one page to the next, as far as it does not depend on the moment one looks. For the rest
/// there is the film: `scripts/gallery.sh film`.
@MainActor
@Suite(.serialized, .onePanelAtATime) struct PanelMotionTests {
    private let fixtures = Fixtures.fixed
    private var three: [RequestModel] { [fixtures.partialRequest, fixtures.jobRequest, fixtures.wordRequest] }

    private func stage(_ requests: [RequestModel], scale: CGFloat = 1) async -> PanelStage {
        let stage = PanelStage(requests, scale: scale, inPanel: true)
        await stage.rest(0.4)
        return stage
    }

    /// The heights the card has on the way, seen as often as this Mac gets to it. The window stands still and the card
    /// hangs from the same place in all of them.
    private func heights(_ stage: PanelStage, _ change: () -> Void) async throws -> [CGFloat] {
        let panel = try #require(stage.panel), window = panel.frame, top = panel.cardFrame.minY
        var seen = [panel.cardFrame.height]
        change()
        let end = Date.now + 0.7
        while Date.now < end {
            try await Task.sleep(for: .milliseconds(4))
            #expect(panel.frame == window && panel.cardFrame.minY == top)
            if panel.cardFrame.height != seen.last { seen.append(panel.cardFrame.height) }
        }
        return seen
    }

    @Test func theLowerEdgeGoesOneWayAndArrives() {
        for (from, to) in [(493.0, 680.0), (680.0, 200.0), (405.0, 405.0)] {
            let glide = Glide(from: from, to: to, began: 10)
            let heights = stride(from: 9.99, through: 10.5, by: 1 / 120).map(glide.height)
            #expect(heights.first == from && heights.last == to)
            #expect(zip(heights, heights.dropFirst()).allSatisfy { to >= from ? $0 <= $1 : $0 >= $1 }, "never back")
            #expect(zip(heights, heights.dropFirst()).allSatisfy { abs($0 - $1) <= abs(from - to) / 8 }, "never a jump")
        }
    }

    @Test func theWindowStandsStillAndOnlyTheCardGrows() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        let inbox = stage.inbox, request = Size.request(in: inbox.room)
        let opened = try await heights(stage) { inbox.pick(inbox.cards[0]) }, list = opened[0]
        #expect(list > 100 && list < request && opened.last == request && opened == opened.sorted())
        let back = try await heights(stage) { inbox.back() }
        #expect(back.last == list && back == back.sorted(by: >), "not first as tall as the taller of the two")
        let machines = try await heights(stage) { inbox.go(to: .machines) }
        #expect(machines.last != list && machines.last != request)
        _ = try await heights(stage) { inbox.back() }
        let shorter = try await heights(stage) { stage.session.fixturePending.requests = Array(three.prefix(1)) }
        #expect(shorter.last! < list && shorter == shorter.sorted(by: >))
    }

    /// While the pages still dissolve, there are two of the same.
    @Test func backAndForthEndsWithTheRightHeight() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        let list = stage.panel?.cardFrame.height, request = Size.request(in: stage.inbox.room)
        for count in 1...5 {
            if count.isMultiple(of: 2) { stage.inbox.back() } else { stage.inbox.pick(stage.inbox.cards[0]) }
            await stage.rest(0.04)
        }
        await stage.rest(0.7)
        #expect(stage.inbox.current != nil && stage.panel?.cardFrame.height == request)
        stage.inbox.back()
        await stage.rest(0.7)
        #expect(stage.panel?.cardFrame.height == list)
    }

    @Test func withReduceMotionItIsThereAtOnce() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        stage.holdStill()
        #expect(try await heights(stage) { stage.inbox.pick(stage.inbox.cards[0]) }.count == 2)
        #expect(try await heights(stage) { stage.inbox.back() }.count == 2)
    }

    @Test func clicksAndKeysReachThePage() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        let inbox = stage.inbox
        await stage.click("Read pull requests in acme/site")
        #expect(inbox.current?.id == fixtures.wordRequest.id)
        await stage.click("Back to the list")
        #expect(inbox.showsList)
        await stage.key(.down)
        await stage.key(.enter)
        #expect(inbox.current != nil, "the keys open a line")
        await stage.key(.escape)
        #expect(inbox.showsList && !stage.hasClosed)
        await stage.key(.escape)
        #expect(stage.hasClosed)
    }

    @Test func whatFadesOutTakesNothingAndCanComeBack() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        let panel = try #require(stage.panel), line = try #require(stage.place("Read pull requests in acme/site"))
        var gone = 0
        panel.hide { gone += 1 }
        #expect(!panel.isShown && panel.isVisible)
        await stage.click(at: CGPoint(x: line.midX, y: line.midY))
        #expect(stage.inbox.showsList, "nothing was opened")
        await stage.until { !panel.isVisible }
        #expect(gone == 1)
        panel.show(under: PanelStage.item, on: PanelStage.screen)
        panel.hide { gone += 1 }
        panel.show(under: PanelStage.item, on: PanelStage.screen)
        await stage.rest(0.5)
        #expect(panel.isShown && panel.isVisible && panel.alphaValue == 1 && gone == 1, "opened again, it stays")
    }

    /// As with a click on a notification: it opens, and right after that a link brings another page.
    @Test func whatNobodySawComeIsJustThere() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        let panel = try #require(stage.panel), inbox = stage.inbox
        panel.hide()
        await inbox.closes()?.value
        await stage.until { !panel.isVisible }
        let seen = try await heights(stage) {
            inbox.willOpen()
            panel.show(under: PanelStage.item, on: PanelStage.screen)
            inbox.opens()
            inbox.open(three[1].id)
        }
        #expect(inbox.current?.id == three[1].id && seen.count == 2, "no way there: \(seen)")
        #expect(!stage.shows("3 waiting") || stage.shows("Back to the list"))
    }

    /// Under the middle of the item, and never over the edge of the screen.
    @Test func itHangsUnderTheItem() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        let panel = try #require(stage.panel), screen = PanelStage.screen
        func left(_ x: CGFloat) -> CGFloat {
            panel.move(under: CGRect(x: x, y: 1000, width: 40, height: 22), on: screen)
            return panel.frame.minX + 20_000
        }
        #expect(left(1200) == 1220 - Size.panel / 2 && panel.frame.maxY == 1000)
        #expect(left(1950) == screen.maxX - HangingPanel.margin - Size.panel)
        #expect(left(5) == HangingPanel.margin)
    }

    @Test func largerTextMakesItWider() async throws {
        let stage = await stage(three, scale: 1.4)
        defer { stage.close() }
        #expect(Size.panel > 440 && stage.panel?.frame.width == Size.panel)
    }
}
#endif
