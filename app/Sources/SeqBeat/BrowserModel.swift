import AudioToolbox
import SwiftUI
import UniformTypeIdentifiers

/// Settings of the browser sidebar, kept between launches.
enum BrowserPrefs {
    static let shown = "browserShown"
    static let width = "browserWidth"
    /// Sections and plug-in makers the user closed, one key per line.
    static let closed = "browserClosed"
    static let folder = "sampleFolder"
    static let defaultWidth = 260.0
    static let widths = 180.0...400.0
    /// Apple ships some 30 Audio Units: their group starts closed.
    static let defaultClosed = "group:Apple"
}

enum BrowserSection: String, CaseIterable {
    case instruments, midiEffects, effects, plugins, samples

    var title: String {
        switch self {
        case .instruments: "Instruments"
        case .midiEffects: "MIDI Effects"
        case .effects: "Audio Effects"
        case .plugins: "Plug-ins"
        case .samples: "Samples"
        }
    }

    var icon: String {
        switch self {
        case .instruments: "pianokeys"
        case .midiEffects: "music.note.list"
        case .effects: "slider.horizontal.3"
        case .plugins: "puzzlepiece.extension"
        case .samples: "waveform"
        }
    }
}

/// One row of the browser. The browser is a flat list of rows, so the arrow keys walk it
/// in the order it is drawn.
struct BrowserLine: Identifiable {
    enum Kind {
        case section(BrowserSection)
        case group(String)
        case device(DeviceSpec)
        case plugin(PluginInfo)
        case folder(String)
        case sample(URL)
        case chooseFolder
    }

    let id: String
    let kind: Kind
    let depth: Int
    let title: String
    var detail = ""
    /// The row this one sits under: the left arrow goes there.
    var parent: String?
    var open = false

    var isContainer: Bool {
        switch kind {
        case .section, .group, .folder: true
        default: false
        }
    }
}

/// Audio files under a folder, at most `cap`, by folder.
struct SampleTree {
    static let cap = 2000
    var root = ""
    /// Folder path to its subfolders that hold audio, by name.
    var dirs: [String: [String]] = [:]
    /// Folder path to its audio files, by name.
    var files: [String: [URL]] = [:]
    /// Audio files under each folder, its subfolders included.
    var counts: [String: Int] = [:]
    var all: [URL] = []
    var capped = false

    @MainActor
    static func scan(_ folder: String) -> SampleTree {
        var t = SampleTree()
        guard !folder.isEmpty else { return t }
        let root = URL(fileURLWithPath: folder).standardizedFileURL
        t.root = root.path
        guard let e = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil,
                                                     options: [.skipsHiddenFiles, .skipsPackageDescendants]) else { return t }
        var dirs: [String: Set<String>] = [:]
        for case let raw as URL in e where SampleLoader.isAudio(raw) {
            if t.all.count >= cap { t.capped = true; break }
            let u = raw.standardizedFileURL
            let path = u.path
            guard path.hasPrefix(t.root + "/") else { continue }
            var cur = t.root
            for comp in path.dropFirst(t.root.count + 1).split(separator: "/").dropLast() {
                let next = cur + "/" + comp
                dirs[cur, default: []].insert(next)
                t.counts[cur, default: 0] += 1
                cur = next
            }
            t.counts[cur, default: 0] += 1
            t.files[cur, default: []].append(u)
            t.all.append(u)
        }
        let byName = { (a: String, b: String) in a.localizedStandardCompare(b) == .orderedAscending }
        t.dirs = dirs.mapValues { $0.sorted { byName(($0 as NSString).lastPathComponent, ($1 as NSString).lastPathComponent) } }
        t.files = t.files.mapValues { $0.sorted { byName($0.lastPathComponent, $1.lastPathComponent) } }
        t.all.sort { byName($0.lastPathComponent, $1.lastPathComponent) }
        return t
    }
}

/// What the browser shows and which row is selected. One for the app, so closing and
/// reopening the sidebar keeps the search, the selection and the scanned lists.
@MainActor
@Observable
final class BrowserModel {
    static let shared = BrowserModel()

    var query = ""
    var selection: String?
    var focusSearchTrigger = 0
    private(set) var closed: Set<String>
    private(set) var plugins: [PluginInfo] = []
    private(set) var samples = SampleTree()
    var openFolders: Set<String> = []
    private(set) var folder: String
    private var loaded = false

    private init() {
        let d = UserDefaults.standard
        closed = Set((d.string(forKey: BrowserPrefs.closed) ?? BrowserPrefs.defaultClosed)
            .split(separator: "\n").map(String.init))
        folder = d.string(forKey: BrowserPrefs.folder) ?? ""
    }

    /// Scans the Audio Units and the sample folder, once.
    func load() {
        guard !loaded else { return }
        loaded = true
        let p = PluginCatalog.scan()
        plugins = (p.instruments + p.effects).sorted {
            ($0.manufacturer.localizedLowercase, $0.name.localizedLowercase) < ($1.manufacturer.localizedLowercase, $1.name.localizedLowercase)
        }
        samples = SampleTree.scan(folder)
    }

    func setFolder(_ path: String) {
        folder = path
        UserDefaults.standard.set(path, forKey: BrowserPrefs.folder)
        openFolders = []
        samples = SampleTree.scan(path)
    }

    /// A search shows every match: sections and makers open while it is on.
    func isOpen(_ id: String) -> Bool {
        if id.hasPrefix("dir:") { return openFolders.contains(id) }
        return !query.isEmpty || !closed.contains(id)
    }

    func setOpen(_ id: String, _ open: Bool) {
        if id.hasPrefix("dir:") {
            if open { openFolders.insert(id) } else { openFolders.remove(id) }
            return
        }
        guard query.isEmpty, open == closed.contains(id) else { return }
        if open { closed.remove(id) } else { closed.insert(id) }
        UserDefaults.standard.set(closed.sorted().joined(separator: "\n"), forKey: BrowserPrefs.closed)
    }

    func toggle(_ id: String) { setOpen(id, !isOpen(id)) }

    var lines: [BrowserLine] {
        let q = query
        func match(_ s: String...) -> Bool { q.isEmpty || s.contains { $0.localizedCaseInsensitiveContains(q) } }
        var out: [BrowserLine] = []

        func section(_ s: BrowserSection, count: Int, detail: String? = nil, _ body: () -> [BrowserLine]) {
            guard q.isEmpty || count > 0 else { return }
            let id = "sec:\(s.rawValue)"
            let open = isOpen(id)
            out.append(BrowserLine(id: id, kind: .section(s), depth: 0, title: s.title, detail: detail ?? "\(count)", open: open))
            if open { out += body() }
        }

        let catalog = Engine.shared.catalog
        let instruments = catalog.filter { $0.isInstrument && match($0.name) }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        section(.instruments, count: instruments.count) {
            instruments.map { BrowserLine(id: "dev:\($0.id)", kind: .device($0), depth: 1, title: $0.name, parent: "sec:instruments") }
        }

        let midiFx = catalog.filter { $0.isMidi && match($0.name) }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        section(.midiEffects, count: midiFx.count) {
            midiFx.map { BrowserLine(id: "dev:\($0.id)", kind: .device($0), depth: 1, title: $0.name, parent: "sec:midiEffects") }
        }

        let fxSpecs = catalog.filter { !$0.isInstrument && !$0.isMidi && match($0.name) }
        section(.effects, count: fxSpecs.count) {
            let categories: [(String, [String])] = [
                ("EQ & Filters", ["EQ Eight", "EQ Three", "Auto Filter", "Filter"]),
                ("Dynamics", ["Compressor", "Multiband Dynamics", "Limiter"]),
                ("Drive & Color", ["Drum Buss", "Saturator", "Drive", "Crusher"]),
                ("Time & Space", ["Delay", "Reverb"]),
                ("Utilities", ["Utility"]),
            ]
            var rows: [BrowserLine] = []
            var used = Set<UInt32>()
            for (title, names) in categories {
                let list = names.compactMap { n in fxSpecs.first { $0.name == n } }
                for d in list { used.insert(d.id) }
                guard !list.isEmpty else { continue }
                let id = "group:fx:\(title)"
                let open = isOpen(id)
                rows.append(BrowserLine(id: id, kind: .group(title), depth: 1, title: title, detail: "\(list.count)", parent: "sec:effects", open: open))
                if open {
                    rows += list.map { BrowserLine(id: "dev:\($0.id)", kind: .device($0), depth: 2, title: $0.name, parent: id) }
                }
            }
            let other = fxSpecs.filter { !used.contains($0.id) }
                .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
            if !other.isEmpty {
                let id = "group:fx:Other"
                let open = isOpen(id)
                rows.append(BrowserLine(id: id, kind: .group("Other"), depth: 1, title: "Other", detail: "\(other.count)", parent: "sec:effects", open: open))
                if open {
                    rows += other.map { BrowserLine(id: "dev:\($0.id)", kind: .device($0), depth: 2, title: $0.name, parent: id) }
                }
            }
            return rows
        }

        let ps = plugins.filter { match($0.name, $0.manufacturer) }
        section(.plugins, count: ps.count) {
            var rows: [BrowserLine] = []
            var makers: [String] = []
            var byMaker: [String: [PluginInfo]] = [:]
            for p in ps {
                if byMaker[p.manufacturer] == nil { makers.append(p.manufacturer) }
                byMaker[p.manufacturer, default: []].append(p)
            }
            for m in makers {
                let id = "group:\(m)", list = byMaker[m] ?? []
                let open = isOpen(id)
                rows.append(BrowserLine(id: id, kind: .group(m), depth: 1, title: m, detail: "\(list.count)", parent: "sec:plugins", open: open))
                if open {
                    rows += list.map { BrowserLine(id: "plug:\($0.id)", kind: .plugin($0), depth: 2, title: $0.name, parent: id) }
                }
            }
            return rows
        }

        let t = samples
        let expanded = openFolders
        let total = t.capped ? "\(t.all.count)+" : "\(t.all.count)"
        if q.isEmpty {
            section(.samples, count: t.all.count, detail: folder.isEmpty ? "" : total) {
                if folder.isEmpty {
                    return [BrowserLine(id: "choose", kind: .chooseFolder, depth: 1, title: "Choose a folder...", parent: "sec:samples")]
                }
                var rows: [BrowserLine] = []
                func walk(_ dir: String, _ depth: Int, _ parent: String) {
                    for sub in t.dirs[dir] ?? [] {
                        let id = "dir:\(sub)"
                        let open = expanded.contains(id)
                        rows.append(BrowserLine(id: id, kind: .folder(sub), depth: depth, title: (sub as NSString).lastPathComponent,
                                                detail: "\(t.counts[sub] ?? 0)", parent: parent, open: open))
                        if open { walk(sub, depth + 1, id) }
                    }
                    for u in t.files[dir] ?? [] {
                        rows.append(BrowserLine(id: "file:\(u.path)", kind: .sample(u), depth: depth, title: u.lastPathComponent, parent: parent))
                    }
                }
                walk(t.root, 1, "sec:samples")
                return rows
            }
        } else {
            let hits = t.all.filter { match($0.lastPathComponent) }
            section(.samples, count: hits.count) {
                hits.map {
                    BrowserLine(id: "file:\($0.path)", kind: .sample($0), depth: 1, title: $0.lastPathComponent,
                                detail: $0.deletingLastPathComponent().lastPathComponent, parent: "sec:samples")
                }
            }
        }
        return out
    }

    /// Moves the selection by `delta` rows, within the list.
    func move(_ delta: Int) {
        let ls = lines
        guard !ls.isEmpty else { return }
        if let i = ls.firstIndex(where: { $0.id == selection }) {
            selection = ls[min(max(i + delta, 0), ls.count - 1)].id
        } else {
            selection = (delta > 0 ? ls.first : ls.last)?.id
        }
    }

    /// Right arrow: opens the selected section or folder. Left arrow: closes it, or goes to
    /// the row it sits under.
    func openSelected(_ open: Bool) {
        guard let line = lines.first(where: { $0.id == selection }) else { return }
        if line.isContainer, line.open != open {
            setOpen(line.id, open)
        } else if !open, let p = line.parent {
            selection = p
        } else if open, line.isContainer {
            move(1)
        }
    }

    /// The first row a search would add, for Return in the search field.
    var firstItem: BrowserLine? { lines.first { !$0.isContainer } }
}
