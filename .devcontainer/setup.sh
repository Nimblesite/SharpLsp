#!/usr/bin/env bash
# Installs everything SharpLsp needs. Run by the dev container, Claude's cloud
# (environment and SessionStart hook), Google Antigravity's cloud
# (.agents/environment.json) and Codex Cloud, so it must be safe to rerun.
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
    for pkg in git-lfs libicu-dev libssl-dev pkg-config make jq strace unzip xz-utils; do
        dpkg -s "$pkg" >/dev/null 2>&1 || missing+=("$pkg")
    done
    [ "${#missing[@]}" -eq 0 ] && return 0
    as_root apt-get update -qq
    as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
        -o Dpkg::Options::=--force-confdef \
        -o Dpkg::Options::=--force-confold \
        --no-install-recommends "${missing[@]}" >/dev/null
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
    # The dev container's npm belongs to its user, and sudo cannot find it.
    if [ -w "$(npm prefix -g)" ]; then
        npm install -g --no-audit --no-fund "$TYPEDIAGRAM_PKG" >/dev/null
    else
        as_root env "PATH=$PATH" "$(command -v npm)" install -g --no-audit --no-fund "$TYPEDIAGRAM_PKG" >/dev/null
    fi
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

# One prebuilt cargo subcommand: <name> <version> <GitHub release download path> <SHA-256>.
install_cargo_tool() {
    local name="$1" version="$2" path="$3" sha="$4" tmp bin
    grep -qF "$version" <<<"$("$CARGO_BIN/$name" "${name#cargo-}" --version 2>/dev/null || true)" && return 0
    tmp="$(mktemp -d)"
    curl -fsSL --retry 3 "https://github.com/${path}" -o "$tmp/tool.tgz"
    printf '%s  %s\n' "$sha" "$tmp/tool.tgz" | sha256sum -c - >/dev/null
    tar -xzf "$tmp/tool.tgz" -C "$tmp"
    bin="$(find "$tmp" -type f -name "$name")"
    if mkdir -p "$CARGO_BIN" 2>/dev/null && [ -w "$CARGO_BIN" ]; then
        install -m 755 "$bin" "$CARGO_BIN/$name"
    else
        as_root mkdir -p "$CARGO_BIN"
        as_root install -m 755 "$bin" "$CARGO_BIN/$name"
    fi
    rm -rf "$tmp"
}

# What `make test` and `make audit` run, pinned by SHA-256.
install_cargo_tools() {
    local arch cov nextest audit
    arch="$(uname -m)"
    case "$arch" in
        x86_64)
            cov=d01fe75620737e7319bedcee93cd3a44d312ed0c0702cff6d4ea3e1a1f98b482
            nextest=4168dffaa1d41dd9490c7027e4f59fe654d0a139cebcc96bf418d42c7c4b0e31
            audit=b77993532b253fcbf550996d7716465ec3d734d4e74e7f87bfb65a19add0fb59 ;;
        aarch64)
            cov=ec696360f94e7fca7ab941f4ac234edb5e6172c3132eff7fd6458b240f8d22b9
            nextest=991bd6d0abb41769429936b95e3ae3f925e61a6098cc205d73aca3b1bffabe80
            audit=00eff3158429b9629abe8748e971f29f99ee53d4cff54a25072cbb15167bdda8 ;;
        *) echo "Unsupported architecture for the cargo tools: $arch" >&2; return 1 ;;
    esac
    local target="${arch}-unknown-linux-gnu"
    install_cargo_tool cargo-llvm-cov 0.9.4 "taiki-e/cargo-llvm-cov/releases/download/v0.9.4/cargo-llvm-cov-${target}.tar.gz" "$cov"
    install_cargo_tool cargo-nextest 0.9.154 "nextest-rs/nextest/releases/download/cargo-nextest-0.9.154/cargo-nextest-0.9.154-${target}.tar.gz" "$nextest"
    install_cargo_tool cargo-audit 0.23.0 "rustsec/rustsec/releases/download/cargo-audit%2Fv0.23.0/cargo-audit-${target}-v0.23.0.tgz" "$audit"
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
install_cargo_tools &
pid_cargo_tools=$!
install_verifiers &
pid_verifiers=$!

wait "$pid_td"
wait "$pid_vscode"
wait "$pid_restore"
wait "$pid_cargo"
wait "$pid_cargo_tools"
wait "$pid_verifiers"

# 4. Maven Central answers cloud machines with 429. Ask Google's mirror of it instead,
# also wherever a build names Central itself: a version range asks every repository.
mkdir -p "$HOME/.gradle/init.d"
cat > "$HOME/.gradle/init.d/sharplsp-maven-mirror.gradle" <<'EOF'
def mirror = { repositories ->
    repositories.maven { url = 'https://maven-central.storage-download.googleapis.com/maven2/' }
    repositories.withType(MavenArtifactRepository).configureEach { repository ->
        if (repository.url?.host in ['repo.maven.apache.org', 'repo1.maven.org']) {
            repository.url = 'https://maven-central.storage-download.googleapis.com/maven2/'
        }
    }
}
beforeSettings { settings ->
    mirror(settings.pluginManagement.repositories)
    settings.pluginManagement.repositories.gradlePluginPortal()
}
allprojects {
    mirror(buildscript.repositories)
    mirror(repositories)
}
EOF

# 5. One environment for every shell. Login shells read profile.d, Codex and
# Antigravity read ~/.bashrc, Claude reads CLAUDE_ENV_FILE.
ENV_FILE=/etc/profile.d/sharplsp-env.sh
as_root mkdir -p "$(dirname "$ENV_FILE")"
as_root tee "$ENV_FILE" >/dev/null <<EOF
export DOTNET_ROOT="${DOTNET_ROOT}"
export DOTNET_CLI_TELEMETRY_OPTOUT=1
export DOTNET_NOLOGO=1
export NODE_USE_ENV_PROXY=1
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export PATH="${CARGO_BIN}:${DOTNET_ROOT}:/usr/local/bin:\$PATH"
EOF
as_root chmod 644 "$ENV_FILE"

HOOK=". $ENV_FILE"
[ -z "${CLAUDE_ENV_FILE:-}" ] || printf '%s\n' "$HOOK" >> "$CLAUDE_ENV_FILE"
# First line: the stock ~/.bashrc returns early in a shell that isn't interactive.
if ! grep -qxF "$HOOK" "$HOME/.bashrc" 2>/dev/null; then
    { printf '%s\n' "$HOOK"; cat "$HOME/.bashrc" 2>/dev/null || true; } > "$HOME/.bashrc.new"
    mv "$HOME/.bashrc.new" "$HOME/.bashrc"
    as_root chmod 0644 /etc/profile.d/sharplsp-env.sh
    for rc in "$HOME/.bashrc" "$HOME/.profile"; do
        hook="[ -f /etc/profile.d/sharplsp-env.sh ] && . /etc/profile.d/sharplsp-env.sh"
        if [ ! -f "$rc" ] || ! grep -Fqx "$hook" "$rc"; then
            { printf '%s\n' "$hook"; [ -f "$rc" ] && cat "$rc"; } > "$rc.tmp" && mv "$rc.tmp" "$rc"
        fi
    done
    grep -Eq '^BASH_ENV=' /etc/environment 2>/dev/null ||
        printf 'BASH_ENV=/etc/profile.d/sharplsp-env.sh\n' | as_root tee -a /etc/environment >/dev/null
    for kv in "DOTNET_ROOT=${DOTNET_ROOT}" "CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}" "RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}"; do
        key="${kv%%=*}"
        grep -Fqx "$kv" /etc/environment 2>/dev/null || { as_root sed -i "/^${key}=/d" /etc/environment 2>/dev/null || true; printf '%s\n' "$kv" | as_root tee -a /etc/environment >/dev/null; }
    done
    IFS=: read -ra path_dirs <<< "$EXTRA_PATH"
    for dir in "${path_dirs[@]}"; do
        [ "$dir" != /usr/local/bin ] && [ -d "$dir" ] || continue
        for bin in "$dir"/*; do
            [ -f "$bin" ] && [ -x "$bin" ] || continue
            as_root ln -sfn "$bin" "/usr/local/bin/$(basename "$bin")"
        done
    done
fi

# Linked, so a shell that reads none of those files still finds them. Lean's own
# folder stays off PATH: it holds a clang that would hide the system's.
VERIFIERS="$HOME/.sharplsp/verifiers"
for tool in "$CARGO_BIN"/* "$VERIFIERS"/bin/* "$VERIFIERS"/lean/bin/{lean,lake} "$VERIFIERS"/osprey/osprey; do
    link="/usr/local/bin/$(basename "$tool")"
    [ ! -x "$tool" ] || [ "$(readlink "$link" || true)" = "$tool" ] || as_root ln -sfn "$tool" "$link"
done
