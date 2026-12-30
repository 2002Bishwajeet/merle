import SwiftUI

/// The times a message can go out at by itself.
struct SendLaterView: View {
    let choose: (Date) -> Void
    @State private var times: [SnoozeTime] = []
    @State private var picksDate = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        BottomSheet(title: "Send later", detents: picksDate ? [.large] : [.medium, .large]) {
            if picksDate {
                SnoozeDate(action: "Send later", choose: finish)
            } else {
                SnoozeTimes(times: times, choose: finish) { picksDate = true }
            }
            Text("Merle has to be open on this iPhone to send it.")
                .font(.subheadline)
                .foregroundStyle(Color.mute)
                .padding(.top, 12)
        }
        .presentationBackground(Color.sheet)
        .onChange(of: picksDate) { AccessibilityNotification.ScreenChanged().post() }
        .task { times = await SnoozeTime.toCome() }
    }

    private func finish(_ time: Date) {
        choose(time)
        dismiss()
    }
}
