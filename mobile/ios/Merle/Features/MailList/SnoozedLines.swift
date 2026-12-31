import SwiftUI

/// What is snoozed, under the time it comes back at.
struct SnoozedLines: View {
    let list: MailList
    let open: (Chosen) -> Void

    var body: some View {
        if list.snoozedCount == 0 { QuietView.snoozed.plainRow() }
        ForEach(lines) { line in
            // One container a line: a bare `switch` has List build every line to count its rows.
            VStack(spacing: 0) {
                switch line {
                case .time(let until): DayHeading(title: until.timeHeading)
                case .thread(let snoozed): SnoozedRow(snoozed: snoozed, list: list) { open(snoozed.chosen) }
                }
            }
            .plainRow()
        }
    }

    /// The soonest due come first.
    private var lines: [Line] {
        var lines: [Line] = []
        var heading: String?
        for snoozed in list.snoozed {
            let time = snoozed.until.timeHeading
            if time != heading { lines.append(.time(snoozed.until)) }
            heading = time
            lines.append(.thread(snoozed))
        }
        return lines
    }

    private enum Line: Identifiable {
        case time(Date)
        case thread(SnoozedThread)

        var id: AnyHashable {
            switch self {
            case .time(let until): until
            case .thread(let snoozed): snoozed.chosen
            }
        }
    }
}

extension SnoozedThread {
    var chosen: Chosen { Chosen(folder: folder, thread: row.id) }
}
