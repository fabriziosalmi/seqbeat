import Foundation

/// Clips on the arrangement: each owns a copy of its clip in an engine pool slot.
@MainActor
extension Project {
    // MARK: arrangement

    private func freePoolSlot(_ t: TrackModel) -> Int? {
        let used = Set(t.arrangement.map(\.slot))
        return (maxScenes..<maxSlots).first { !used.contains($0) }
    }

    /// Sends the track's arrangement clip positions to the engine.
    func pushArrangement(_ t: TrackModel) {
        engine.arrClear(t.bus)
        for a in t.arrangement.sorted(by: { $0.start < $1.start }) {
            engine.arrAdd(t.bus, start: a.start, len: a.len, slot: a.slot)
        }
    }

    /// Places a copy of `clip` on the arrangement. Returns nil when the track is full.
    @discardableResult
    func addArrClip(_ t: TrackModel, start: Int, clip: ClipModel, len: Int? = nil) -> ArrClipModel? {
        guard let slot = freePoolSlot(t) else {
            lastError = "A track holds \(maxSlots - maxScenes) arrangement clips at most"
            return nil
        }
        let a = ArrClipModel(start: max(0, start), len: max(STEP, len ?? clip.lenTicks), slot: slot, clip: clip.copy())
        restoreArrClip(t, a)
        return a
    }

    /// Puts an arrangement clip model on the track, in its own pool slot.
    func restoreArrClip(_ t: TrackModel, _ a: ArrClipModel) {
        guard !t.arrangement.contains(where: { $0.slot == a.slot }) else {
            lastError = "Arrangement slot \(a.slot) of \(t.name) is in use"
            return
        }
        t.arrangement.append(a)
        push(t, a.slot)
        pushArrangement(t)
        record("Add Clip") { $0.deleteArrClip(t, a) }
    }

    func deleteArrClip(_ t: TrackModel, _ a: ArrClipModel) {
        guard t.arrangement.contains(where: { $0.id == a.id }) else { return }
        t.arrangement.removeAll { $0.id == a.id }
        engine.deleteClip(t.bus, a.slot)
        pushArrangement(t)
        if selection == .arrangement(track: t.id, clip: a.id) { selection = nil }
        record("Delete Clip") { $0.restoreArrClip(t, a) }
    }

    /// Sets where a clip starts and how long it plays. `was` is its frame before a mouse
    /// drag that already changed the model live, so undo goes back to before the drag.
    func setArrClipFrame(_ t: TrackModel, _ a: ArrClipModel, start: Int, len: Int, was: (start: Int, len: Int)? = nil) {
        let old = was ?? (a.start, a.len)
        a.start = max(0, start)
        a.len = max(STEP, len)
        pushArrangement(t)
        guard old.start != a.start || old.len != a.len else { return }
        record(old.len == a.len ? "Move Clip" : "Resize Clip") { $0.setArrClipFrame(t, a, start: old.start, len: old.len) }
    }

    /// Moves a clip to another track of the same kind (or keeps it) and to `start`.
    func moveArrClip(_ a: ArrClipModel, from t: TrackModel, to dst: TrackModel, start: Int, was: (start: Int, len: Int)? = nil) {
        if dst.id == t.id || dst.kind != t.kind {
            setArrClipFrame(t, a, start: start, len: a.len, was: was)
            return
        }
        if let w = was {
            a.start = w.start
            a.len = w.len
        }
        let len = a.len
        undoManager.beginUndoGrouping()
        if let moved = addArrClip(dst, start: start, clip: a.clip, len: len) {
            deleteArrClip(t, a)
            selectArr(dst, moved)
        } else {
            pushArrangement(t)
        }
        undoManager.endUndoGrouping()
    }

    func duplicateArrClip(_ t: TrackModel, _ a: ArrClipModel) {
        if let d = addArrClip(t, start: a.end, clip: a.clip, len: a.len) { selectArr(t, d) }
    }

    /// Copies a session clip to the arrangement at the bar under the song position.
    func copyToArrangement(_ t: TrackModel, scene: Int, at songTicks: Double) {
        guard let c = t.clips[scene] else { return }
        let start = Int(songTicks) / BAR * BAR
        if let a = addArrClip(t, start: start, clip: c) {
            selectArr(t, a)
            mainView = .arrangement
        }
    }

    var arrangementEnd: Int { tracks.flatMap(\.arrangement).map(\.end).max() ?? 0 }
}
