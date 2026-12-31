APP_NAME ?= rusty-loader
APP_DISPLAY_NAME ?= Rusty Loader
APP_DIR ?= /Applications
APP_DIR_ORIGIN := $(origin APP_DIR)
ifneq ($(filter command line environment environment override,$(APP_DIR_ORIGIN)),)
  APP_DIR_EXPLICIT := 1
else
  APP_DIR_EXPLICIT := 0
endif
DMG_DIR ?= target/release/bundle/dmg
RELAUNCH ?= 0
BUNDLE_ID ?= com.seanr89.rusty-loader
CODESIGN_IDENTITY ?= -
VERSION := $(shell awk -F'"' '/^\[package\]/{p=1; next} /^\[/{p=0} p && /^version[[:space:]]*=/{print $$2; exit}' Cargo.toml)
BUNDLE_SCRIPT := ./scripts/macos_bundle.sh

BUNDLE_ENV := \
	APP_NAME="$(APP_NAME)" \
	APP_DISPLAY_NAME="$(APP_DISPLAY_NAME)" \
	APP_DIR="$(APP_DIR)" \
	APP_DIR_EXPLICIT="$(APP_DIR_EXPLICIT)" \
	DMG_DIR="$(DMG_DIR)" \
	RELAUNCH="$(RELAUNCH)" \
	BUNDLE_ID="$(BUNDLE_ID)" \
	CODESIGN_IDENTITY="$(CODESIGN_IDENTITY)" \
	VERSION="$(VERSION)"

.PHONY: help build macos-icon macos-bundle macos-dmg macos-install macos-update macos-uninstall macos-run changelog-preview changelog-update changelog-test

help:
	@echo "Rusty Loader (v$(VERSION)) Makefile targets:"
	@echo ""
	@echo "  make build              Build the release binary (cargo build --release)"
	@echo "  make macos-icon         Generate packaging/macos/rusty-loader.icns from master icon"
	@echo "  make macos-bundle       Build and package target/release/bundle/$(APP_NAME).app"
	@echo "  make macos-dmg          Build signed .app and create $(DMG_DIR)/Rusty-Loader_$(VERSION)_<arch>.dmg + .sha256"
	@echo "  make macos-install      Install signed $(APP_NAME).app into $(APP_DIR)"
	@echo "  make macos-update       Rebuild and atomically update an existing $(APP_NAME).app (auto-detects ~/Applications or /Applications)"
	@echo "  make macos-run          Launch the installed or bundled $(APP_NAME).app"
	@echo "  make macos-uninstall    Remove $(APP_NAME).app from $(APP_DIR)"
	@echo "  make changelog-preview  Preview next semantic version and enriched release notes"
	@echo "  make changelog-update   Promote ## [Unreleased] and commits into CHANGELOG.md"
	@echo "  make changelog-test     Run unit tests for scripts/generate_changelog.py"
	@echo ""
	@echo "Configurable variables:"
	@echo "  APP_NAME=$(APP_NAME)"
	@echo "  APP_DISPLAY_NAME=$(APP_DISPLAY_NAME)"
	@echo "  APP_DIR=$(APP_DIR)"
	@echo "  DMG_DIR=$(DMG_DIR)"
	@echo "  RELAUNCH=$(RELAUNCH)"
	@echo "  BUNDLE_ID=$(BUNDLE_ID)"
	@echo "  CODESIGN_IDENTITY=$(CODESIGN_IDENTITY)"

build:
	cargo build --release

macos-icon:
	./scripts/generate_macos_icon.sh

macos-bundle: build
	$(BUNDLE_ENV) $(BUNDLE_SCRIPT) bundle

macos-dmg: macos-bundle
	$(BUNDLE_ENV) $(BUNDLE_SCRIPT) dmg

macos-install: macos-bundle
	$(BUNDLE_ENV) $(BUNDLE_SCRIPT) install

macos-update:
	$(BUNDLE_ENV) $(BUNDLE_SCRIPT) check-installed
	$(MAKE) macos-bundle APP_NAME="$(APP_NAME)" APP_DISPLAY_NAME="$(APP_DISPLAY_NAME)" BUNDLE_ID="$(BUNDLE_ID)" CODESIGN_IDENTITY="$(CODESIGN_IDENTITY)" VERSION="$(VERSION)"
	$(BUNDLE_ENV) $(BUNDLE_SCRIPT) update

macos-run:
	$(BUNDLE_ENV) $(BUNDLE_SCRIPT) run

macos-uninstall:
	$(BUNDLE_ENV) $(BUNDLE_SCRIPT) uninstall

changelog-preview:
	python3 ./scripts/generate_changelog.py --preview

changelog-update:
	python3 ./scripts/generate_changelog.py --apply --no-bump-cargo

changelog-test:
	python3 -m unittest discover -s scripts -p "test_*.py" -v
