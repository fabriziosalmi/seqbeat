import SwiftUI

private let headerW: CGFloat = 170

/// Arrangement: track headers on the left, the Metal timeline on the right, text on top.
struct ArrangementView: View {
    @Environment(Project.self) private var project
    @Environment(Status.self) private var status
    @Environment(ArrViewState.self) private var state
    @AppStorage("arrShowBuses") private var showBuses = true

    var body: some View {
        HStack(spacing: 0) {
            VStack(spacing: 0) {
                corner
                GeometryReader { _ in
                    VStack(spacing: 0) {
                        ForEach(project.tracks) { t in ArrTrackHeader(track: t) }
                        AddTrackButtons(returnButton: false).padding(.top, 6)
                    }
                    .offset(y: -state.scrollY)
                }
                .clipped()
                Divider()
                VStack(spacing: 1) {
                    HStack(spacing: 4) {
                        Button { showBuses.toggle() } label: {
                            Image(systemName: showBuses ? "chevron.down" : "chevron.right")
                                .font(.system(size: 8, weight: .bold))
                                .foregroundStyle(Theme.dim)
                        }
                        .buttonStyle(.plain)
                        Text("RETURNS & MASTER")
                            .font(.system(size: 8, weight: .bold))
                            .foregroundStyle(Theme.dim)
                        Spacer()
                        Button { project.addReturn() } label: { Image(systemName: "plus").font(.system(size: 8, weight: .bold)) }
                            .buttonStyle(IconButtonStyle())
                            .help("New return track (Cmd+Option+Shift+T)")
                    }
                    .padding(.horizontal, 6)
                    .frame(height: 18)
                    .background(Theme.well)
                    if showBuses {
                        ForEach(project.returns) { r in ArrBusRow(track: r, letter: project.returnLetter(r)) }
                        ArrBusRow(track: project.master, letter: "M")
                    }
                }
            }
            .frame(width: headerW)
            .background(Theme.panel)
            Divider()
            ZStack(alignment: .topLeading) {
                ArrangementMetal(project: project, state: state, status: status)
                ArrangementLabels().allowsHitTesting(false)
                if project.tracks.isEmpty {
                    Text("Add a track, or drop audio files here").foregroundStyle(Theme.dim)
                        .frame(maxWidth: .infinity, maxHeight: .infinity).allowsHitTesting(false)
                }
            }
        }
        .background(Theme.bg)
    }

    private var corner: some View {
        HStack(spacing: 4) {
            Button { project.setLoop(on: !project.loopOn) } label: { Image(systemName: "repeat") }
                .buttonStyle(FlatButtonStyle(active: project.loopOn, compact: true))
                .help("Loop the region on the ruler. Drag on the ruler to set it.")
            Button { state.follow.toggle() } label: { Image(systemName: "arrow.right.to.line") }
                .buttonStyle(FlatButtonStyle(active: state.follow, compact: true))
                .help("Follow the playhead")
            Spacer()
            Button { state.zoom(by: 1 / 1.5, around: 0) } label: { Image(systemName: "minus.magnifyingglass") }
                .help("Zoom out (Cmd-scroll or pinch)")
            Button { state.zoom(by: 1.5, around: 0) } label: { Image(systemName: "plus.magnifyingglass") }
                .help("Zoom in")
        }
        .buttonStyle(IconButtonStyle())
        .padding(.horizontal, 6)
        .frame(height: ArrViewState.rulerH)
    }
}

private struct ArrTrackHeader: View {
    @Environment(Project.self) private var project
    let track: TrackModel

    var body: some View {
        let selected = project.selectedTrackID == track.id
        HStack(spacing: 6) {
            Rectangle().fill(track.color).frame(width: 4)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 4) {
                    Image(systemName: track.isAudio ? "waveform" : "pianokeys").font(.ui(.micro)).foregroundStyle(Theme.dim)
                    Text(track.name).font(.ui(.title, .semibold)).lineLimit(1)
                }
                HStack(spacing: 4) {
                    SmallButton(label: "\(track.bus + 1)", on: !track.mute, onColor: Theme.accent) { project.toggleMute(track) }
                        .help("Track activator (mute)")
                    SmallButton(label: "S", on: track.solo, onColor: Theme.solo) { project.toggleSolo(track) }
                    Text(track.instrument?.name ?? (track.isAudio ? "Audio" : "No instrument"))
                        .font(.ui(.micro)).foregroundStyle(Theme.dim).lineLimit(1)
                }
            }
            Spacer(minLength: 0)
        }
        .frame(height: ArrViewState.laneH - 1)
        .background(selected ? Theme.slot : Theme.panel)
        .hoverHighlight(Color.white.opacity(selected ? 0 : 0.04))
        .padding(.bottom, 1)
        .contentShape(Rectangle())
        .onTapGesture { project.selectedTrackID = track.id; project.detail = .devices }
        .deviceDrop(track)
        .contextMenu {
            if !project.stageLock {
                Button("Delete Track", role: .destructive) { project.deleteTrack(track) }
            }
        }
    }
}

private struct ArrBusRow: View {
    @Environment(Project.self) private var project
    let track: TrackModel
    let letter: String

    var body: some View {
        let selected = project.selectedTrackID == track.id
        HStack(spacing: 6) {
            Rectangle().fill(track.color).frame(width: 4)
            SmallButton(label: letter, on: !track.mute, onColor: Theme.accent) { project.toggleMute(track) }
                .help(track.kind == .master ? "Master activator (mute)" : "Return activator (mute)")
            Text(track.name).font(.ui(.small, .semibold)).lineLimit(1)
            Spacer(minLength: 0)
            Text("\(track.fx.count)").font(.system(size: 9).monospacedDigit()).foregroundStyle(Theme.dim)
                .padding(.trailing, 6)
        }
        .frame(height: 26)
        .background(selected ? Theme.slot : Theme.panel)
        .hoverHighlight(Color.white.opacity(selected ? 0 : 0.04))
        .contentShape(Rectangle())
        .onTapGesture { project.selectedTrackID = track.id; project.detail = .devices }
        .deviceDrop(track)
        .contextMenu {
            if track.isReturn && !project.stageLock {
                Button("Delete Return Track", role: .destructive) { project.deleteReturn(track) }
            }
        }
    }
}

/// Bar numbers and clip names over the Metal canvas.
private struct ArrangementLabels: View {
    @Environment(Project.self) private var project
    @Environment(ArrViewState.self) private var state

    var body: some View {
        Canvas { ctx, size in
            let W = Double(size.width)
            let t0 = state.tick(0), t1 = state.tick(W)
            // A bar label at most every 48 points.
            var every = 1
            while Double(every * BAR) * state.pxPerTick < 48 { every *= 2 }
            var b = Int(t0) / BAR / every * every
            while Double(b * BAR) <= t1 {
                ctx.draw(Text("\(b + 1)").font(.ui(.micro).monospacedDigit()).foregroundColor(Theme.text),
                         at: CGPoint(x: state.x(Double(b * BAR)) + 3, y: 3), anchor: .topLeading)
                b += every
            }
            for (i, t) in project.tracks.enumerated() {
                let y = state.laneY(i) + 2
                guard y + Double(ArrViewState.laneH) > Double(ArrViewState.rulerH), y < Double(size.height) else { continue }
                for a in t.arrangement where a.id != state.draggingClip {
                    let x0 = max(state.x(Double(a.start)), 0), x1 = min(state.x(Double(a.end)), W)
                    guard x1 - x0 > 16 else { continue }
                    var c = ctx
                    c.clip(to: Path(CGRect(x: x0, y: y, width: x1 - x0 - 2, height: 14)))
                    c.draw(Text(a.clip.name).font(.ui(.micro, .medium)).foregroundColor(.black),
                           at: CGPoint(x: x0 + 3, y: y + 1), anchor: .topLeading)
                }
            }
        }
    }
}
