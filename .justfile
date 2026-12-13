BINNAME := "tomato"
RELATIVE_TAP_PATH := "../../../homebrew-tap/"

_help:
	just -l

# Run all tests using nextest.
test:
	cargo nextest run

# Format the code.
fmt:
	cargo +nightly fmt

# Run the same checks we run in CI. Requires nightly, cargo-deny, and python 3.15.
ci:
	cargo +nightly fmt --check --all
	cargo clippy --all-targets --all-features -- -D warnings
	cargo nextest run
	cargo deny check
	just fuzz

# Edit generated documents and compare the results with what Python's TOML
# parser and the layout of the page say they should be. See fuzz/README.md.
fuzz SEED="1" COUNT="150":
	cargo build
	python3 -B fuzz/run.py {{SEED}} {{COUNT}}

# Ask for clippy's opinion.
lint: fmt
	cargo clippy --fix

# Install required tools
setup:
	#!/usr/bin/env bash
	if [[ -z $(which cargo) ]]; then
		printf "Installing 🦀 {{BOLD}}{{RED}}Rust{{RESET}}...\n"
		curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
	else
	    rustup update
	fi
	rustup target add x86_64-apple-darwin
	rustup install nightly
	brew tap --quiet ceejbot/tap
	brew install --quiet fzf semver-bump formulaic cargo-nextest cargo-deny

# Use tomato to set the crate version to the passed in version, commit,
# and create a git tag `v{version}`. Will not act if there are uncommitted
# changes extant, or if the checks CI runs do not pass.

_clean:
	#!/usr/bin/env bash
	if [[ -n "$(git status --porcelain --untracked-files=no)" ]]; then
		printf "{{BOLD}}{{RED}}Uncommitted changes.{{RESET}} Commit or stash them first.\n"
		exit 1
	fi

# Tag a new version for release.
version BUMP: _clean ci
	#!/usr/bin/env bash
	set -e
	current=$(cargo run --quiet -- get package.version Cargo.toml)
	version=$(semver-bump {{BUMP}} $current)
	cargo run --quiet -- set package.version "$version" Cargo.toml &> /dev/null
	# Records the new version in the lockfile and moves no dependency, so the
	# commit being tagged has the dependencies the checks above just passed with.
	cargo update --workspace
	git commit Cargo.toml Cargo.lock -m "v${version}"
	git tag "v${version}"
	printf "Release tagged for version {{BOLD_YELLOW}}v${version}{{RESET}}\n"

# Follows the steps of the release workflow, for the two macOS targets.

# Release by hand instead of in action.
release:
	#!/usr/bin/env bash
	set -e

	tag=$(git describe --tags --abbrev=0)
	mkdir -p dist
	# A draft, so nothing is public until every asset is in place.
	# Fails if the release already exists.
	gh release create "$tag" --draft --generate-notes

	for target in "aarch64-apple-darwin" "x86_64-apple-darwin"; do
		cargo +stable build --release --locked --target $target
		tarball="dist/{{ BINNAME }}-$target.tar.gz"
		# The bare binary at the top level of the archive, as the formula expects.
		tar czf "$tarball" -C "target/$target/release" {{ BINNAME }}
		shasum -a 256 "$tarball" | awk '{ print $1 }' > "$tarball.sha256"
		gh release upload "$tag" "$tarball" "$tarball.sha256"
	done
	gh release edit "$tag" --draft=false

	formula_file=$(formulaic Cargo.toml)
	mv "$formula_file" {{RELATIVE_TAP_PATH}}/Formula/
	cd {{RELATIVE_TAP_PATH}} || exit
	git add "Formula/$(basename "$formula_file")"
	git commit -m "$(basename -s .rb "$formula_file") $tag"

RESET := "\\e[0m"
BOLD := "\\e[1m"
BOLD_YELLOW := "\\e[1;33m"
BOLD_BLUE := "\\e[1;34m"
BLACK := "\\e[30m"
BLACK_BG := "\\e[40m"
RED := "\\e[31m"
RED_BG := "\\e[41m"
GREEN := "\\e[32m"
GREEN_BG := "\\e[42m"
YELLOW := "\\e[33m"
YELLOW_BG := "\\e[43"
BLUE := "\\e[34m"
BLUE_BG:= "\\e[44m"
MAGENTA := "\\e[35m"
MAGENTA_BG := "\\e[45m"
CYAN := "\\e[36m"
CYAN_BG := "\\e[46m"
WHITE := "\\e[37m"
WHITE_BG := "\\e[47m"
DEFAULT := "\\e[39m"
DEFAULT_BG := "\\e[49m"
