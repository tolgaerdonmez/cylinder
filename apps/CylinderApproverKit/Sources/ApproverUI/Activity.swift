// Facts about the activity that the lists of both apps show.
import ApprovalProtocol
import ApproverCore
import Foundation

extension ActivityEntry {
    var at: Date {
        switch self {
        case .event(let event): event.at
        case .rollup(let rollup): rollup.from
        }
    }
}

/// The entries of one day.
struct ActivityDay: Identifiable {
    let id: Date
    var entries: [ActivityEntry]

    /// In the order they came, newest first.
    static func of(_ entries: [ActivityEntry]) -> [ActivityDay] {
        entries.reduce(into: []) { days, entry in
            let day = Calendar.current.startOfDay(for: entry.at)
            if days.last?.id == day { days[days.count - 1].entries.append(entry) } else { days.append(ActivityDay(id: day, entries: [entry])) }
        }
    }

    func title(_ now: Date) -> String {
        if Calendar.current.isDate(id, inSameDayAs: now) { return "Today" }
        let isYesterday = Calendar.current.date(byAdding: .day, value: -1, to: now)
            .map { Calendar.current.isDate(id, inSameDayAs: $0) } ?? false
        return isYesterday ? "Yesterday" : Wording.day(id)
    }
}

extension ActivityEventModel {
    var symbol: String {
        if action.hasSuffix(".approved") { return "checkmark" }
        if action.hasSuffix(".denied") { return "xmark" }
        if action.hasSuffix(".failed") || action.hasSuffix(".refused") { return "exclamationmark.triangle" }
        if action.hasSuffix(".pending") || action.hasSuffix(".waiting") { return "questionmark" }
        if action.hasSuffix(".ended") || action.hasSuffix(".expired") { return "stop" }
        if action.hasPrefix("device.") { return "iphone" }
        return "circle.fill"
    }
}

extension ActivityRollupModel {
    var hours: String {
        let style = Date.FormatStyle(locale: Wording.locale).hour().minute()
        return "\(from.formatted(style)) – \(to.formatted(style))"
    }
}
