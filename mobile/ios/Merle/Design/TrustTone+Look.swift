import SwiftUI

extension TrustTone {
    var color: Color {
        switch self {
        case .good: .ok
        case .unchecked: .mute
        case .failed: .failed
        }
    }

    @MainActor var icon: Icon {
        switch self {
        case .good: Icon(.badgeCheck)
        case .unchecked: Icon(.triangleAlert)
        case .failed: Icon(.shieldAlert)
        }
    }
}
