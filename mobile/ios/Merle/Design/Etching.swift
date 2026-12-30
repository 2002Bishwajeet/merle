import SwiftUI

/// One of Meryon's etchings (crates/app/assets/quiet), printed in the accent: the file is a mask, bright where
/// the ink is.
struct Etching: View {
    let name: String

    var body: some View {
        if let mask = UIImage(named: "\(name).webp") {
            Color.cta
                .aspectRatio(mask.size, contentMode: .fit)
                .mask { Image(uiImage: mask).resizable().luminanceToAlpha() }
                .accessibilityHidden(true)
        }
    }
}
