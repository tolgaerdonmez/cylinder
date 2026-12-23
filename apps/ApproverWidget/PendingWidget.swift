import ApproverCore
import SwiftUI
import WidgetKit

/// How many requests wait, when the first one runs out, and how old that is. No request text: a
/// widget is on the Lock Screen too. Tapping it opens the list of what waits.
@main
struct PendingWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "pending", provider: Provider()) { entry in
            PendingView(entry: entry.model)
                .containerBackground(for: .widget) { Color(.systemBackground) }
                .widgetURL(URL(string: "cylinder-approver://pending"))
        }
        .configurationDisplayName("Waiting requests")
        .description("How many requests of your agents wait for you.")
        .supportedFamilies([.systemSmall, .accessoryCircular, .accessoryRectangular, .accessoryInline])
    }
}

struct Entry: TimelineEntry {
    let model: WidgetEntryModel
    var date: Date { model.date }
}

struct Provider: TimelineProvider {
    /// iOS decides; it gives a widget that is looked at some 40 to 70 reloads a day.
    private static let nextLook: TimeInterval = 30 * 60

    private static func entries(for snapshot: WidgetSnapshot?) -> [Entry] {
        WidgetEntryModel.timeline(for: snapshot, from: .now).map(Entry.init)
    }

    func placeholder(in context: Context) -> Entry {
        Self.entries(for: WidgetSnapshot(pending: 0, nextExpiryAt: nil, asOf: .now))[0]
    }

    func getSnapshot(in context: Context, completion: @escaping (Entry) -> Void) {
        let identity = AppIdentity(info: Bundle.main.infoDictionary)
        // The gallery shows an example before anything is paired.
        let example = WidgetSnapshot(pending: 2, nextExpiryAt: .now.addingTimeInterval(40 * 60), asOf: .now)
        let known = identity.flatMap { WidgetSnapshot.load(from: $0.cacheDirectory()) }
        completion(Self.entries(for: context.isPreview ? example : known)[0])
    }

    func getTimeline(in context: Context, completion: @escaping @Sendable (Timeline<Entry>) -> Void) {
        Task {
            let configuration = AppIdentity(info: Bundle.main.infoDictionary)?.readingConfiguration()
            var snapshot: WidgetSnapshot?
            if let configuration { snapshot = await WidgetSnapshot.fetch(configuration) }
            completion(
                Timeline(
                    entries: Self.entries(for: snapshot), policy: .after(.now.addingTimeInterval(Self.nextLook))))
        }
    }
}

struct PendingView: View {
    let entry: WidgetEntryModel
    @Environment(\.widgetFamily) private var family

    private var waiting: Int { entry.pending ?? 0 }
    private var isPaired: Bool { entry.pending != nil }
    private var words: String {
        guard isPaired else { return "Not paired" }
        return waiting == 0 ? "Nothing waits" : waiting == 1 ? "1 request waits" : "\(waiting) requests wait"
    }

    var body: some View {
        switch family {
        case .accessoryInline: Label { Text(inline) } icon: { Image(systemName: "key") }
        case .accessoryCircular: circle
        case .accessoryRectangular: details.font(.caption)
        default: square
        }
    }

    private var circle: some View {
        ZStack {
            AccessoryWidgetBackground()
            VStack(spacing: 0) {
                HStack(spacing: 2) {
                    Image(systemName: "key").font(.caption2)
                    Text(isPaired ? "\(waiting)" : "–").font(.title3.bold()).widgetAccentable()
                }
                if let asOf = entry.asOf { Text(asOf, style: .time).font(.caption2).minimumScaleFactor(0.6) }
            }
            .lineLimit(1)
            .padding(4)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(inline)
    }

    /// One line with the age, because old counts look like new ones.
    private var inline: String {
        guard let asOf = entry.asOf else { return words }
        let time = asOf.formatted(date: .omitted, time: .shortened)
        return waiting == 0 ? "None at \(time)" : "\(waiting) waiting at \(time)"
    }

    private var square: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text(isPaired ? "\(waiting)" : "–")
                    .font(.largeTitle.bold())
                    .widgetAccentable()
                Spacer()
                Image(systemName: "key").foregroundStyle(.secondary)
            }
            .accessibilityHidden(true)
            Spacer(minLength: 0)
            details.font(.footnote)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// The words, the end of the nearest request, and always how old this is.
    private var details: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(words).font(.headline).minimumScaleFactor(0.7)
            if waiting > 0, let end = entry.nextExpiryAt {
                Text("\(waiting == 1 ? "Ends" : "First ends") \(end, style: .time)")
            }
            if let asOf = entry.asOf {
                Text("As of \(asOf, style: .time)").foregroundStyle(.secondary)
            } else {
                Text("Open the app to pair").foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
