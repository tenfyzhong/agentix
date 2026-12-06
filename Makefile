SHELL := /bin/sh

CARGO ?= cargo
PYTHON ?= python3
BREW ?= brew
CODEX ?= codex
PI ?= pi
OMP ?= omp
CLAUDE ?= claude
OPENCODE ?= opencode
AGY ?= agy
NODE ?= node
HOSTS ?= codex pi omp claude opencode antigravity
VERSION ?= stable
FORMULAE ?= agentix taskix
PLUGIN_TAG ?=
PLUGIN_PATH ?=
override PLUGIN_BRANCH := $(if $(PLUGIN_TAG),$(PLUGIN_TAG),$(shell git symbolic-ref --quiet --short HEAD))
export PLUGIN_TAG
export PLUGIN_BRANCH
PROFILE ?= release
CODESIGN_IDENTITY ?=
export CODESIGN_IDENTITY
BREW_FORMULAE = $(addprefix tenfyzhong/tap/,$(FORMULAE))
DEBUG_TARGET_DIR = $(if $(CARGO_TARGET_DIR),$(CARGO_TARGET_DIR),target)

.DEFAULT_GOAL := build

.PHONY: prepare-release check-versions plugin-status plugin-stable build release completions check fmt clippy test test-backup clean help remove-plugin install update switch plugin

build:
	$(CARGO) build --workspace --all-features
ifneq ($(strip $(CODESIGN_IDENTITY)),)
	$(call sign-local-binaries,debug)
endif

release:
	$(CARGO) build --workspace --all-features --release
ifneq ($(strip $(CODESIGN_IDENTITY)),)
	$(call sign-local-binaries,release)
endif

completions:
	$(CARGO) build --package agentix --package taskix
	mkdir -p completions
	$(CARGO) run --quiet --package agentix -- completions bash > completions/agentix.bash
	$(CARGO) run --quiet --package agentix -- completions zsh > completions/_agentix
	$(CARGO) run --quiet --package agentix -- completions fish > completions/agentix.fish
	$(CARGO) run --quiet --package taskix -- completions bash > completions/taskix.bash
	$(CARGO) run --quiet --package taskix -- completions zsh > completions/_taskix
	$(CARGO) run --quiet --package taskix -- completions fish > completions/taskix.fish

check: fmt clippy test

fmt:
	$(CARGO) fmt --all --check

clippy:
	$(CARGO) clippy --workspace --all-targets --all-features -- -D warnings

test: test-backup
	$(CARGO) test --workspace --all-features
	node --test plugins/taskix-manager/tests/*.test.mjs plugins/agentix-bridge/tests/*.test.mjs

test-backup:
	$(PYTHON) -m unittest discover -s scripts/tests -v

define check-formulae
	@test -n "$(strip $(FORMULAE))" || { echo 'FORMULAE must not be empty' >&2; exit 2; }
	@for formula in $(FORMULAE); do \
		case "$$formula" in agentix|taskix) ;; *) echo 'FORMULAE must contain only agentix or taskix' >&2; exit 2 ;; esac; \
	done
endef

define check-local-options
	@case "$(PROFILE)" in release|debug) ;; *) echo 'PROFILE must be release or debug' >&2; exit 2 ;; esac
	$(check-formulae)
endef

define sign-local-binaries
	$(check-formulae)
	@set -eu; \
	test "$$(uname -s)" = Darwin || { echo 'CODESIGN_IDENTITY requires macOS' >&2; exit 2; }; \
	for formula in $(FORMULAE); do \
		binary="$(DEBUG_TARGET_DIR)/$(1)/$$formula"; \
		codesign --force --timestamp=none --sign "$$CODESIGN_IDENTITY" \
			--identifier "com.tenfyzhong.$$formula" "$$binary"; \
		codesign --verify --strict "$$binary"; \
	done
endef

# Explicit install specs avoid inheriting HEAD from an existing installation.
install update:
ifeq ($(VERSION),local)
	@test "$@" = update || { echo 'Use make update VERSION=local to install local binaries' >&2; exit 2; }
	$(check-local-options)
	@$(MAKE) $(if $(filter release,$(PROFILE)),release,build)
	@for formula in $(FORMULAE); do \
		binary="$(DEBUG_TARGET_DIR)/$(PROFILE)/$$formula"; \
		if ! test -f "$$binary" || ! test -x "$$binary"; then \
			echo "Missing executable local binary: $$binary after $(if $(filter release,$(PROFILE)),make release,make build)" >&2; exit 2; \
		fi; \
	done
	@HOMEBREW_AGENTIX_LOCAL_TARGET_DIR="$(DEBUG_TARGET_DIR)" \
	HOMEBREW_AGENTIX_LOCAL_SOURCE="$(CURDIR)" HOMEBREW_AGENTIX_LOCAL_PROFILE="$(PROFILE)" \
	HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK=1 \
	$(BREW) ruby -e 'require "formulary"; ARGV.map { |name| Formulary.factory(name, :stable) }.each { |formula| AgentixLocalBuild.stage(formula) }' $(BREW_FORMULAE)
	@HOMEBREW_AGENTIX_LOCAL_TARGET_DIR="$(DEBUG_TARGET_DIR)" \
	HOMEBREW_AGENTIX_LOCAL_SOURCE="$(CURDIR)" HOMEBREW_AGENTIX_LOCAL_PROFILE="$(PROFILE)" \
	$(MAKE) switch VERSION=local PROFILE="$(PROFILE)" FORMULAE="$(FORMULAE)"
else
	@case "$(VERSION)" in stable|head) ;; *) echo 'VERSION must be stable or head' >&2; exit 2 ;; esac
	$(BREW) update
	$(BREW) install $(if $(filter head,$(VERSION)),--HEAD $(if $(filter update,$@),--fetch-HEAD)) --skip-link $(BREW_FORMULAE)
	$(MAKE) switch VERSION="$(VERSION)" FORMULAE="$(FORMULAE)"
endif

# Validate every requested keg before unlinking any commands. In particular,
# plain brew link can fall back to HEAD when no stable keg exists.
# unlink by formula follows opt, which --skip-link may already have moved.
# Use Homebrew's locked unlink operation on the actual linked keg instead.
switch:
ifeq ($(VERSION),local)
	$(check-local-options)
	@$(BREW) ruby -e 'require "keg"; require "unlink"; require "json"; profile = ARGV.shift; \
	exact = !ENV.fetch("HOMEBREW_AGENTIX_LOCAL_SOURCE", "").empty?; \
	ENV["HOMEBREW_AGENTIX_LOCAL_PROFILE"] = profile if exact; require "formulary" if exact; \
	kegs = ARGV.map do |name|; \
		if exact; \
			formula = Formulary.factory(name, :stable); \
			selected = Keg.new(formula.prefix) if formula.prefix.directory?; \
		else; \
			rack = HOMEBREW_CELLAR/name.split("/").last; \
			candidates = rack.directory? ? rack.subdirs.map { |path| Keg.new(path) } : []; \
			matching = candidates.select do |keg|; \
				next false unless keg.tab.tap&.name == "tenfyzhong/tap"; \
				manifest = Pathname(keg.to_path)/"share"/name.split("/").last/"agentix-local.json"; \
				manifest.file? ? JSON.parse(manifest.read).fetch("profile") == profile : keg.version.to_s.match?(/\A0\.0\.0-local\..+\.#{profile}(?:_\d+)?\z/); \
			end; \
			selected = matching.max_by { |keg| [keg.tab.time || 0, Pathname(keg.to_path).mtime.to_f] }; \
		end; \
		abort "#{name}: local #{profile} is not installed; run make update VERSION=local PROFILE=#{profile}" unless selected; \
		selected; \
	end; \
	kegs.each { |keg| ref = HOMEBREW_LINKED_KEGS/keg.name; Homebrew::Unlink.unlink(Keg.new(ref.realpath)) if ref.symlink? }; \
	kegs.each { |keg| keg.lock { keg.link } }' "$(PROFILE)" $(BREW_FORMULAE)
else
	@set -eu; \
	case "$(VERSION)" in stable|head) ;; *) echo 'VERSION must be stable or head' >&2; exit 2 ;; esac; \
	test -n "$(strip $(FORMULAE))"; \
	for formula in $(BREW_FORMULAE); do \
		versions=$$($(BREW) list --versions "$$formula"); \
		if ! printf '%s\n' "$$versions" | awk -v version="$(VERSION)" '{ for (i = 2; i <= NF; i++) if ((version == "head" && $$i ~ /^HEAD-/) || (version == "stable" && $$i !~ /^(HEAD-|0[.]0[.]0-local[.])/ && $$i !~ /[+]dev([.]|$$)/)) found = 1 } END { exit !found }'; then \
			echo "$$formula: $(VERSION) is not installed; run make install VERSION=$(VERSION)" >&2; \
			exit 1; \
		fi; \
	done; \
	$(BREW) ruby -e 'require "keg"; require "unlink"; mode = ARGV.shift; \
	kegs = ARGV.map do |name|; \
		rack = HOMEBREW_CELLAR/name.split("/").last; \
		candidates = rack.subdirs.map { |path| Keg.new(path) }.select do |keg|; \
			next keg.version.head? if mode == "head"; \
			!keg.version.head? && !keg.version.to_s.start_with?("0.0.0-local.") && \
			!keg.version.to_s.include?("+dev") && !(Pathname(keg.to_path)/"share"/name.split("/").last/"agentix-local.json").file?; \
		end; \
		selected = candidates.max_by { |keg| mode == "head" ? [keg.tab.source_modified_time, keg.version.revision] : keg.scheme_and_version }; \
		abort "#{name}: #{mode} is not installed" unless selected; selected; \
	end; \
	kegs.each { |keg| ref = HOMEBREW_LINKED_KEGS/keg.name; Homebrew::Unlink.unlink(Keg.new(ref.realpath)) if ref.symlink? }; \
	kegs.each { |keg| keg.lock { keg.link } }' "$(VERSION)" $(BREW_FORMULAE)
endif

# Validate the complete selection before removing anything.
define check-plugin-hosts
	@set -eu; \
	test -n "$(strip $(HOSTS))" || { echo 'HOSTS must not be empty' >&2; exit 2; }; \
	for host in $(HOSTS); do \
		case "$$host" in \
			codex) command -v "$(CODEX)" >/dev/null && command -v "$(NODE)" >/dev/null ;; \
			pi) command -v "$(PI)" >/dev/null ;; \
			omp) command -v "$(NODE)" >/dev/null && command -v "$(OMP)" >/dev/null ;; \
			claude) command -v "$(CLAUDE)" >/dev/null && command -v "$(NODE)" >/dev/null ;; \
			opencode) command -v "$(OPENCODE)" >/dev/null && command -v "$(NODE)" >/dev/null ;; \
			antigravity) command -v "$(AGY)" >/dev/null && command -v "$(NODE)" >/dev/null ;; \
			*) echo "Unknown plugin host: $$host" >&2; exit 2 ;; \
		esac || { echo "Missing $$host CLI; install it or adjust HOSTS" >&2; exit 1; }; \
	done
endef

remove-plugin:
	$(check-plugin-hosts)
	@set -eu; \
	for host in $(HOSTS); do \
		case "$$host" in \
			opencode) $(NODE) scripts/opencode-plugin.mjs remove ;; \
			antigravity) AGY="$(AGY)" $(NODE) scripts/antigravity-plugin.mjs remove ;; \
			codex) \
				$(CODEX) plugin remove taskix-manager@agentix || true; \
				$(CODEX) plugin marketplace remove agentix || true; \
				$(NODE) scripts/marketplace-plugin.mjs remove-cache codex ;; \
			pi) \
				$(PI) remove . || true; \
				$(PI) remove git:github.com/tenfyzhong/agentix || true; \
				$(PI) remove git:github.com/tenfyzhong/agentix@main || true; \
				if [ -n "$$PLUGIN_BRANCH" ] && [ "$$PLUGIN_BRANCH" != main ]; then $(PI) remove "git:github.com/tenfyzhong/agentix@$$PLUGIN_BRANCH" || true; fi ;; \
			omp) \
				$(OMP) plugin uninstall agentix-plugins || true; \
				$(OMP) plugin uninstall taskix-manager@agentix || true; \
				$(OMP) plugin uninstall agentix-bridge@agentix || true; \
				$(OMP) plugin marketplace remove agentix || true; \
				$(NODE) scripts/marketplace-plugin.mjs remove-cache omp ;; \
			claude) \
				$(CLAUDE) plugin uninstall taskix-manager@agentix || true; \
				$(CLAUDE) plugin uninstall agentix-bridge@agentix || true; \
				$(CLAUDE) plugin marketplace remove agentix || true; \
				$(NODE) scripts/marketplace-plugin.mjs remove-cache claude ;; \
		esac; \
	done

plugin-status:
	@test -n "$(PLUGIN_PATH)" || { echo 'Set PLUGIN_PATH to the installed plugin directory reported by your host'; exit 2; }
	$(NODE) plugins/taskix-manager/version.mjs --path "$(PLUGIN_PATH)" --check

plugin-stable:
	@set -eu; tag="$$($(NODE) scripts/plugin-version.mjs latest)"; \
	$(MAKE) plugin PLUGIN_TAG="$$tag"

plugin:
	@test "$(origin SOURCE)" = undefined || { echo 'SOURCE is no longer supported; plugins use the current remote branch' >&2; exit 2; }
	@if [ -n "$$PLUGIN_TAG" ]; then printf '%s\n' "$$PLUGIN_TAG" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$$' || { echo 'PLUGIN_TAG must be X.Y.Z'; exit 2; }; fi
	@test -n "$$PLUGIN_BRANCH" || { echo 'Plugin installation requires a checked-out Git branch' >&2; exit 2; }
	@kind=heads; if [ -n "$$PLUGIN_TAG" ]; then kind=tags; fi; \
	git ls-remote --exit-code "--$$kind" https://github.com/tenfyzhong/agentix.git "refs/$$kind/$$PLUGIN_BRANCH" >/dev/null || { echo 'Requested ref is unavailable on the plugin remote' >&2; exit 2; }
	$(check-plugin-hosts)
	@set -eu; \
	kind=heads; if [ -n "$$PLUGIN_TAG" ]; then kind=tags; fi; \
	for host in $(HOSTS); do \
		case "$$host" in \
			opencode) $(NODE) scripts/opencode-plugin.mjs install --remote "$$PLUGIN_BRANCH" ;; \
			antigravity) AGY="$(AGY)" $(NODE) scripts/antigravity-plugin.mjs install "$$PLUGIN_BRANCH" ;; \
			codex) CODEX="$(CODEX)" $(NODE) scripts/marketplace-plugin.mjs install codex "$$kind" "$$PLUGIN_BRANCH" ;; \
			pi) \
				$(PI) install "git:github.com/tenfyzhong/agentix@$$PLUGIN_BRANCH" ;; \
			omp) OMP="$(OMP)" $(NODE) scripts/marketplace-plugin.mjs install omp "$$kind" "$$PLUGIN_BRANCH" ;; \
			claude) CLAUDE="$(CLAUDE)" $(NODE) scripts/marketplace-plugin.mjs install claude "$$kind" "$$PLUGIN_BRANCH" ;; \
		esac; \
	done

clean:
	$(CARGO) clean

help:
	@printf '%s\n' \
		'make          Build the workspace in debug mode' \
		'make prepare-release VERSION=X.Y.Z  Update all versions before the release PR' \
		'make check-versions [TAG=X.Y.Z]  Validate component versions' \
		'make release  Build the workspace in release mode' \
		'make completions  Regenerate bash, zsh, and fish completions for both CLIs' \
		'make check    Run formatting, lint, and tests' \
		'make install [VERSION=stable|head]  Install and use both Homebrew CLIs (default: stable)' \
		'make update [VERSION=stable|head|local]  Update and use the selected version' \
		'make switch [VERSION=stable|head|local]  Use an already installed version without downloading' \
		'  VERSION=local builds the selected profile before installing local binaries' \
		'  PROFILE=release|debug (default: release), CARGO_TARGET_DIR selects build output' \
		'  FORMULAE=agentix or FORMULAE=taskix selects one CLI (default: both)' \
		'  CODESIGN_IDENTITY=<identity> signs selected CLIs in local macOS builds' \
		'make plugin [PLUGIN_TAG=X.Y.Z]  Install or update from the remote branch or a fixed release tag' \
		'make plugin-stable  Resolve latest release once and install its fixed tag' \
		'make plugin-status PLUGIN_PATH=/installed/plugin  Check version, source and updates' \
		'  HOSTS="codex pi omp claude opencode antigravity" selects plugin hosts (default: all six)' \
		'  HOSTS=antigravity selects the native agy Taskix and Agentix plugins' \
		'  HOSTS=opencode selects only the OpenCode 2.0.32+ server and TUI plugins' \
		'make remove-plugin  Remove Agentix plugins for selected hosts' \
		'make clean    Remove Cargo build artifacts'

prepare-release:
	@test -n "$(VERSION)" || (echo 'Usage: make prepare-release VERSION=X.Y.Z' >&2; exit 2)
	@$(NODE) scripts/plugin-version.mjs prepare "$(VERSION)"

check-versions:
	@$(NODE) scripts/plugin-version.mjs check $(if $(TAG),"$(TAG)")
