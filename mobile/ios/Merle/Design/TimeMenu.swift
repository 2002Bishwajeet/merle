import SwiftUI

/// The usual times something can wait for, in a menu at what was tapped, and the way to any other.
struct TimeMenu<Label: View>: View {
    var note: LocalizedStringKey?
    let choose: (Date) -> Void
    let pickDate: () -> Void
    @ViewBuilder let label: Label
    @Environment(\.snoozeTimes) private var times

    var body: some View {
        Menu {
            Section {
                ForEach(times, id: \.at) { time in
                    Button { choose(time.at) } label: {
                        Text(time.label)
                        Text(time.at.soon)
                    }
                }
            } header: {
                if let note { Text(note) }
            }
            Button("Pick a date and time…", action: pickDate)
        } label: {
            label
        }
        .menuOrder(.fixed)
    }
}

extension EnvironmentValues {
    @Entry var snoozeTimes: [SnoozeTime] = []
}

extension View {
    /// Gives the menus on this page the times to offer.
    func offeringTimes() -> some View { modifier(OfferingTimes()) }
}

private struct OfferingTimes: ViewModifier {
    @State private var times: [SnoozeTime] = []
    @Environment(\.scenePhase) private var scenePhase

    func body(content: Content) -> some View {
        // Some may have passed while the app was away.
        content.environment(\.snoozeTimes, times).task(id: scenePhase) { times = await SnoozeTime.toCome() }
    }
}
