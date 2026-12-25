import Foundation
import Testing
@testable import Loopflow

struct ChatTimestampFormatterTests {
    @Test(arguments: [
        ("2026-12-08T00:07:02.123Z", "16:07"),
        ("2026-12-07T08:00:00Z", "00:00"),
        ("2026-12-07T07:59:00Z", "Yesterday"),
        ("2026-10-11T17:30:00Z", "Oct 11"),
        ("2025-12-31T23:01:00Z", "2025-12-31"),
        ("invalid", nil),
    ] as [(String, String?)])
    func turnTimestampsUseLocalCalendarIn24HourTime(wire: String, expected: String?) throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try #require(TimeZone(identifier: "America/Los_Angeles"))
        let now = try #require(ChatTimestampFormatter.recordedDate("2026-12-08T01:00:00Z"))
        let label = ChatTimestampFormatter.recordedDate(wire).map {
            ChatTimestampFormatter.label(for: $0, now: now, calendar: calendar, locale: Locale(identifier: "en_US_POSIX"))
        }
        #expect(label == expected)
    }
}
