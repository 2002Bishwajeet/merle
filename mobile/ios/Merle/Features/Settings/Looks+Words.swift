extension Appearance {
    var title: String {
        switch self {
        case .system: String(localized: "System")
        case .light: String(localized: "Light")
        case .dark: String(localized: "Dark")
        case .dusk: String(localized: "Dusk")
        }
    }
}

extension Accent {
    var title: String {
        switch self {
        case .blue: String(localized: "Blue")
        case .green: String(localized: "Green")
        case .orange: String(localized: "Orange")
        }
    }
}

extension RowAction {
    var title: String {
        switch self {
        case .archive: String(localized: "Archive")
        case .delete: String(localized: "Delete")
        case .snooze: String(localized: "Snooze")
        case .move: String(localized: "Move")
        case .read: String(localized: "Read or unread")
        case .star: String(localized: "Star")
        case .nothing: String(localized: "Nothing")
        }
    }
}
