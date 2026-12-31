import SwiftUI

/// A day and time of one's own, which hasn't come yet.
struct SnoozeDate: View {
    let action: LocalizedStringKey
    let choose: (Date) -> Void
    @State private var date = Calendar.current.nextDate(after: .now, matching: DateComponents(hour: 8), matchingPolicy: .nextTime) ?? .now

    var body: some View {
        DatePicker("Date and time", selection: $date, in: Date.now.addingTimeInterval(60)..., displayedComponents: [.date, .hourAndMinute])
            .datePickerStyle(.graphical)
            .labelsHidden()
        MainButton(action) { choose(date) }.padding(.top, 16)
    }
}
