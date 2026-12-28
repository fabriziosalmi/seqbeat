import AppKit
import Foundation

/// Unsaved changes: the prompt before they are lost, and the autosave that survives a crash.
@MainActor
enum Document {
    /// Set by the self test: no prompts, no autosave, no recovery.
    static var unattended = false
    static weak var project: Project?
    private static var timer: Timer?
    private static var autosavedCount: Int?

    /// The self test points this at its own directory.
    static var autosaveDirOverride: URL?

    static var autosaveDir: URL {
        if let autosaveDirOverride { return autosaveDirOverride }
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        return base.appendingPathComponent("seqbeat/Autosave", isDirectory: true)
    }
    static var autosaveURL: URL { autosaveDir.appendingPathComponent("autosave.seqbeat") }
    static var autosaveMetaURL: URL { autosaveDir.appendingPathComponent("autosave.json") }

    private struct Meta: Codable {
        var original: String?
        var savedAt: Date
    }

    /// Asks what to do with unsaved changes. Returns false when the user cancels.
    static func confirmDiscard(_ p: Project, action: String) -> Bool {
        guard p.isDirty, !unattended else { return true }
        let alert = NSAlert()
        let name = p.fileURL?.deletingPathExtension().lastPathComponent ?? "Untitled"
        alert.messageText = "Save the changes to \(name) before \(action)?"
        alert.informativeText = "Your changes are lost if you do not save them."
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Don't Save")
        switch alert.runModal() {
        case .alertFirstButtonReturn: return FileCommands.save(p)
        case .alertThirdButtonReturn: return true
        default: return false
        }
    }

    // MARK: autosave

    static func startAutosave(_ p: Project, every seconds: TimeInterval = 60) {
        project = p
        guard !unattended, timer == nil else { return }
        timer = Timer.scheduledTimer(withTimeInterval: seconds, repeats: true) { _ in
            MainActor.assumeIsolated { if let p = Document.project { autosave(p) } }
        }
    }

    /// Writes the project to the autosave file when it has unsaved changes not yet written
    /// there, and removes the autosave when there is nothing unsaved.
    static func autosave(_ p: Project) {
        guard p.isDirty else {
            removeAutosave()
            return
        }
        guard autosavedCount != p.changeCount else { return }
        do {
            try FileManager.default.createDirectory(at: autosaveDir, withIntermediateDirectories: true)
            let enc = JSONEncoder()
            enc.outputFormatting = [.prettyPrinted, .sortedKeys]
            try enc.encode(p.snapshot(relativeTo: autosaveDir)).write(to: autosaveURL, options: .atomic)
            let meta = Meta(original: p.fileURL?.path, savedAt: Date())
            try JSONEncoder().encode(meta).write(to: autosaveMetaURL, options: .atomic)
            autosavedCount = p.changeCount
        } catch {
            p.lastError = "Autosave: \(error)"
        }
    }

    static func removeAutosave() {
        autosavedCount = nil
        try? FileManager.default.removeItem(at: autosaveURL)
        try? FileManager.default.removeItem(at: autosaveMetaURL)
    }

    /// Opens the autosave in place of the current project. The project keeps the file it
    /// came from and stays marked as changed.
    static func recover(_ p: Project) throws {
        let meta = (try? Data(contentsOf: autosaveMetaURL)).flatMap { try? JSONDecoder().decode(Meta.self, from: $0) }
        try p.open(autosaveURL)
        p.fileURL = meta?.original.map { URL(fileURLWithPath: $0) }
        p.savedChangeCount = -1
    }

    /// At launch: offers to recover an autosave left by a session that did not quit cleanly.
    /// Returns true when the autosave was opened.
    static func offerRecovery(_ p: Project) -> Bool {
        guard !unattended, FileManager.default.fileExists(atPath: autosaveURL.path) else { return false }
        let alert = NSAlert()
        alert.messageText = "SeqBeat did not quit normally. Recover the unsaved changes?"
        let date = (try? FileManager.default.attributesOfItem(atPath: autosaveURL.path)[.modificationDate]) as? Date
        alert.informativeText = date.map { "Autosaved \($0.formatted(date: .abbreviated, time: .standard))." } ?? ""
        alert.addButton(withTitle: "Recover")
        alert.addButton(withTitle: "Discard")
        guard alert.runModal() == .alertFirstButtonReturn else {
            removeAutosave()
            return false
        }
        do {
            try recover(p)
            return true
        } catch {
            p.lastError = "Recover: \(error)"
            return false
        }
    }
}

/// Quit asks about unsaved changes; a clean quit removes the autosave.
final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        MainActor.assumeIsolated {
            guard let p = Document.project else { return .terminateNow }
            if p.stageLock && !Document.unattended {
                let alert = NSAlert()
                alert.messageText = "Stage Lock is ON. Really quit SeqBeat?"
                alert.informativeText = "Disable Stage Lock (Cmd-L) to quit without this warning."
                alert.alertStyle = .warning
                alert.addButton(withTitle: "Cancel")
                alert.addButton(withTitle: "Quit Anyway")
                guard alert.runModal() == .alertSecondButtonReturn else { return .terminateCancel }
            }
            return Document.confirmDiscard(p, action: "quitting") ? .terminateNow : .terminateCancel
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        MainActor.assumeIsolated {
            if !Document.unattended { Document.removeAutosave() }
        }
    }
}
