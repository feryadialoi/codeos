#!/bin/sh
# Install CodeOS, the code editor for the terminal.
#
#   curl -fsSL https://raw.githubusercontent.com/feryadialoi/codeos/main/install.sh | sh
#
# Downloads the latest prebuilt binary for this machine and checks its SHA-256 sum. With
# --build, or on a machine with no prebuilt binary, it downloads the source archive of main
# (no git clone) and builds it with cargo.

set -eu

REPO="https://github.com/feryadialoi/codeos"
DIR="${CODEOS_INSTALL_DIR:-$HOME/.local/bin}"
BUILD=0
SKILL=1
MCP=1
# The skills/ folder of what was installed (the release, or the source built).
SKILLS_FROM=""

usage() {
    cat <<'USAGE'
Install CodeOS, the code editor for the terminal.

  curl -fsSL https://raw.githubusercontent.com/feryadialoi/codeos/main/install.sh | sh
  curl -fsSL .../install.sh | sh -s -- --build        build main from source with cargo
  curl -fsSL .../install.sh | sh -s -- --dir DIR      install into DIR (default ~/.local/bin)
  curl -fsSL .../install.sh | sh -s -- --no-skill     leave out the agent skills
  curl -fsSL .../install.sh | sh -s -- --no-mcp       don't register the MCP server

The agent skills: Claude Code gets them as the plugin codeos@codeos (from the marketplace
feryadialoi/codeos), and Codex, agy, opencode and pi in ~/.agents/skills when ~/.agents
exists. The MCP server (codeos mcp) is registered with each
agent found: claude, codex, agy, opencode, pi.

CODEOS_INSTALL_DIR sets the folder too.
USAGE
}

while [ $# -gt 0 ]; do
    case "$1" in
        --build) BUILD=1 ;;
        --no-skill) SKILL=0 ;;
        --no-mcp) MCP=0 ;;
        --dir) shift; DIR="${1:?--dir needs a folder}" ;;
        -h|--help) usage; exit 0 ;;
        *) echo "codeos install: unknown option $1" >&2; exit 2 ;;
    esac
    shift
done

say() { printf '%s\n' "$*"; }
die() { printf 'codeos install: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null 2>&1 || die "curl is needed"
command -v tar >/dev/null 2>&1 || die "tar is needed"

# The release target of this machine, or nothing when no binary is built for it.
target() {
    case "$(uname -s)-$(uname -m)" in
        Darwin-arm64) echo aarch64-apple-darwin ;;
        Darwin-x86_64) echo x86_64-apple-darwin ;;
        Linux-x86_64) echo x86_64-unknown-linux-musl ;;
        Linux-aarch64|Linux-arm64) echo aarch64-unknown-linux-musl ;;
    esac
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM

# Puts the file $1 at $DIR/codeos through a rename, so a running copy keeps its old file.
place() {
    mkdir -p "$DIR"
    cp "$1" "$DIR/codeos.new" && chmod 755 "$DIR/codeos.new" && mv -f "$DIR/codeos.new" "$DIR/codeos"
}

# The newest release's binary for target $1. A release is published once Linux is built and its
# Mac binaries follow when a macOS runner is free, so for a few minutes the newest release may
# have none for this machine: then the release before it is the newest that has one. Releases
# are listed newest first. Without the API (rate limited, offline) it is the latest release's.
asset_url() {
    api="https://api.github.com/repos/${REPO#https://github.com/}/releases?per_page=10"
    found=$(curl -fsSL "$api" 2>/dev/null | grep -o "\"browser_download_url\": *\"[^\"]*/codeos-$1\.tar\.gz\"" | head -n 1 | sed 's/.*"\(http[^"]*\)"$/\1/')
    if [ -n "$found" ]; then echo "$found"; else echo "$REPO/releases/latest/download/codeos-$1.tar.gz"; fi
}

# The newest release binary for this machine, checked against its sum. Fails, changing
# nothing, when there is none or it does not match.
download() {
    t=$(target)
    url=$(asset_url "$t")
    say "downloading $url"
    if ! curl -fsSL "$url" -o "$TMP/release.tar.gz" 2>/dev/null || ! curl -fsSL "$url.sha256" -o "$TMP/sum" 2>/dev/null; then
        say "no release has a codeos-$t binary yet (its build may still be running)"
        return 1
    fi
    [ "$(sha256 "$TMP/release.tar.gz")" = "$(cut -d' ' -f1 < "$TMP/sum")" ] || { say "checksum mismatch, not installing it"; return 1; }
    tar -xzf "$TMP/release.tar.gz" -C "$TMP"
    place "$TMP/codeos"
    SKILLS_FROM="$TMP/skills"
}

# Builds main from its source archive (a tarball, not a git clone).
build() {
    command -v cargo >/dev/null 2>&1 || die "cargo is needed to build: install Rust from https://rustup.rs"
    url="$REPO/archive/refs/heads/main.tar.gz"
    say "downloading $url"
    curl -fsSL "$url" -o "$TMP/src.tar.gz" || die "download failed"
    mkdir -p "$TMP/src"
    tar -xzf "$TMP/src.tar.gz" -C "$TMP/src" --strip-components 1
    say "building"
    CARGO_INCREMENTAL=0 cargo build --locked --release --manifest-path "$TMP/src/Cargo.toml" --target-dir "$TMP/target"
    place "$TMP/target/release/codeos"
    SKILLS_FROM="$TMP/src/skills"
}

# Builds only when asked, or on a machine no binary is made for. A release whose binary for
# this machine is not up yet installs nothing: compiling on every machine is not the answer.
if [ "$BUILD" = 1 ]; then
    build
elif [ -z "$(target)" ]; then
    say "no prebuilt binary for $(uname -s) $(uname -m), building from source"
    build
elif ! download; then
    die "nothing installed; try again in a few minutes (or --build to compile it here)"
fi

say "installed $DIR/codeos ($("$DIR/codeos" --version))"
# Settings: config.toml with every setting commented at its default, or an old one brought up
# to it (yours kept); a current one is left alone.
"$DIR/codeos" config init 2>/dev/null | sed 's/^/settings: /' || true
# The agent skills, for the agents found.
install_skills() {
    [ -d "$SKILLS_FROM" ] || return 0
    if command -v claude >/dev/null 2>&1; then
        claude plugin marketplace add feryadialoi/codeos >/dev/null 2>&1 || true
        if claude plugin install codeos@codeos >/dev/null 2>&1 || claude plugin update codeos@codeos >/dev/null 2>&1; then
            say "skills: Claude Code plugin codeos@codeos"
            # Copies an older CodeOS wrote; the plugin has them now.
            for s in "$SKILLS_FROM"/*/; do
                n=$(basename "$s")
                f="$HOME/.claude/skills/$n/SKILL.md"
                if [ -f "$f" ] && grep -q "^name: $n\$" "$f"; then rm -rf "$HOME/.claude/skills/$n"; fi
            done
        else
            say "skills: could not install the Claude Code plugin; in Claude Code run /plugin install codeos --marketplace feryadialoi/codeos"
        fi
    fi
    if [ -d "$HOME/.agents" ]; then
        mkdir -p "$HOME/.agents/skills"
        for s in "$SKILLS_FROM"/*/; do
            n=$(basename "$s")
            rm -rf "$HOME/.agents/skills/$n" && cp -R "$s" "$HOME/.agents/skills/$n"
        done
        say "skills: $HOME/.agents/skills (Codex, agy, opencode, pi)"
    fi
}
if [ "$SKILL" = 1 ]; then
    install_skills
fi
# The MCP server, with each agent found; an older binary without it is fine.
if [ "$MCP" = 1 ]; then
    "$DIR/codeos" mcp install 2>/dev/null | sed 's/^/MCP server, /' || true
fi
case ":$PATH:" in
    *":$DIR:"*) ;;
    *) say "note: $DIR is not on PATH; add it, for example: export PATH=\"$DIR:\$PATH\"" ;;
esac
