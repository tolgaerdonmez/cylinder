import SwiftUI
import WidgetKit

/// Placeholder: step 10 builds the widget.
@main
struct PendingWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "pending", provider: Provider()) { _ in
            Text(verbatim: "Not built yet").containerBackground(for: .widget) { Color.clear }
        }
        .supportedFamilies([.systemSmall])
    }
}

struct Entry: TimelineEntry {
    let date: Date
}

struct Provider: TimelineProvider {
    func placeholder(in context: Context) -> Entry { Entry(date: .now) }
    func getSnapshot(in context: Context, completion: @escaping (Entry) -> Void) { completion(Entry(date: .now)) }
    func getTimeline(in context: Context, completion: @escaping (Timeline<Entry>) -> Void) {
        completion(Timeline(entries: [Entry(date: .now)], policy: .never))
    }
}
