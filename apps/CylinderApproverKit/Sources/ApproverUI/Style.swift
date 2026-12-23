import SwiftUI

/// Sizes that differ between the phone and the Mac panel.
enum Metrics {
    #if os(macOS)
    static let pad: CGFloat = 16
    static let gap: CGFloat = 12
    static let avatar: CGFloat = 30
    static let icon: CGFloat = 20
    #else
    static let pad: CGFloat = 20
    static let gap: CGFloat = 16
    static let avatar: CGFloat = 42
    static let icon: CGFloat = 24
    #endif
}

/// The colours that carry a meaning. Each has a value for light and dark, and one for more contrast.
/// They are in code and not in an asset catalog, so that a test can measure the contrast of the text.
///
/// Everything else uses the system's own styles (`.primary`, `.secondary`, `.fill`, `.tint`).
enum Tone: ShapeStyle, CaseIterable {
    /// The opaque fill of the danger band and of the filled chip, under white text.
    case dangerFill
    /// Red text and symbols on the background or on `dangerTint`.
    case danger
    /// The background of a dangerous row.
    case dangerTint
    /// Asked for the owner's word.
    case word
    case wordTint
    /// Labels, advisory boxes, things to look at.
    case caution
    case cautionTint
    case good

    struct RGB: Equatable {
        let red, green, blue: Double
        init(_ hex: UInt32) {
            red = Double(hex >> 16 & 0xFF) / 255
            green = Double(hex >> 8 & 0xFF) / 255
            blue = Double(hex & 0xFF) / 255
        }
        var color: Color { Color(.sRGB, red: red, green: green, blue: blue) }
    }

    func rgb(dark: Bool, moreContrast: Bool) -> RGB {
        let values: (light: UInt32, lightMore: UInt32, dark: UInt32, darkMore: UInt32) =
            switch self {
            case .dangerFill: (0xE0_1B24, 0xB0_0010, 0xD4_1C26, 0xB0_0010)
            case .danger: (0xCF_0F1B, 0xA0_000C, 0xFF_6B66, 0xFF_9A96)
            case .dangerTint: (0xFF_ECED, 0xFF_ECED, 0x2A_0C0E, 0x2A_0C0E)
            case .word: (0x00_62C9, 0x00_4A9C, 0x5C_B0FF, 0x99_CEFF)
            case .wordTint: (0xDF_EEFF, 0xDF_EEFF, 0x0B_2744, 0x0B_2744)
            case .caution: (0x9A_4A00, 0x74_3600, 0xFF_B454, 0xFF_CD8C)
            case .cautionTint: (0xFF_EEDC, 0xFF_EEDC, 0x36_2208, 0x36_2208)
            case .good: (0x1F_8A3D, 0x12_6629, 0x3D_D166, 0x74_E694)
            }
        return RGB(dark ? (moreContrast ? values.darkMore : values.dark) : moreContrast ? values.lightMore : values.light)
    }

    func resolve(in environment: EnvironmentValues) -> Color {
        rgb(dark: environment.colorScheme == .dark, moreContrast: environment.colorSchemeContrast == .increased).color
    }
}

/// A row that opens something: plain, and darker while pressed.
struct RowButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
            .background { if configuration.isPressed { Rectangle().fill(.fill.secondary) } }
    }
}

extension ButtonStyle where Self == RowButtonStyle {
    static var row: RowButtonStyle { RowButtonStyle() }
}

/// Where the views get the time. Replace it to show a fixed moment.
public struct ApproverClock: Sendable {
    let now: @Sendable () -> Date
    public init(_ now: @escaping @Sendable () -> Date) { self.now = now }
    public static let system = ApproverClock { Date() }
}

extension EnvironmentValues {
    @Entry public var approverClock = ApproverClock.system
}

/// Content that depends on the time, drawn again as it passes.
struct Live<Content: View>: View {
    private let every: TimeInterval
    private let content: (Date) -> Content
    @Environment(\.approverClock) private var clock

    init(every: TimeInterval = 20, @ViewBuilder _ content: @escaping (Date) -> Content) {
        self.every = every
        self.content = content
    }

    var body: some View {
        TimelineView(.periodic(from: .now, by: every)) { _ in content(clock.now()) }
    }
}

/// A row that puts its parts below each other when the text is very large.
struct FlexRow<Content: View>: View {
    var alignment: VerticalAlignment = .firstTextBaseline
    var spacing: CGFloat = 6
    @ViewBuilder var content: Content
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let layout =
            typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
            : AnyLayout(HStackLayout(alignment: alignment, spacing: spacing))
        layout { content }
    }
}

/// Fades what changes, and changes it at once when less motion is wanted.
private struct CalmChange<Value: Equatable>: ViewModifier {
    let value: Value
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    func body(content: Content) -> some View {
        content.animation(reduceMotion ? nil : .easeInOut(duration: 0.2), value: value)
    }
}

/// For short texts at the end of a row, which others make room for. At the largest sizes nothing is short,
/// so there they wrap like the rest.
private struct KeepsItsWidth: ViewModifier {
    @Environment(\.dynamicTypeSize) private var typeSize
    func body(content: Content) -> some View {
        content.fixedSize(horizontal: !typeSize.isAccessibilitySize, vertical: true)
    }
}

/// One line, or three when the text is very large and one line holds next to nothing.
private struct ShortName: ViewModifier {
    @Environment(\.dynamicTypeSize) private var typeSize
    func body(content: Content) -> some View { content.lineLimit(typeSize.isAccessibilitySize ? 3 : 1) }
}

extension View {
    /// A button that is only its words, in the accent colour on both platforms.
    func textButtons() -> some View {
        #if os(macOS)
        buttonStyle(.link)
        #else
        buttonStyle(.borderless)
        #endif
    }

    func calmChange(of value: some Equatable) -> some View { modifier(CalmChange(value: value)) }
    func keepsItsWidth() -> some View { modifier(KeepsItsWidth()) }
    func shortName() -> some View { modifier(ShortName()) }
}

/// A symbol in front of a row, on a coloured tile or without one. It grows with the text, up to a point.
struct RowSymbol: View {
    let name: String
    var tone = AnyShapeStyle(.secondary)
    var tile: AnyShapeStyle?
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        let side = 28 * min(scale, 1.7)
        Image(systemName: name)
            .font(.system(size: side * (tile == nil ? 0.6 : 0.46)))
            .foregroundStyle(tone)
            .frame(width: side, height: side)
            .background { if let tile { RoundedRectangle(cornerRadius: side * 0.28).fill(tile) } }
    }
}

/// Lets chips flow into the next line instead of being cut.
struct FlowLayout: Layout {
    var spacing: CGFloat = 5

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let frames = frames(in: proposal.width ?? .infinity, subviews)
        return CGSize(width: frames.map(\.maxX).max() ?? 0, height: frames.map(\.maxY).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (subview, frame) in zip(subviews, frames(in: bounds.width, subviews)) {
            subview.place(
                at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                proposal: ProposedViewSize(frame.size))
        }
    }

    private func frames(in width: CGFloat, _ subviews: Subviews) -> [CGRect] {
        var frames: [CGRect] = []
        var (x, y, lineHeight): (CGFloat, CGFloat, CGFloat) = (0, 0, 0)
        for subview in subviews {
            let size = subview.sizeThatFits(ProposedViewSize(width: width, height: nil))
            if x > 0, x + size.width > width {
                (x, y) = (0, y + lineHeight + spacing)
                lineHeight = 0
            }
            frames.append(CGRect(origin: CGPoint(x: x, y: y), size: size))
            x += size.width + spacing
            lineHeight = max(lineHeight, size.height)
        }
        return frames
    }
}

/// Scrolls only when its content is higher than `maxHeight`, and is no higher than its content.
struct FittedScroll<Content: View>: View {
    let maxHeight: CGFloat
    @ViewBuilder var content: Content
    @State private var height: CGFloat = 1

    var body: some View {
        ScrollView {
            content.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: min(max(height, 1), maxHeight))
    }
}

extension View {
    /// For exact strings. The system breaks long words with a hyphen when the text is large, and in a
    /// command or a capability that would be a sign nobody wrote. No language: no such rules.
    func unhyphenated() -> some View {
        typesettingLanguage(.explicit(Locale.Language(identifier: "zxx")))
    }
}

extension View {
    func inlineTitle() -> some View {
        #if os(iOS)
        navigationBarTitleDisplayMode(.inline)
        #else
        self
        #endif
    }
}
