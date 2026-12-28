// swift-tools-version: 6.0
import Foundation
import PackageDescription

// The Rust engine is built by `make engine` into engine/target/release.
let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().path
let engineLib = "\(root)/engine/target/release"

let package = Package(
    name: "SeqBeat",
    platforms: [.macOS(.v14)],
    targets: [
        .target(name: "CSeqbeat", path: "Sources/CSeqbeat"),
        .executableTarget(
            name: "SeqBeat",
            dependencies: ["CSeqbeat"],
            path: "Sources/SeqBeat",
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                .unsafeFlags(["-L", engineLib]),
                .linkedLibrary("seqbeat_engine"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("CoreAudio"),
                .linkedFramework("CoreAudioKit"),
                .linkedFramework("CoreMIDI"),
                .linkedFramework("AVFoundation"),
                .linkedFramework("Metal"),
                .linkedFramework("MetalKit"),
            ]
        ),
    ]
)
