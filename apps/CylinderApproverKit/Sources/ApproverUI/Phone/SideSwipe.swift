#if os(iOS)
// Swiping to the side over content that scrolls up and down. The first few points decide: mostly to the
// side is a swipe and the text stands still, anything else scrolls and the card stands still.
import SwiftUI
import UIKit

struct SidePan: UIGestureRecognizerRepresentable {
    let moved: (CGFloat) -> Void
    let ended: (CGFloat) -> Void

    init(moved: @escaping (CGFloat) -> Void, ended: @escaping (CGFloat) -> Void) {
        self.moved = moved
        self.ended = ended
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Judge { Judge() }

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        pan.maximumNumberOfTouches = 1
        pan.delegate = context.coordinator
        return pan
    }

    func handleUIGestureRecognizerAction(_ pan: UIPanGestureRecognizer, context: Context) {
        let window = pan.view?.window
        switch pan.state {
        case .began, .changed: moved(pan.translation(in: window).x)
        case .ended: ended(pan.velocity(in: window).x)
        case .cancelled, .failed:
            // Something else took the finger, a call for example: that decides nothing.
            moved(0)
            ended(0)
        default: break
        }
    }

    final class Judge: NSObject, UIGestureRecognizerDelegate {
        func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            guard let pan = recognizer as? UIPanGestureRecognizer else { return true }
            let speed = pan.velocity(in: pan.view?.window)
            // To the right it has to be clearly to the side: scrolling with a bent thumb is no yes.
            return abs(speed.x) > abs(speed.y) * (speed.x > 0 ? 2 : 1.4)
        }

        /// The text waits until this one has judged, which it does with the first movement.
        func gestureRecognizer(_ own: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool {
            other is UIPanGestureRecognizer && other.view is UIScrollView
        }
    }
}
#endif
