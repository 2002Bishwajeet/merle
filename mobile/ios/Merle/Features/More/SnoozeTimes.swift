import SwiftUI

/// The times a conversation can come back at, and the way to any other.
struct SnoozeTimes: View {
    let times: [SnoozeTime]
    let choose: (Date) -> Void
    let pickDate: () -> Void

    var body: some View {
        ForEach(times, id: \.at) { time in
            Button { choose(time.at) } label: {
                AdaptiveStack(alignment: .firstTextBaseline) {
                    Text(time.label).frame(maxWidth: .infinity, alignment: .leading)
                    Text(time.at.soon).font(.subheadline.monospacedDigit()).foregroundStyle(Color.mute)
                }
                .padding(.vertical, 10)
                .frame(minHeight: 56)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            Color.line.frame(height: 1)
        }
        Button(action: pickDate) {
            HStack(spacing: 12) {
                Text("Pick a date and time…").frame(maxWidth: .infinity, alignment: .leading)
                Icon(.chevronRight, size: 20).foregroundStyle(Color.mute)
            }
            .multilineTextAlignment(.leading)
            .frame(minHeight: 56)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}
