import SwiftUI

/// The meeting an email invites to, with the answers to it.
struct InvitationView: View {
    let invitation: Invitation
    let message: OpenedMessage
    let reader: Reader
    let session: Session
    @State private var isAnswering = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(invitation.title).font(.headline).accessibilityAddTraits(.isHeader)
            if let when = invitation.when() {
                InvitationLine(icon: .calendar) {
                    Text(when).strikethrough(invitation.cancelled)
                    if let repeats = invitation.repeats { Text(repeats).foregroundStyle(Color.mute) }
                }
            }
            if let place = invitation.place { InvitationLine(icon: .mapPin) { Text(place) } }
            if let people = invitation.people { InvitationLine(icon: .users) { Text(people) } }
            ForEach(invitation.notes, id: \.self) { note in InvitationLine(icon: .triangleAlert) { Text(note) } }
            if let answers = invitation.answers {
                AdaptiveStack {
                    ForEach(InvitationAnswer.offered, id: \.self) { answer in
                        AnswerButton(answer: answer, isGiven: answer == invitation.answer) { give(answer) }
                    }
                }
                .disabled(isAnswering)
                .padding(.top, 4)
                Text(answers).font(.subheadline).foregroundStyle(Color.mute)
            }
            if let calendar { openInCalendar(calendar) }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.field, in: .rect(cornerRadius: 12))
    }

    private var calendar: Files.Place? { invitation.calendar.map { Files.Place(message: message.id, file: $0) } }

    @ViewBuilder private func openInCalendar(_ place: Files.Place) -> some View {
        Button { Task { await reader.files.get(place, named: "Invitation.ics", to: .open) } } label: {
            Text("Open in calendar").font(.subheadline.bold()).foregroundStyle(Color.cta).frame(minHeight: 44).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .padding(.vertical, -8)
        if let failure = reader.files.failure, failure.place == place { FailureLine(words: failure.words) }
    }

    /// It is given even when the reader closes meanwhile.
    private func give(_ answer: InvitationAnswer) {
        isAnswering = true
        Task {
            await session.answer(message.id, answer)
            await reader.readAgain(message)
            isAnswering = false
        }
    }
}
