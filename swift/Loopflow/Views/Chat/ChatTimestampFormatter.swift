import Foundation

enum ChatTimestampFormatter {
    private static let fractional = Date.ISO8601FormatStyle(includingFractionalSeconds: true)
    private static let whole = Date.ISO8601FormatStyle()

    static func recordedDate(_ timestamp: String) -> Date? {
        timestamp.wholeMatch(of: fractional)?.output ?? timestamp.wholeMatch(of: whole)?.output
    }

    static func label(for date: Date, now: Date = .now, calendar: Calendar = .current,
                      locale: Locale = .current) -> String {
        if calendar.isDate(date, inSameDayAs: now) {
            let time = calendar.dateComponents([.hour, .minute], from: date)
            return String(format: "%02d:%02d", time.hour ?? 0, time.minute ?? 0)
        }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: now),
           calendar.isDate(date, inSameDayAs: yesterday) {
            return String(localized: "Yesterday", locale: locale)
        }
        let format: Date.FormatString = calendar.isDate(date, equalTo: now, toGranularity: .year)
            ? "\(month: .abbreviated) \(day: .defaultDigits)"
            : "\(year: .padded(4))-\(month: .twoDigits)-\(day: .twoDigits)"
        return date.formatted(.verbatim(format, locale: locale, timeZone: calendar.timeZone, calendar: calendar))
    }
}
