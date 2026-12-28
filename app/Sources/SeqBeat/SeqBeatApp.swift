import AppKit
import SwiftUI

@main
struct SeqBeatApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @State private var project = Project()
    @State private var status = Status()
    @State private var arrState = ArrViewState()
    @State private var theme = ThemeStore.shared

    init() {
        NSApplication.shared.setActivationPolicy(.regular)
    }

    var body: some Scene {
        WindowGroup("SeqBeat") {
            RootView()
                .environment(project)
                .environment(status)
                .environment(arrState)
                .environment(theme)
                .navigationTitle(project.fileURL?.deletingPathExtension().lastPathComponent ?? "SeqBeat")
                .frame(minWidth: 960, minHeight: 640)
                .preferredColorScheme(.dark)
                .onAppear {
                    status.start()
                    KeyCommands.install(project)
                    MidiMapper.shared.start(project)
                    Document.unattended = ProcessInfo.processInfo.environment["SEQBEAT_SELFTEST"] != nil
                    if project.tracks.isEmpty, !Document.offerRecovery(project) { project.loadDemo() }
                    Document.startAutosave(project)
                    SelfTest.statusRef = status
                    SelfTest.runIfRequested(project)
                }
                .onChange(of: project.isDirty, initial: true) { _, dirty in
                    NSApp.windows.forEach { $0.isDocumentEdited = dirty }
                }
        }
        .commands {
            CommandGroup(replacing: .undoRedo) {
                Button(project.undoTitle) { EditCommands.undo(project) }.keyboardShortcut("z")
                Button(project.redoTitle) { EditCommands.redo(project) }.keyboardShortcut("z", modifiers: [.command, .shift])
            }
            CommandGroup(replacing: .newItem) {
                Button("New Project") { FileCommands.newProject(project) }.keyboardShortcut("n")
                Button("Open...") { FileCommands.open(project) }.keyboardShortcut("o")
                Button("Import Live Set...") { FileCommands.importLiveSet(project) }.keyboardShortcut("i", modifiers: [.command, .shift])
            }
            CommandGroup(replacing: .saveItem) {
                Button("Save") { FileCommands.save(project) }.keyboardShortcut("s")
                Button("Save As...") { FileCommands.save(project, as: true) }.keyboardShortcut("s", modifiers: [.command, .shift])
                Button("Collect & Save...") { FileCommands.collectAndSave(project) }
                Divider()
                Button("Pre-Flight Check...") { StageBundle.showPreflight(project) }
                Button("Export Stage Bundle...") { StageBundle.export(project) }
            }
            CommandMenu("Track") {
                Button("New MIDI Track") { project.addTrack() }.keyboardShortcut("t", modifiers: [.command, .shift])
                Button("New Audio Track") { project.addTrack(kind: .audio) }.keyboardShortcut("t", modifiers: [.command, .option])
                Button("New Return Track") { project.addReturn() }.keyboardShortcut("t", modifiers: [.command, .option, .shift])
                Button("Delete Selected Track") {
                    if let t = project.selectedTrack, t.kind != .master, !project.stageLock {
                        if t.isReturn { project.deleteReturn(t) } else { project.deleteTrack(t) }
                    }
                }
                .disabled(project.stageLock || project.selectedTrack == nil || project.selectedTrack?.kind == .master)
            }
            CommandGroup(after: .toolbar) {
                ViewToggles()
            }
            CommandMenu("Transport") {
                Button("Play") { Engine.shared.play() }
                Button("Stop") { Engine.shared.stop() }
                Button("Stop All Clips") { Engine.shared.stopAll() }
                Button("Back to Arrangement") { Engine.shared.backToArrangement() }
                Button("Panic (All Notes Off)") { Engine.shared.panic() }
                Divider()
                Button("Jump to Scene...") { project.showSceneJump = true }
                    .keyboardShortcut("j", modifiers: [.command])
                Button("MIDI Map Mode") { MidiMapper.shared.toggleMapMode() }
                    .keyboardShortcut("m", modifiers: [.command, .shift])
                Divider()
                Toggle("Stage Lock Mode", isOn: $project.stageLock)
                    .keyboardShortcut("l", modifiers: [.command])
                Button("Stage Overlay") { project.showStageOverlay.toggle() }
                    .keyboardShortcut("p", modifiers: [.command, .shift])
            }
        }
    }
}

struct RootView: View {
    @Environment(Project.self) private var project
    @Environment(ThemeStore.self) private var theme
    @AppStorage(BrowserPrefs.shown) private var browserShown = true
    @AppStorage(BrowserPrefs.width) private var browserWidth = BrowserPrefs.defaultWidth
    @AppStorage(DetailPrefs.folded) private var detailFolded = false
    @State private var dragWidth: Double?

    var body: some View {
        let _ = theme.skin
        let _ = theme.knobStyle
        VStack(spacing: 0) {
            if let err = Engine.shared.startError {
                banner("Audio engine did not start: \(err)", color: .red)
            }
            if let err = project.lastError {
                banner(err, color: Theme.accent) { project.lastError = nil }
            }
            TransportBar()
            Divider()
            if project.showPerfBar {
                PerformanceBar()
                Divider()
            }
            HStack(spacing: 0) {
                if browserShown {
                    BrowserView()
                        .frame(width: dragWidth ?? browserWidth.clamped(to: BrowserPrefs.widths))
                        .overlay(alignment: .trailing) {
                            ResizeHandle(width: browserWidth.clamped(to: BrowserPrefs.widths), live: $dragWidth) { browserWidth = $0 }
                        }
                    Divider()
                }
                // Folded, the panel is held to its tab bar; the split stays, so opening the
                // panel again finds the divider where the user left it.
                VSplitView {
                    mainView.frame(minHeight: 340)
                    DetailPanel().frame(minHeight: detailFolded ? DetailPrefs.foldedHeight : 185,
                                        idealHeight: detailFolded ? DetailPrefs.foldedHeight : 272,
                                        maxHeight: detailFolded ? DetailPrefs.foldedHeight : .infinity)
                }
            }
        }
        .background(Theme.bg)
        .overlay {
            if project.showStageOverlay {
                StageOverlayView()
            }
        }
        .sheet(isPresented: Binding(get: { project.showSceneJump }, set: { project.showSceneJump = $0 })) {
            SceneJumpSheet()
                .environment(project)
        }
    }

    @ViewBuilder private var mainView: some View {
        switch project.mainView {
        case .session: SessionView()
        case .arrangement: ArrangementView()
        }
    }

    private func banner(_ text: String, color: Color, dismiss: (() -> Void)? = nil) -> some View {
        HStack {
            Text(text).font(.ui(.body)).foregroundStyle(.black)
            Spacer()
            if let dismiss { Button("Dismiss", action: dismiss).buttonStyle(.plain).foregroundStyle(.black) }
        }
        .padding(.horizontal, 10).padding(.vertical, 4)
        .background(color)
    }
}

/// Cmd-Z in a text field undoes typing; elsewhere it undoes project changes.
@MainActor
enum EditCommands {
    private static var editingText: Bool { NSApp.keyWindow?.firstResponder is NSText }

    static func undo(_ p: Project) {
        if editingText { NSApp.sendAction(Selector(("undo:")), to: nil, from: nil) } else { p.undo() }
    }

    static func redo(_ p: Project) {
        if editingText { NSApp.sendAction(Selector(("redo:")), to: nil, from: nil) } else { p.redo() }
    }
}

/// Space toggles play/stop and Tab switches Session/Arrangement, unless a text field has focus.
@MainActor
enum KeyCommands {
    private static var monitor: Any?

    static func install(_ project: Project) {
        guard monitor == nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { e in
            if NSApp.keyWindow?.firstResponder is NSText { return e }
            guard e.modifierFlags.intersection([.command, .option, .control]).isEmpty else { return e }
            switch e.keyCode {
            case 49: // space
                MainActor.assumeIsolated {
                    if Engine.shared.state()?.playing != 0 { Engine.shared.stop() } else { Engine.shared.play() }
                }
                return nil
            case 48: // tab
                MainActor.assumeIsolated {
                    project.mainView = project.mainView == .session ? .arrangement : .session
                }
                return nil
            case 51, 117: // delete / forward delete: clear armed MIDI mapping
                var handled = false
                MainActor.assumeIsolated {
                    let midi = MidiMapper.shared
                    if midi.mapMode, let target = midi.armedTarget {
                        midi.clear(target)
                        midi.armedTarget = nil
                        handled = true
                    }
                }
                return handled ? nil : e
            default:
                return e
            }
        }
    }
}

/// The browser's right edge: drag it to set the browser's width.
private struct ResizeHandle: View {
    let width: Double
    @Binding var live: Double?
    let commit: (Double) -> Void
    @State private var start: Double?
    @State private var hovering = false

    private func updateCursor() {
        if hovering || start != nil {
            NSCursor.resizeLeftRight.set()
        } else {
            NSCursor.arrow.set()
        }
    }

    var body: some View {
        Color.clear
            .frame(width: 6)
            .contentShape(Rectangle())
            .onHover { inside in
                hovering = inside
                updateCursor()
            }
            .gesture(
                DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .onChanged { g in
                        if start == nil {
                            start = width
                            updateCursor()
                        }
                        live = (start! + Double(g.translation.width)).clamped(to: BrowserPrefs.widths)
                    }
                    .onEnded { _ in
                        if let w = live { commit(w) }
                        live = nil
                        start = nil
                        updateCursor()
                    }
            )
            .help("Drag to resize the browser")
    }
}

extension Double {
    func clamped(to r: ClosedRange<Double>) -> Double { Swift.min(Swift.max(self, r.lowerBound), r.upperBound) }
}

/// View menu: the browser, the Session view's mixer and send knobs, and the clip and device panel.
struct ViewToggles: View {
    @AppStorage(BrowserPrefs.shown) private var showBrowser = true
    @AppStorage(SessionPrefs.mixer) private var showMixer = true
    @AppStorage(SessionPrefs.sends) private var showSends = true
    @AppStorage(SessionPrefs.io) private var showIO = true
    @AppStorage(SessionPrefs.pan) private var showPan = true
    @AppStorage(SessionPrefs.meters) private var showMeters = true
    @AppStorage(SessionPrefs.returns) private var showReturns = true
    @AppStorage(SessionPrefs.density) private var densityRaw = StripDensity.normal.rawValue
    @AppStorage("arrShowBuses") private var arrShowBuses = true
    @AppStorage(DetailPrefs.folded) private var detailFolded = false

    var body: some View {
        Toggle("Browser", isOn: $showBrowser).keyboardShortcut("b", modifiers: [.command, .option])
        Toggle("Mixer", isOn: $showMixer).keyboardShortcut("m", modifiers: [.command, .option])
        Toggle("Sends", isOn: $showSends).keyboardShortcut("s", modifiers: [.command, .option])
        Divider()
        Toggle("Track I/O", isOn: $showIO)
        Toggle("Channel Pan", isOn: $showPan)
        Toggle("Channel Meters", isOn: $showMeters)
        Toggle("Return Tracks", isOn: $showReturns)
        Toggle("Arrangement Returns & Master", isOn: $arrShowBuses)
        Menu("Strip Width") {
            ForEach(StripDensity.allCases) { d in
                Button {
                    densityRaw = d.rawValue
                } label: {
                    if densityRaw == d.rawValue {
                        Label(d.title, systemImage: "checkmark")
                    } else {
                        Text(d.title)
                    }
                }
            }
        }
        Divider()
        Toggle("Clip and Device Panel", isOn: Binding(get: { !detailFolded }, set: { detailFolded = !$0 }))
            .keyboardShortcut("d", modifiers: [.command, .option])
        Button("Find in Browser") {
            showBrowser = true
            Task { @MainActor in BrowserModel.shared.focusSearchTrigger &+= 1 }
        }
        .keyboardShortcut("f", modifiers: [.command])
        Divider()
        Menu("Theme / Skin") {
            ForEach(SkinID.allCases) { skin in
                Button {
                    ThemeStore.shared.skin = skin
                } label: {
                    if ThemeStore.shared.skin == skin {
                        Label(skin.title, systemImage: "checkmark")
                    } else {
                        Text(skin.title)
                    }
                }
            }
        }
        Menu("Knob Style") {
            ForEach(KnobStyle.allCases) { style in
                Button {
                    ThemeStore.shared.knobStyle = style
                } label: {
                    if ThemeStore.shared.knobStyle == style {
                        Label(style.title, systemImage: "checkmark")
                    } else {
                        Text(style.title)
                    }
                }
            }
        }
    }
}

/// Quick Jump sheet for large live sets (Cmd-J): filter scenes by number or name,
/// press Return to launch immediately.
private struct SceneJumpSheet: View {
    @Environment(Project.self) private var project
    @State private var query = ""
    @State private var selectedIndex = 0
    @FocusState private var searchFocused: Bool

    private var matches: [(index: Int, name: String)] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let all = (0..<project.sceneCount).map { (index: $0, name: project.sceneName($0)) }
        guard !q.isEmpty else { return all }
        return all.filter { item in
            String(item.index + 1).contains(q) || item.name.localizedCaseInsensitiveContains(q)
        }
    }

    private func launchSelected() {
        let list = matches
        guard !list.isEmpty else { return }
        let idx = list[min(max(selectedIndex, 0), list.count - 1)].index
        let title = project.sceneName(idx)
        if let bpm = MasterColumn.parseSceneBpm(title) { project.setBpm(bpm) }
        Engine.shared.launchScene(idx)
        project.showSceneJump = false
    }

    var body: some View {
        let list = matches
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass").foregroundStyle(Theme.dim)
                TextField("Scene number or name...", text: $query)
                    .textFieldStyle(.plain)
                    .font(.ui(.body))
                    .focused($searchFocused)
                    .onSubmit { launchSelected() }
                    .onExitCommand { project.showSceneJump = false }
                    .onChange(of: query) { _, _ in selectedIndex = 0 }
                    .onKeyPress(.downArrow) {
                        if !list.isEmpty { selectedIndex = min(selectedIndex + 1, list.count - 1) }
                        return .handled
                    }
                    .onKeyPress(.upArrow) {
                        selectedIndex = max(selectedIndex - 1, 0)
                        return .handled
                    }
            }
            .padding(8)
            .background(RoundedRectangle(cornerRadius: Theme.radius).fill(Theme.well))

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 1) {
                        ForEach(Array(list.enumerated()), id: \.element.index) { offset, item in
                            Button {
                                selectedIndex = offset
                                launchSelected()
                            } label: {
                                HStack(spacing: 8) {
                                    Text("\(item.index + 1)")
                                        .font(.ui(.small, .semibold).monospacedDigit())
                                        .foregroundStyle(offset == selectedIndex ? Color.black : Theme.dim)
                                        .frame(width: 32, alignment: .trailing)
                                    Text(item.name)
                                        .font(.ui(.body))
                                        .foregroundStyle(offset == selectedIndex ? Color.black : Theme.text)
                                        .lineLimit(1)
                                    Spacer()
                                }
                                .padding(.horizontal, 8)
                                .padding(.vertical, 5)
                                .background(offset == selectedIndex ? Theme.accent : Theme.slot)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .id(offset)
                        }
                    }
                }
                .onChange(of: selectedIndex) { _, idx in
                    proxy.scrollTo(idx, anchor: .center)
                }
            }
            .frame(height: 260)
            .background(Theme.bg)
            .clipShape(RoundedRectangle(cornerRadius: Theme.radius))

            HStack {
                Text("\(list.count) scene(s)").font(.ui(.small)).foregroundStyle(Theme.dim)
                Spacer()
                Text("Return to launch, Esc to cancel").font(.ui(.small)).foregroundStyle(Theme.dim)
            }
        }
        .padding(12)
        .frame(width: 380)
        .background(Theme.panel)
        .onAppear { searchFocused = true }
    }
}
