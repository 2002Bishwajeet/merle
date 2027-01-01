import SwiftUI

/// A step of signing in: its etching, its question and what to answer it with, on a white sheet that runs off the
/// bottom of the screen.
struct SignInCard<Content: View>: View {
    var picture: ImageResource?
    var pictureHeight: CGFloat = 0
    let title: LocalizedStringKey
    var line: String?
    /// How far along this is, of three; `nil` beside the way there.
    var step: Int?
    @ViewBuilder let content: Content

    private let shape = UnevenRoundedRectangle(topLeadingRadius: 16, topTrailingRadius: 16)

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let picture {
                    Color.clear
                        .frame(height: pictureHeight)
                        .overlay { Image(picture).resizable().scaledToFill().accessibilityHidden(true) }
                        .clipped()
                }
                VStack(alignment: .leading, spacing: 0) {
                    Text(title).font(.title.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    if let line { Text(line).font(.subheadline).foregroundStyle(Color.mute).padding(.top, 8) }
                    content
                }
                .padding(EdgeInsets(top: 24, leading: 24, bottom: 48, trailing: 24))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .endsTypingBeside()
        }
        .scrollBounceBehavior(.basedOnSize)
        .scrollDismissesKeyboard(.interactively)
        .background(Color.sheet)
        .clipShape(shape)
        .overlay { shape.strokeBorder(Color.line) }
        .padding(.horizontal, 8)
        .ignoresSafeArea(.container, edges: .bottom)
        .foregroundStyle(Color.ink)
        .background(Color.frame)
        .toolbar {
            if let step {
                ToolbarItem(placement: .topBarTrailing) { StepMark(step: step) }.sharedBackgroundVisibility(.hidden)
            }
        }
        .toolbarTitleDisplayMode(.inline)
    }
}
