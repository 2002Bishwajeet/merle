import SwiftUI

struct Avatar: View {
    let person: Person
    /// Of an account, the photo chosen for it.
    let photo: UIImage?
    private let font: Font
    @ScaledMetric private var size: CGFloat

    init(_ person: Person, photo: UIImage? = nil, size: CGFloat = 40) {
        self.person = person
        self.photo = photo
        font = size > 40 ? .title : .subheadline
        _size = ScaledMetric(wrappedValue: size, relativeTo: .body)
    }

    var body: some View {
        let colors = Color.avatars[Int(person.tint) % Color.avatars.count]
        Text(person.initial)
            .font(font.weight(.semibold))
            .foregroundStyle(colors.ink)
            .frame(width: size, height: size)
            .background(colors.paper, in: .circle)
            .overlay { if let photo { Image(uiImage: photo).resizable().scaledToFill().clipShape(.circle) } }
            .accessibilityHidden(true)
    }
}
