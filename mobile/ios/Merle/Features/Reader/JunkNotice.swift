import SwiftUI

/// Says that an email is taken for junk, with the way out of it.
struct JunkNotice: View {
    let notJunk: () -> Void

    var body: some View {
        AdaptiveStack(alignment: .center) {
            HStack(spacing: 12) {
                Icon(.octagonAlert, size: 18)
                Text("This looks like junk").frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(minHeight: 48)
            Button(action: notJunk) {
                Text("Not junk").fontWeight(.semibold).frame(minWidth: 44, minHeight: 48).contentShape(.rect)
            }
            .buttonStyle(.plain)
        }
        .font(.subheadline)
        .padding(.horizontal, 12)
        .background(Color.field, in: .rect(cornerRadius: 10))
    }
}
