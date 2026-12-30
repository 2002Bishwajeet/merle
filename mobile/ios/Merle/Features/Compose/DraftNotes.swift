import SwiftUI

/// What to know about the message before it is sent, such as a missing key.
struct DraftNotes: View {
    let composer: Composer

    var body: some View {
        ForEach(composer.state.notes, id: \.words) { note in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Icon(note.stops ? .triangleAlert : .lock, size: 16).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 3 }
                Text(note.words).font(.subheadline)
            }
            .foregroundStyle(note.stops ? Color.failed : Color.mute)
            .padding(.top, 12)
            .accessibilityElement(children: .combine)
        }
    }
}
