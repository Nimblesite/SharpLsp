#!/usr/bin/env bash
# Installs everything SharpLsp needs. Run by the dev container, the Claude
# cloud environment and the SessionStart hook, so it must be safe to rerun.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

export DOTNET_CLI_TELEMETRY_OPTOUT=1
export DOTNET_NOLOGO=1
export NODE_USE_ENV_PROXY=1

as_root() {
    if [ "$(id -u)" -eq 0 ]; then
        "$@"
    else
        sudo "$@"
    fi
}

# Pinned versions read from the repo's single sources of truth.
RUST_VERSION="$(awk -F'"' '/^channel = /{print $2; exit}' rust-toolchain.toml)"
DOTNET_10_VERSION="$(jq -r '.sdk.version' src/global.json)"
TYPEDIAGRAM_PKG="$(grep -oE 'typediagram@[0-9.]+' .github/actions/typediagram/action.yml | head -1)"
TYPEDIAGRAM_VER="${TYPEDIAGRAM_PKG#typediagram@}"
DOTNET_ROOT="${DOTNET_ROOT:-/usr/share/dotnet}"
CARGO_BIN="${CARGO_HOME:-$HOME/.cargo}/bin"
export DOTNET_ROOT
export PATH="${CARGO_BIN}:${DOTNET_ROOT}:/usr/local/bin:${PATH}"

install_apt_deps() {
    command -v apt-get >/dev/null 2>&1 || return 0
    local missing=()
    for pkg in libicu-dev libssl-dev pkg-config make jq unzip xz-utils; do
        dpkg -s "$pkg" >/dev/null 2>&1 || missing+=("$pkg")
    done
    [ "${#missing[@]}" -eq 0 ] && return 0
    export DEBIAN_FRONTEND=noninteractive
    as_root apt-get update -qq
    as_root apt-get install -y -qq --no-install-recommends "${missing[@]}" >/dev/null
}

install_rust() {
    if ! command -v rustup >/dev/null 2>&1; then
        curl -fsSL https://sh.rustup.rs | sh -s -- -y --no-modify-path \
            --profile minimal \
            --default-toolchain "$RUST_VERSION" \
            -c clippy,rustfmt,llvm-tools-preview
        return 0
    fi
    local installed
    installed="$(rustup component list --installed --toolchain "$RUST_VERSION" 2>/dev/null || true)"
    if rustc "+$RUST_VERSION" --version >/dev/null 2>&1 \
        && grep -q '^clippy' <<<"$installed" \
        && grep -q '^rustfmt' <<<"$installed" \
        && grep -q '^llvm-tools' <<<"$installed"; then
        return 0
    fi
    rustup toolchain install "$RUST_VERSION" --profile minimal -c clippy,rustfmt,llvm-tools-preview
    rustup default "$RUST_VERSION"
}

install_dotnet() {
    local sdks
    sdks="$("$DOTNET_ROOT/dotnet" --list-sdks 2>/dev/null || dotnet --list-sdks 2>/dev/null || true)"
    local need_9=1 need_10=1
    grep -q '^9\.0\.' <<<"$sdks" && need_9=0
    grep -q "^${DOTNET_10_VERSION} " <<<"$sdks" && need_10=0
    if [ "$need_9" -eq 0 ] && [ "$need_10" -eq 0 ]; then
        if [ -x "$DOTNET_ROOT/dotnet" ] && [ ! -e /usr/local/bin/dotnet ]; then
            as_root ln -sf "$DOTNET_ROOT/dotnet" /usr/local/bin/dotnet
        fi
        return 0
    fi
    local installer
    installer="$(mktemp)"
    # shellcheck disable=SC2064
    trap "rm -f '$installer'" RETURN
    curl -fsSL https://builds.dotnet.microsoft.com/dotnet/scripts/v1/dotnet-install.sh -o "$installer"
    chmod +x "$installer"
    if [ "$need_9" -eq 1 ]; then
        as_root "$installer" --channel 9.0 --install-dir "$DOTNET_ROOT" --no-path >/dev/null
    fi
    if [ "$need_10" -eq 1 ]; then
        as_root "$installer" --version "$DOTNET_10_VERSION" --install-dir "$DOTNET_ROOT" --no-path >/dev/null
    fi
    as_root ln -sf "$DOTNET_ROOT/dotnet" /usr/local/bin/dotnet
}

install_node() {
    local current_major=0
    if command -v node >/dev/null 2>&1; then
        current_major="$(node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0)"
    fi
    [ "$current_major" -ge 24 ] && return 0

    local arch
    case "$(uname -m)" in
        x86_64) arch="x64" ;;
        aarch64|arm64) arch="arm64" ;;
        *) echo "Unsupported architecture for Node.js: $(uname -m)" >&2; return 1 ;;
    esac
    local tmp sums_line sha tarball
    tmp="$(mktemp -d)"
    # shellcheck disable=SC2064
    trap "rm -rf '$tmp'" RETURN
    sums_line="$(curl -fsSL https://nodejs.org/dist/latest-v24.x/SHASUMS256.txt | grep "linux-${arch}\.tar\.xz$" | head -1)"
    sha="${sums_line%% *}"
    tarball="${sums_line##* }"
    curl -fsSL "https://nodejs.org/dist/latest-v24.x/${tarball}" -o "${tmp}/${tarball}"
    (cd "$tmp" && printf '%s  %s\n' "$sha" "$tarball" | sha256sum -c - >/dev/null)
    as_root tar -xJf "${tmp}/${tarball}" -C /usr/local --strip-components=1
}

install_typediagram() {
    if [ "$(typediagram --version 2>/dev/null || true)" = "typediagram ${TYPEDIAGRAM_VER}" ]; then
        return 0
    fi
    as_root npm install -g --no-audit --no-fund "$TYPEDIAGRAM_PKG" >/dev/null
}

install_vscode_deps() {
    local lock="src/editors/vscode/package-lock.json"
    local stamp="src/editors/vscode/node_modules/.sharplsp-lock-sha"
    local expected
    expected="$(sha256sum "$lock" | awk '{print $1}')"
    if [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$expected" ]; then
        return 0
    fi
    npm ci --prefix src/editors/vscode --no-audit --no-fund >/dev/null
    printf '%s\n' "$expected" > "$stamp"
}

restore_dotnet() {
    local tools_stamp="src/sidecars/SharpLsp.Sidecar.Common/obj/.sharplsp-dotnet-tools-sha"
    local tools_sha
    tools_sha="$(sha256sum src/sidecars/dotnet-tools.json | awk '{print $1}')"
    if [ ! -f "$tools_stamp" ] || [ "$(cat "$tools_stamp")" != "$tools_sha" ]; then
        (cd src/sidecars && dotnet tool restore --verbosity quiet >/dev/null)
        mkdir -p "$(dirname "$tools_stamp")"
        printf '%s\n' "$tools_sha" > "$tools_stamp"
    fi

    local restore_stamp="src/sidecars/SharpLsp.Sidecar.Common/obj/.sharplsp-restore-sha"
    local restore_sha
    restore_sha="$(find src/sidecars -maxdepth 2 \( -name '*.csproj' -o -name '*.fsproj' \) -print0 \
        | sort -z | xargs -0 sha256sum | sha256sum | awk '{print $1}')"
    if [ -f "$restore_stamp" ] && [ "$(cat "$restore_stamp")" = "$restore_sha" ]; then
        return 0
    fi
    dotnet restore src/sidecars/SharpLsp.Sidecars.sln --verbosity quiet >/dev/null
    mkdir -p "$(dirname "$restore_stamp")"
    printf '%s\n' "$restore_sha" > "$restore_stamp"
}

fetch_cargo() {
    local cargo_home="${CARGO_HOME:-$HOME/.cargo}"
    local stamp="${cargo_home}/.sharplsp-cargo-lock-sha"
    local expected
    expected="$(sha256sum Cargo.lock | awk '{print $1}')"
    if [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$expected" ]; then
        return 0
    fi
    cargo fetch --locked --quiet
    mkdir -p "$cargo_home"
    printf '%s\n' "$expected" > "$stamp"
}

install_verifiers() {
    SHARPLSP_DOTNET_ROOT="$DOTNET_ROOT" node src/build/verifiers/install.mjs
}

# 1. System libraries required by .NET and native Rust crates.
install_apt_deps

# 2. Core toolchains in parallel.
install_rust &
pid_rust=$!
install_dotnet &
pid_dotnet=$!
install_node &
pid_node=$!

wait "$pid_rust"
wait "$pid_dotnet"
wait "$pid_node"

# 3. Project dependencies, CLI tools, and pinned verifiers in parallel.
install_typediagram &
pid_td=$!
install_vscode_deps &
pid_vscode=$!
restore_dotnet &
pid_restore=$!
fetch_cargo &
pid_cargo=$!
install_verifiers &
pid_verifiers=$!

wait "$pid_td"
wait "$pid_vscode"
wait "$pid_restore"
wait "$pid_cargo"
wait "$pid_verifiers"

# 4. Export PATH and DOTNET_ROOT to Claude cloud sessions and interactive shells.
VERIFIER_PATHS="$(node src/build/verifiers/install.mjs --print-paths | paste -sd: -)"
EXTRA_PATH="${CARGO_BIN}:${VERIFIER_PATHS}:${DOTNET_ROOT}:/usr/local/bin"

if [ -n "${CLAUDE_ENV_FILE:-}" ]; then
    {
        printf 'export DOTNET_ROOT=%q\n' "$DOTNET_ROOT"
        printf 'export DOTNET_CLI_TELEMETRY_OPTOUT=1\n'
        printf 'export DOTNET_NOLOGO=1\n'
        printf 'export NODE_USE_ENV_PROXY=1\n'
        printf "export PATH=%q:\"\$PATH\"\n" "$EXTRA_PATH"
    } >> "$CLAUDE_ENV_FILE"
fi

if [ -d /etc/profile.d ]; then
    as_root bash -c 'cat > /etc/profile.d/sharplsp-env.sh' <<EOF
export DOTNET_ROOT="${DOTNET_ROOT}"
export DOTNET_CLI_TELEMETRY_OPTOUT=1
export DOTNET_NOLOGO=1
export NODE_USE_ENV_PROXY=1
export PATH="${CARGO_BIN}:\$HOME/.sharplsp/verifiers/bin:\$HOME/.sharplsp/verifiers/osprey:\$HOME/.sharplsp/verifiers/lean/bin:${DOTNET_ROOT}:/usr/local/bin:\$PATH"
EOF
fi
