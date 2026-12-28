import AudioToolbox
import SwiftUI
import UniformTypeIdentifiers

// MARK: view

struct BrowserView: View {
    @Environment(Project.self) private var project
    @Bindable private var model = BrowserModel.shared
    @FocusState private var listFocused: Bool
    @FocusState private var searchFocused: Bool

    var body: some View {
        let lines = model.lines
        VStack(spacing: 0) {
            search
            ScrollViewReader { proxy in
                ScrollView(.vertical) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(lines) { line in row(line).id(line.id) }
                    }
                    .padding(.vertical, 4)
                }
                .focusable()
                .focused($listFocused)
                .focusEffectDisabled()
                .onKeyPress(.upArrow) { step(-1, proxy) }
                .onKeyPress(.downArrow) { step(1, proxy) }
                .onKeyPress(.leftArrow) { model.openSelected(false); reveal(proxy); return .handled }
                .onKeyPress(.rightArrow) { model.openSelected(true); reveal(proxy); return .handled }
                .onKeyPress(.return) {
                    if let l = lines.first(where: { $0.id == model.selection }) { activate(l) }
                    return .handled
                }
            }
        }
        .background(Theme.panel)
        .onAppear { model.load() }
        .onChange(of: model.focusSearchTrigger) { _, _ in
            searchFocused = true
        }
    }

    private var search: some View {
        HStack(spacing: 5) {
            Image(systemName: "magnifyingglass").font(.ui(.small)).foregroundStyle(Theme.dim)
            TextField("Search", text: $model.query)
                .textFieldStyle(.plain).font(.ui(.body))
                .focused($searchFocused)
                .onSubmit {
                    // Return in the search field selects the first match and moves to the list.
                    model.selection = model.firstItem?.id
                    listFocused = true
                }
                .onExitCommand { model.query = "" }
            if !model.query.isEmpty {
                Button { model.query = "" } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.plain).foregroundStyle(Theme.dim)
                    .help("Clear the search (Esc)")
            }
        }
        .padding(.horizontal, 7)
        .frame(height: 24)
        .background(RoundedRectangle(cornerRadius: Theme.radius).fill(Theme.well))
        .padding(8)
    }

    private func step(_ delta: Int, _ proxy: ScrollViewProxy) -> KeyPress.Result {
        model.move(delta)
        reveal(proxy)
        return .handled
    }

    private func reveal(_ proxy: ScrollViewProxy) {
        if let id = model.selection { proxy.scrollTo(id) }
    }

    @ViewBuilder
    private func row(_ l: BrowserLine) -> some View {
        let selected = model.selection == l.id
        let base = HStack(spacing: 5) {
            if l.isContainer {
                Image(systemName: "chevron.right").font(.ui(.micro, .bold))
                    .rotationEffect(.degrees(l.open ? 90 : 0))
                    .foregroundStyle(selected ? Theme.text : Theme.dim)
                    .frame(width: 10)
            } else {
                Color.clear.frame(width: 10)
            }
            if let icon = icon(l) {
                Image(systemName: icon).font(.ui(.small)).frame(width: 15)
                    .foregroundStyle(iconColor(l, selected))
            }
            title(l, selected)
            Spacer(minLength: 4)
            if !l.detail.isEmpty {
                Text(l.detail).font(.ui(.small).monospacedDigit()).lineLimit(1)
                    .foregroundStyle(selected ? Theme.text : Theme.dim)
            }
            if case .section(.samples) = l.kind {
                Button { chooseFolder() } label: { Image(systemName: "folder") }
                    .buttonStyle(IconButtonStyle())
                    .help(model.folder.isEmpty ? "Choose a folder of samples" : "Samples from \(model.folder). Click to choose another folder.")
            }
        }
        .padding(.leading, 6 + CGFloat(l.depth) * 12)
        .padding(.trailing, 8)
        .frame(maxWidth: .infinity, minHeight: isSection(l) ? 26 : 22, alignment: .leading)
        .background(selected ? Theme.raised : .clear)
        .overlay(alignment: .leading) {
            if selected && listFocused { Rectangle().fill(Theme.accent).frame(width: 2) }
        }
        .padding(.top, isSection(l) && l.id != "sec:instruments" ? 6 : 0)
        .hoverHighlight()
        .contentShape(Rectangle())
        .help(help(l))

        switch l.kind {
        case .section, .group, .folder:
            base.onTapGesture { select(l); model.toggle(l.id) }
        case .chooseFolder:
            base.onTapGesture { select(l); chooseFolder() }
        case .device(let spec):
            item(base, l).draggable(DeviceDrag(spec)) { dragPreview(l) }
                .contextMenu { Button("Add to Selected Track") { activate(l) } }
        case .plugin(let p):
            item(base, l).draggable(DeviceDrag(p)) { dragPreview(l) }
                .contextMenu { Button("Add to Selected Track") { activate(l) } }
        case .sample(let url):
            item(base, l).draggable(url) { dragPreview(l) }
                .contextMenu {
                    Button("Add to Selected Track") { activate(l) }
                    Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                }
        }
    }

    private func item(_ v: some View, _ l: BrowserLine) -> some View {
        v.onTapGesture(count: 2) { select(l); activate(l) }
            .onTapGesture { select(l) }
    }

    private func select(_ l: BrowserLine) {
        model.selection = l.id
        listFocused = true
    }

    private func isDevice(_ l: BrowserLine) -> Bool {
        if case .device = l.kind { return true }
        return false
    }

    private func isSection(_ l: BrowserLine) -> Bool {
        if case .section = l.kind { return true }
        return false
    }

    @ViewBuilder
    private func title(_ l: BrowserLine, _ selected: Bool) -> some View {
        if isSection(l) {
            Text(l.title.uppercased()).font(.ui(.small, .semibold)).kerning(0.6)
                .foregroundStyle(selected ? Theme.text : Theme.dim).lineLimit(1)
        } else {
            // A device name keeps its start; a file name keeps both ends (its extension).
            Text(l.title).font(.ui(.body, l.depth == 1 && l.isContainer ? .medium : .regular))
                .foregroundStyle(Theme.text).lineLimit(1).truncationMode(isDevice(l) ? .tail : .middle)
                .help(l.title)
        }
    }

    private func icon(_ l: BrowserLine) -> String? {
        switch l.kind {
        case .section(let s): s.icon
        case .group: nil
        case .device(let d): d.isInstrument ? "pianokeys" : d.isMidi ? "music.note.list" : "slider.horizontal.3"
        case .plugin(let p): p.isInstrument ? "pianokeys" : "slider.horizontal.3"
        case .folder: l.open ? "folder.fill" : "folder"
        case .sample: "waveform"
        case .chooseFolder: "folder.badge.plus"
        }
    }

    private func iconColor(_ l: BrowserLine, _ selected: Bool) -> Color {
        switch l.kind {
        case .section, .folder: selected ? Theme.text : Theme.dim
        case .device: Theme.accent
        default: selected ? Theme.text : Theme.dim
        }
    }

    private func help(_ l: BrowserLine) -> String {
        switch l.kind {
        case .device, .plugin: "Double-click to add to the selected track, or drag it onto a track"
        case .sample(let u): "\(u.path)\nDouble-click to add to the selected audio track, or drag it to a slot or the arrangement"
        case .folder(let p): p
        default: ""
        }
    }

    private func dragPreview(_ l: BrowserLine) -> some View {
        HStack(spacing: 5) {
            if let icon = icon(l) { Image(systemName: icon) }
            Text(l.title)
        }
        .font(.ui(.body)).foregroundStyle(Theme.text)
        .padding(.horizontal, 8).padding(.vertical, 4)
        .background(RoundedRectangle(cornerRadius: Theme.radius).fill(Theme.raised))
    }

    // MARK: actions

    private func activate(_ l: BrowserLine) {
        switch l.kind {
        case .section, .group, .folder: model.toggle(l.id)
        case .chooseFolder: chooseFolder()
        case .device(let spec): add(DeviceDrag(spec))
        case .plugin(let p): add(DeviceDrag(p))
        case .sample(let url): addSample(url)
        }
    }

    /// The selected track, or a new MIDI track for an instrument when the selected track
    /// cannot hold one.
    private func add(_ d: DeviceDrag) {
        var t = project.selectedTrack
        if d.instrument, t?.holdsInstrument != true { t = project.addTrack(withDrumSynth: false) }
        guard let t else { project.lastError = "Select a track first"; return }
        if project.addDevice(d, to: t) { project.detail = .devices; DetailPrefs.unfold() }
    }

    private func chooseFolder() {
        let p = NSOpenPanel()
        p.canChooseDirectories = true
        p.canChooseFiles = false
        guard p.runModal() == .OK, let url = p.url else { return }
        model.setFolder(url.path)
    }

    /// Loads into the first empty slot of the selected audio track, or of a new audio track.
    private func addSample(_ url: URL) {
        var t = project.selectedTrack
        if t?.isAudio != true { t = project.addTrack(kind: .audio) }
        guard let t else { return }
        guard let scene = (0..<project.sceneCount).first(where: { t.clips[$0] == nil }) else {
            project.lastError = "\(t.name) has no empty slot"
            return
        }
        project.loadSample(url, into: t, scene: scene)
    }
}

// MARK: drag and drop of devices

extension UTType {
    static let seqbeatDevice = UTType(exportedAs: "com.fabriziosalmi.seqbeat.device")
}

/// A device dragged from the browser: a SeqBeat device by kind, or an Audio Unit by its
/// component description.
struct DeviceDrag: Codable, Transferable {
    var builtin: UInt32?
    var instrument: Bool
    /// A MIDI effect: it goes before a MIDI track's instrument.
    var midi = false
    var name: String
    var manufacturer: String
    var type: UInt32 = 0
    var subtype: UInt32 = 0
    var maker: UInt32 = 0

    init(_ spec: DeviceSpec) {
        builtin = spec.id
        instrument = spec.isInstrument
        midi = spec.isMidi
        name = spec.name
        manufacturer = "SeqBeat"
    }

    init(_ p: PluginInfo) {
        instrument = p.isInstrument
        name = p.name
        manufacturer = p.manufacturer
        type = p.desc.componentType
        subtype = p.desc.componentSubType
        maker = p.desc.componentManufacturer
    }

    var plugin: PluginInfo? {
        guard builtin == nil else { return nil }
        let desc = AudioComponentDescription(componentType: type, componentSubType: subtype, componentManufacturer: maker,
                                             componentFlags: 0, componentFlagsMask: 0)
        return PluginInfo(id: "\(type)-\(subtype)-\(maker)", name: name, manufacturer: manufacturer, desc: desc)
    }

    static var transferRepresentation: some TransferRepresentation {
        CodableRepresentation(contentType: .seqbeatDevice)
    }
}

/// Accepts a device dragged from the browser onto `track`, with a white outline while
/// one is over it.
struct DeviceDrop: ViewModifier {
    @Environment(Project.self) private var project
    let track: TrackModel?
    @State private var over = false

    func body(content: Content) -> some View {
        content
            .overlay { if over { Rectangle().stroke(Color.white, lineWidth: 1).allowsHitTesting(false) } }
            .dropDestination(for: DeviceDrag.self) { items, _ in
                guard let d = items.first, let t = track else { return false }
                project.selectedTrackID = t.id
                guard project.addDevice(d, to: t) else { return false }
                project.detail = .devices
                DetailPrefs.unfold()
                return true
            } isTargeted: { over = $0 && track != nil }
    }
}

extension View {
    func deviceDrop(_ track: TrackModel?) -> some View { modifier(DeviceDrop(track: track)) }
}
