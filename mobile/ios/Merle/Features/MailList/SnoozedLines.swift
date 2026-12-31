import SwiftUI

/// What is snoozed, under the time it comes back at.
struct SnoozedLines: View {
    let list: MailList
    let open: (Chosen) -> Void

    var body: some View {
        if list.snoozed.isEmpty { QuietView.snoozed.plainRow() }
        // The soonest due come first.
        ForEach(list.snoozed.enumerated(), id: \.element.chosen) { place, snoozed in
            if place == 0 || list.snoozed[place - 1].until.timeHeading != snoozed.until.timeHeading {
                DayHeading(title: snoozed.until.timeHeading).plainRow()
            }
            SnoozedRow(snoozed: snoozed, list: list) { open(snoozed.chosen) }.plainRow()
        }
    }
}

extension SnoozedThread {
    var chosen: Chosen { Chosen(folder: folder, thread: row.id) }
}
