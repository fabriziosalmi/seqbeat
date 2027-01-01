# SeqBeat: Rust engine + Swift app, macOS only.
APP      := build/SeqBeat.app
DMG      := build/SeqBeat.dmg
BIN      := app/.build/release/SeqBeat
ENGINE   := engine/target/release/libseqbeat_engine.a

.PHONY: all engine test app selftest run dmg icon probe parity licenses clean

all: app

engine:
	cargo build --release --manifest-path engine/Cargo.toml

test:
	cargo test --release --manifest-path engine/Cargo.toml

app: engine
	# SwiftPM does not track the engine library it links through -L: drop the binary so
	# an engine-only change is always relinked.
	rm -f $(BIN)
	cd app && swift build -c release
	rm -rf $(APP)
	mkdir -p $(APP)/Contents/MacOS $(APP)/Contents/Resources
	cp $(BIN) $(APP)/Contents/MacOS/seqbeat
	cp app/Info.plist $(APP)/Contents/Info.plist
	cp app/AppIcon.icns $(APP)/Contents/Resources/AppIcon.icns
	cp LICENSE THIRD_PARTY_LICENSES.txt $(APP)/Contents/Resources/
	codesign --force --sign - $(APP)

# Runs the app's self tests (livemap, undo, midifx) and checks each state.json: the app
# itself always quits with status 0, the verdict is in scripts/selftest.py.
selftest: app
	python3 -I scripts/selftest.py

run: app
	open $(APP)

# Disk image with the app and a link to /Applications. Ad-hoc signed, not notarized:
# it opens without warnings on the Mac that built it.
dmg: app
	rm -rf build/dmg build/seqbeat.dmg $(DMG)
	mkdir -p build/dmg
	cp -R $(APP) build/dmg/
	ln -s /Applications build/dmg/Applications
	hdiutil create -volname SeqBeat -srcfolder build/dmg -ov -format UDZO $(DMG)
	rm -rf build/dmg

# Regenerates app/AppIcon.icns.
icon:
	rm -rf build/AppIcon.iconset
	swift scripts/make_icon.swift build/AppIcon.iconset
	iconutil -c icns build/AppIcon.iconset -o app/AppIcon.icns

# Regenerates THIRD_PARTY_LICENSES.txt from the engine's dependencies.
licenses:
	python3 -I scripts/third_party.py

# Loads an installed Audio Unit offline and measures it (default: OldSchoolBox).
probe:
	cargo run --release --manifest-path engine/Cargo.toml --example au_probe

# Offline 13-track + 2-return parity & real-time stress harness.
parity:
	cargo run --release --manifest-path engine/Cargo.toml --example parity_probe

clean:
	cargo clean --manifest-path engine/Cargo.toml
	rm -rf app/.build build
