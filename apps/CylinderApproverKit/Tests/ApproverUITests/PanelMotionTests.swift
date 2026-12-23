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
        let stage = PanelStage(requests, scale: scale, inPopover: true)
        stage.window.setContentSize(CGSize(width: Size.panel, height: 680))
        await stage.rest(0.4)
        return stage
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

    /// Not the taller one of the two that dissolve into each other, and nothing on the way.
    @Test func theWindowIsToldOnlyTheHeightOfThePageThatComes() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        let popover = try #require(stage.popover)
        var told: [CGFloat] = []
        let watch = popover.observe(\.contentSize, options: .new) { _, change in
            // AppKit says each of them twice.
            if let height = change.newValue?.height, height != told.last { told.append(height) }
        }
        defer { watch.invalidate() }
        let list = popover.contentSize.height, request = Size.request(in: stage.inbox.room)
        #expect(popover.contentSize.width == Size.panel && list > 100 && list < request)
        stage.inbox.pick(stage.inbox.cards[0])
        await stage.rest(0.4)
        stage.inbox.back()
        await stage.rest(0.4)
        #expect(told == [request, list])
        stage.inbox.go(to: .machines)
        await stage.rest(0.4)
        #expect(told.count == 3 && told.last.map { $0 != list && $0 != request } == true)
        stage.inbox.back()
        await stage.rest(0.4)
        #expect(told.count == 4 && told.last == list)
        stage.session.fixturePending.requests = Array(three.prefix(1))
        await stage.until { told.last != list }
        #expect(told.count == 5 && told.last.map { $0 < list } == true, "a shorter list, a shorter panel")
    }

    /// While the pages still dissolve, there are two of the same.
    @Test func backAndForthEndsWithTheRightHeight() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        let list = stage.popover?.contentSize.height, request = Size.request(in: stage.inbox.room)
        for count in 1...5 {
            if count.isMultiple(of: 2) { stage.inbox.back() } else { stage.inbox.pick(stage.inbox.cards[0]) }
            await stage.rest(0.04)
        }
        await stage.rest(0.5)
        #expect(stage.inbox.current != nil && stage.popover?.contentSize.height == request)
        stage.inbox.back()
        await stage.rest(0.5)
        #expect(stage.popover?.contentSize.height == list)
    }

    /// The window is not as tall as the page while it glides.
    @Test func thePageHangsFromTheTop() async throws {
        let stage = await stage(three)
        defer { stage.close() }
        for isOpen in [false, true] {
            if isOpen { stage.inbox.pick(stage.inbox.cards[0]) }
            var depths: Set<CGFloat> = []
            for height in [680.0, 493, 300, 251] {
                stage.window.setContentSize(CGSize(width: Size.panel, height: height))
                await stage.rest(0.3)
                let title = try #require(stage.place(isOpen ? "Back to the list" : "3 waiting"))
                depths.insert((height - title.maxY).rounded())
            }
            #expect(depths.count == 1 && depths.allSatisfy { $0 > 0 && $0 < Size.head }, "\(depths)")
        }
    }

    /// The page is not the popover's own view, but in one.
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

    @Test func largerTextMakesItWider() async throws {
        let stage = await stage(three, scale: 1.4)
        defer { stage.close() }
        #expect(Size.panel > 440 && stage.popover?.contentSize.width == Size.panel)
    }
}
#endif
