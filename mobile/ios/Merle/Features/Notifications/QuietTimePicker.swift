import SwiftUI

/// Picks one end of the quiet hours.
struct QuietTimePicker: View {
    let title: LocalizedStringKey
    let minutes: UInt16
    let pick: (UInt16) -> Void

    var body: some View {
        DatePicker(title, selection: Binding { QuietTime(minutes: minutes).date } set: { pick(QuietTime(date: $0).minutes) }, displayedComponents: .hourAndMinute)
            .environment(\.timeZone, .gmt)
            .tint(.cta)
            .frame(minHeight: 48)
    }
}
