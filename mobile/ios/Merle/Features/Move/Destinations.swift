import Foundation

/// Where mail can be moved.
struct Destinations {
    let tabs: [InboxTab]
    let folders: [Folder]

    var isEmpty: Bool { tabs.isEmpty && folders.isEmpty }
}
