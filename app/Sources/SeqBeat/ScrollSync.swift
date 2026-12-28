import AppKit
import SwiftUI

/// Keeps the vertical scroll position of every SwiftUI ScrollView in a group equal.
/// Put it in the background of the scrolled content: it finds the NSScrollView behind
/// the ScrollView and follows the others' clip views, to the point.
struct ScrollSync: NSViewRepresentable {
    let group: String

    func makeNSView(context: Context) -> Probe { Probe(group: group) }
    func updateNSView(_ v: Probe, context: Context) {}

    final class Probe: NSView {
        let group: String
        init(group: String) {
            self.group = group
            super.init(frame: .zero)
        }

        required init?(coder: NSCoder) { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard window != nil, let sv = enclosingScrollView else { return }
            ScrollSyncRegistry.shared.add(sv, group: group)
        }
    }
}

@MainActor
final class ScrollSyncRegistry {
    static let shared = ScrollSyncRegistry()

    private struct Entry {
        weak var view: NSScrollView?
        let group: String
    }

    private var entries: [Entry] = []
    private var syncing = false

    func add(_ sv: NSScrollView, group: String) {
        entries.removeAll { $0.view == nil || $0.view === sv }
        entries.append(Entry(view: sv, group: group))
        sv.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(moved(_:)), name: NSView.boundsDidChangeNotification,
                                               object: sv.contentView)
        // A view that appears later starts where the others are.
        if let other = views(group).first(where: { $0 !== sv }) { follow(sv, other.contentView.bounds.origin.y) }
    }

    /// The live scroll views of a group (for the self test).
    func views(_ group: String) -> [NSScrollView] { entries.filter { $0.group == group }.compactMap(\.view) }

    @objc private func moved(_ n: Notification) {
        guard !syncing, let clip = n.object as? NSClipView,
              let e = entries.first(where: { $0.view?.contentView === clip }) else { return }
        syncing = true
        defer { syncing = false }
        for v in views(e.group) where v.contentView !== clip { follow(v, clip.bounds.origin.y) }
    }

    private func follow(_ v: NSScrollView, _ y: CGFloat) {
        guard v.contentView.bounds.origin.y != y else { return }
        v.contentView.scroll(to: NSPoint(x: v.contentView.bounds.origin.x, y: y))
        v.reflectScrolledClipView(v.contentView)
    }
}
