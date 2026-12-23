// The one look of both apps: type, colour, space and shape. Every page uses exactly this.
//
//   Type    One family, the system's. Four sizes, two weights. Exact strings are monospaced.
//           On the Mac 22, 17, 14 and 12, grown by the size he picked in the settings.
//   Colour  Three, each with one meaning: green is yes, red is no, orange is "look closely".
//           Everything else is black, grey and white.
//   Space   4 inside a pair of lines, 8 inside a part, 16 between lines of a list and at the bubble's edge,
//           24 between parts and at the card's edge. Nothing else. On the Mac 4, 8, 12, 16 and 24.
//   Shape   One card, on the Mac none: the panel is the card. What an agent wrote stands in a speech bubble, everywhere, and nothing else does.
import SwiftUI

#if os(macOS)
/// The Mac has no text size that every app follows, so this one has its own, in its settings. Whoever draws
/// with `Letters` or `Size` follows it.
@MainActor @Observable
public final class TextSize {
    public static let shared = TextSize()
    /// 1: as designed.
    public var scale: CGFloat = 1
    public static let choices: [(name: String, scale: CGFloat)] = [("Normal", 1), ("Larger", 1.2), ("Largest", 1.4)]
}

@MainActor
enum Letters {
    /// One per screen, and few screens have one.
    static var large: Font { sized(22, .semibold) }
    static var title: Font { sized(17, .semibold) }
    static var strong: Font { sized(14, .semibold) }
    static var plain: Font { sized(14) }
    static var small: Font { sized(12) }
    static var smallStrong: Font { sized(12, .semibold) }
    static var exact: Font { sized(12).monospaced() }

    private static func sized(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
        .system(size: size * TextSize.shared.scale, weight: weight)
    }
}
#else
enum Letters {
    /// One per screen: the sentence it is about.
    static let large = Font.largeTitle.weight(.semibold)
    static let title = Font.title3.weight(.semibold)
    static let strong = Font.body.weight(.semibold)
    static let plain = Font.body
    /// Never in the system's pale grey: small text has its own, darker `Ink.quiet`.
    static let small = Font.subheadline
    static let smallStrong = Font.subheadline.weight(.semibold)
    static let exact = Font.footnote.monospaced()
}
#endif

enum Space {
    static let xs: CGFloat = 4
    static let s: CGFloat = 8
    #if os(macOS)
    static let m: CGFloat = 12
    static let l: CGFloat = 16
    #else
    static let m: CGFloat = 16
    static let l: CGFloat = 24
    #endif
    /// The column of the marks in front of a line.
    static let mark: CGFloat = 24
}

enum Corner {
    static let card: CGFloat = 32
    /// Inside a card, so that both curves share a centre.
    static let inner: CGFloat = 16
}

/// The colours. They are in code and not in an asset catalog, so that a test can measure the contrast.
enum Ink: ShapeStyle, CaseIterable {
    case yes, no, care
    /// What is read second.
    case quiet
    /// Under white text.
    case yesFill, noFill, careFill
    /// Behind a line that asks for a look.
    case careTint
    case page, card, speech, line

    func rgb(dark: Bool, moreContrast more: Bool) -> Tone.RGB {
        let values: (light: UInt32, lightMore: UInt32, dark: UInt32, darkMore: UInt32) =
            switch self {
            case .yes: (0x14_7A3C, 0x0C_5729, 0x4C_D27F, 0x86_E8A9)
            case .no: (0xC2_1F1A, 0x93_100C, 0xFF_7A70, 0xFF_A8A1)
            case .care: (0xA3_4A00, 0x78_3500, 0xFF_A94D, 0xFF_C98F)
            case .quiet: (0x5B_6169, 0x3E_434A, 0xAE_B4BC, 0xD3_D7DC)
            case .yesFill: (0x17_7D3F, 0x0C_5729, 0x1B_7F42, 0x0F_6331)
            case .noFill: (0xC9_2A20, 0x93_100C, 0xBF_2B22, 0x9C_1C15)
            case .careFill: (0xB0_5200, 0x78_3500, 0xA8_5006, 0x80_3A00)
            case .careTint: (0xFF_EFDD, 0xFF_EFDD, 0x3B_2811, 0x3B_2811)
            // The steel of the icon.
            case .page: (0xE6_E8EB, 0xE6_E8EB, 0x0C_0D0F, 0x00_0000)
            case .card: (0xFF_FFFF, 0xFF_FFFF, 0x1C_1E21, 0x1C_1E21)
            case .speech: (0xEE_F0F3, 0xEE_F0F3, 0x2E_3136, 0x2E_3136)
            case .line: (0xD9_DCE0, 0x8A_8F96, 0x34_373C, 0x7C_8188)
            }
        return Tone.RGB(dark ? (more ? values.darkMore : values.dark) : more ? values.lightMore : values.light)
    }

    func resolve(in environment: EnvironmentValues) -> Color {
        rgb(dark: environment.colorScheme == .dark, moreContrast: environment.colorSchemeContrast == .increased).color
    }

    /// `yesFill`, for the system's button, which takes a colour only.
    static let yesButton = Ink.yesFill.rgb(dark: false, moreContrast: false).color
}

/// The one card of the iPhone.
private struct CardShape: ViewModifier {
    let lifted: CGFloat
    @Environment(\.colorScheme) private var scheme
    @Environment(\.isFlat) private var isFlat
    func body(content: Content) -> some View {
        if isFlat {
            content
        } else {
            let shape = RoundedRectangle(cornerRadius: Corner.card, style: .continuous)
            content
                .background(Ink.card, in: shape)
                .clipShape(shape)
                .overlay { shape.strokeBorder(Ink.line, lineWidth: scheme == .dark ? 1 : 0.5) }
                .shadow(color: .black.opacity(scheme == .dark ? 0.5 : 0.10 * lifted), radius: 18, y: 8)
        }
    }
}

extension EnvironmentValues {
    /// Lines on one plain ground instead of cards and tinted boxes: the Mac's panel.
    @Entry var isFlat = false
}

extension View {
    func card(lifted: CGFloat = 1) -> some View { modifier(CardShape(lifted: lifted)) }
    /// Never cut: text of a decision wraps.
    func whole() -> some View { fixedSize(horizontal: false, vertical: true) }
}

/// Speech: a rounded box with a tail at the lower left, towards who speaks.
struct SpeechShape: Shape {
    static let tail: CGFloat = 9

    func path(in rect: CGRect) -> Path {
        let box = CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: rect.height - Self.tail)
        let body = Path(roundedRect: box, cornerRadius: min(Corner.inner, box.height / 2), style: .continuous)
        let left = rect.minX + 22
        var tail = Path()
        tail.move(to: CGPoint(x: left, y: box.maxY - 4))
        tail.addQuadCurve(to: CGPoint(x: left - 5, y: rect.maxY), control: CGPoint(x: left + 1, y: rect.maxY - 3))
        tail.addQuadCurve(to: CGPoint(x: left + 18, y: box.maxY - 4), control: CGPoint(x: left + 11, y: rect.maxY - 2))
        tail.closeSubpath()
        return body.union(tail)
    }
}

/// What the hand feels.
@MainActor
enum Feel {
    /// `load`: far enough, now wait. `arm`: letting go does it.
    case load, arm, disarm, tick, blocked, done

    static func now(_ feel: Feel) {
        #if os(iOS) && !targetEnvironment(simulator)
        switch feel {
        case .load: UIImpactFeedbackGenerator(style: .soft).impactOccurred(intensity: 0.7)
        case .arm: UIImpactFeedbackGenerator(style: .rigid).impactOccurred(intensity: 1)
        case .disarm: UIImpactFeedbackGenerator(style: .soft).impactOccurred(intensity: 0.5)
        case .tick: UISelectionFeedbackGenerator().selectionChanged()
        case .blocked: UINotificationFeedbackGenerator().notificationOccurred(.warning)
        case .done: UINotificationFeedbackGenerator().notificationOccurred(.success)
        }
        #endif
    }
}
