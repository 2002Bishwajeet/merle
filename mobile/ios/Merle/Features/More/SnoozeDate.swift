import SwiftUI

/// A day and time of one's own, which hasn't come yet.
struct SnoozeDate: View {
    let choose: (Date) -> Void
    @State private var date = Calendar.current.nextDate(after: .now, matching: DateComponents(hour: 8), matchingPolicy: .nextTime) ?? .now

    var body: some View {
        DatePicker("Snooze until…", selection: $date, in: Date.now.addingTimeInterval(60)..., displayedComponents: [.date, .hourAndMinute])
            .datePickerStyle(.graphical)
            .labelsHidden()
        MainButton("Snooze") { choose(date) }.padding(.top, 16)
    }
}
