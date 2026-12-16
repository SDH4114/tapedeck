# Tapedeck build shortcuts. The Tauri CLI runs through npx, so only Node is needed.

APP         := src-tauri/target/release/bundle/macos/Tapedeck.app
INSTALL_DIR ?= /Applications
TAURI       := npx --yes @tauri-apps/cli@2

.PHONY: app install open dev check clean

## Build src-tauri/target/release/bundle/macos/Tapedeck.app
app:
	cd src-tauri && $(TAURI) build

## Build and copy the app to $(INSTALL_DIR) (default /Applications), replacing an old copy
install: app
	-pkill -f "$(INSTALL_DIR)/Tapedeck.app/Contents/MacOS/tapedeck"
	rm -rf "$(INSTALL_DIR)/Tapedeck.app"
	cp -R "$(APP)" "$(INSTALL_DIR)/"
	@echo "Installed $(INSTALL_DIR)/Tapedeck.app"

## Install and launch
open: install
	open "$(INSTALL_DIR)/Tapedeck.app"

## Run the debug build from source
dev:
	cd src-tauri && cargo run

## fmt, clippy and tests
check:
	cd src-tauri && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test

clean:
	cd src-tauri && cargo clean
