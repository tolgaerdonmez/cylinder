#if os(macOS)
// What only the Mac's look has: sizes of targets, buttons that show the pointer, and scrolling without a bar.
// Type, colour and space are those of `Look.swift`.
//
//   Colour  Black, grey and white. Green only on a yes, orange only where he should look closely, red only on
//           ending an access for good. A list of harmless requests has no colour at all.
//   Targets 44 for the two answers and for every line of a list, 32 for everything else.
import SwiftUI

@MainActor
enum Size {
    private static var scale: CGFloat { TextSize.shared.scale }
    /// Larger text gets a wider panel, but not by as much: longer lines would be harder to read.
    private static var widening: CGFloat { 1 + (scale - 1) * 0.6 }

    static let page: CGFloat = 24
    static var panel: CGFloat { (440 * widening).rounded() }
    /// The same for every request, so that the answers are always in the same place on the screen. Most requests
    /// fit: with 600, seven of the ten samples had to be scrolled before a yes, with 680 only the long one.
    static func request(in room: CGFloat) -> CGFloat { min(680 * scale, room).rounded() }
    static var head: CGFloat { (56 * scale).rounded() }
    static var answer: CGFloat { (44 * scale).rounded() }
    static var small: CGFloat { (32 * scale).rounded() }
    static var tick: CGFloat { (20 * scale).rounded() }
    /// The sign of a line, and its "Deny" under the pointer.
    static var sign: CGFloat { (16 * scale).rounded() }
    static var deny: CGFloat { (60 * scale).rounded() }
    static var no: CGFloat { (132 * widening).rounded() }
    static var yes: CGFloat { (208 * widening).rounded() }
}

/// One of the two answers. Both keep their size whatever they say, so nothing moves between two requests.
struct AnswerStyle: ButtonStyle {
    enum Side { case left, right }
    let side: Side
    /// Green: a click now is a yes.
    var isYes = false

    func makeBody(configuration: Configuration) -> some View { Pressed(configuration: configuration, side: side, isYes: isYes) }

    private struct Pressed: View {
        let configuration: Configuration
        let side: Side
        let isYes: Bool
        @State private var isPointedAt = false
        @Environment(\.isEnabled) private var isEnabled

        var body: some View {
            configuration.label
                .font(Letters.strong).lineLimit(1).minimumScaleFactor(0.8)
                .foregroundStyle(isYes ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
                .padding(.horizontal, Space.s)
                .frame(width: side == .left ? Size.no : Size.yes, height: Size.answer)
                .background(isYes ? AnyShapeStyle(Ink.yesFill) : AnyShapeStyle(Ink.quiet.opacity(0.17)), in: Capsule())
                .overlay { Capsule().fill(.primary.opacity(configuration.isPressed ? 0.16 : isPointedAt && isEnabled ? 0.06 : 0)) }
                .opacity(isEnabled ? 1 : 0.5)
                .contentShape(Capsule())
                .onHover { isPointedAt = $0 }
        }
    }
}

/// Everything else that can be clicked: a word, and a field behind it under the pointer.
struct Quiet: ButtonStyle {
    /// It has its field always, where it would else not look like a button.
    var hasField = false

    func makeBody(configuration: Configuration) -> some View { Pressed(configuration: configuration, hasField: hasField) }

    private struct Pressed: View {
        let configuration: Configuration
        let hasField: Bool
        @State private var isPointedAt = false

        var body: some View {
            configuration.label
                .lineLimit(1).fixedSize()
                .padding(.horizontal, Space.m).frame(minHeight: Size.small)
                .background(.primary.opacity(configuration.isPressed ? 0.14 : isPointedAt ? 0.06 : 0), in: Capsule())
                .background(hasField ? AnyShapeStyle(Ink.quiet.opacity(0.12)) : AnyShapeStyle(.clear), in: Capsule())
                .contentShape(Capsule())
                .onHover { isPointedAt = $0 }
        }
    }
}

/// A line of a list: all of it can be clicked.
struct LineField: ButtonStyle {
    var hasKeys = false

    func makeBody(configuration: Configuration) -> some View { Pressed(configuration: configuration, hasKeys: hasKeys) }

    private struct Pressed: View {
        let configuration: Configuration
        let hasKeys: Bool
        @State private var isPointedAt = false

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
            configuration.label
                .padding(.horizontal, Size.page - Space.m).padding(.vertical, Space.s)
                .frame(maxWidth: .infinity, minHeight: Size.answer, alignment: .leading)
                .background(.primary.opacity(configuration.isPressed ? 0.12 : isPointedAt || hasKeys ? 0.05 : 0), in: shape)
                .overlay { if hasKeys { shape.strokeBorder(Ink.quiet, lineWidth: 1.5) } }
                .contentShape(shape)
                .onHover { isPointedAt = $0 }
                .padding(.horizontal, Space.m)
        }
    }
}

/// One of a few, as wide as the panel.
struct Segments<Choice: Hashable>: View {
    let choices: [(value: Choice, name: String)]
    let picked: Choice?
    var asksForLook = false
    let pick: (Choice) -> Void

    var body: some View {
        HStack(spacing: Space.xs) {
            ForEach(choices, id: \.value) { choice in
                let isOn = picked == choice.value
                Button { pick(choice.value) } label: {
                    Text(verbatim: choice.name).font(isOn ? Letters.strong : Letters.plain)
                        .foregroundStyle(isOn ? AnyShapeStyle(.primary) : AnyShapeStyle(Ink.quiet))
                        .frame(maxWidth: .infinity, minHeight: Size.small + Space.xs)
                        .background { if isOn { Capsule().fill(Ink.card).shadow(color: .black.opacity(0.14), radius: 2, y: 1) } }
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain).accessibilityAddTraits(isOn ? .isSelected : [])
            }
        }
        .padding(Space.xs)
        .background(asksForLook ? Ink.careTint : Ink.speech, in: Capsule())
    }
}

/// As high as what it holds, but never higher than `most`: from there on it scrolls.
struct Capped: Layout {
    let most: CGFloat
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let wants = subviews.first?.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil)) ?? .zero
        return CGSize(width: proposal.width ?? wants.width, height: min(wants.height, most))
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// What goes on below fades out. No scroll bar: where a Mac always shows one, the text would jump aside.
struct Fades: ViewModifier {
    @State private var hasMoreBelow = false
    func body(content: Content) -> some View {
        content
            .scrollBounceBehavior(.basedOnSize).scrollIndicators(.never)
            .onScrollGeometryChange(for: Bool.self) { $0.below > 4 } action: { hasMoreBelow = $1 }
            .mask {
                VStack(spacing: 0) {
                    Rectangle()
                    LinearGradient(colors: [.black, .black.opacity(hasMoreBelow ? 0 : 1)], startPoint: .top, endPoint: .bottom)
                        .frame(height: 40)
                }
            }
    }
}

extension ScrollGeometry {
    /// How much is still out of sight.
    var below: CGFloat { contentSize.height + contentInsets.bottom - contentOffset.y - containerSize.height }
}

/// Tells `Inbox` where a part of the list is, so that it can ask for the pointer.
struct PointerProbe: NSViewRepresentable {
    let inbox: Inbox
    let part: Inbox.Pointer

    final class Clear: NSView {
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
    func makeNSView(context: Context) -> Clear {
        let view = Clear()
        inbox.parts[part] = PointerPart(view: view)
        return view
    }
    func updateNSView(_ view: Clear, context: Context) {}
}
#endif
