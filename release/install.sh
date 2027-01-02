#!/bin/sh
set -eu

REPO="loopflowstudio/loopflow"

account_home() {
  name=$(id -un 2>/dev/null) || return 0
  case "$name" in
    ''|*[!a-zA-Z0-9._-]*) return 0 ;;
  esac
  eval "home=~$name"
  case "$home" in
    /*) printf '%s\n' "$home" ;;
  esac
}

physical_dir() {
  (CDPATH='' cd -P -- "$1" 2>/dev/null && pwd -P) || printf '%s\n' "$1"
}

resolve_install_dir() {
  if [ -n "${LF_INSTALL_DIR:-}" ]; then
    echo "$LF_INSTALL_DIR"
    return
  fi

  if [ -n "$private_bin" ]; then
    printf '%s\n' "$private_bin"
    return
  fi

  if command -v lf >/dev/null 2>&1; then
    lf_path="$(command -v lf)"
    lf_dir="$(dirname "$lf_path")"
    case "$lf_dir" in
      "$home/.lf/bin"|"$home/.local/bin")
        echo "$lf_dir"
        return
        ;;
    esac
  fi

  printf '%s\n' "$home/.local/bin"
}

# Follow the public entry without requiring readlink -f (absent on older Macs).
linked_app() {
  entry="$install_dir/lf"
  links=0
  while [ -L "$entry" ]; do
    links=$((links + 1))
    [ "$links" -le 40 ] || return 0
    link=$(readlink "$entry") || return 0
    case "$link" in
      /*) entry="$link" ;;
      *) entry="$(dirname "$entry")/$link" ;;
    esac
  done
  [ -e "$entry" ] || return 0
  directory=$(cd -P "$(dirname "$entry")" && pwd) || return 0
  case "$directory/$(basename "$entry")" in
    */Loopflow.app/Contents/MacOS/lf) printf '%s\n' "${directory%/Contents/MacOS}" ;;
  esac
}

detect_target() {
  os=$(uname -s)
  arch=$(uname -m)
  case "$os" in
    Darwin)
      case "$arch" in
        arm64|aarch64) echo "aarch64-apple-darwin" ;;
        x86_64) echo "x86_64-apple-darwin" ;;
        *) echo "Unsupported architecture: $arch" >&2; exit 1 ;;
      esac ;;
    Linux)
      case "$arch" in
        aarch64) echo "aarch64-unknown-linux-gnu" ;;
        x86_64) echo "x86_64-unknown-linux-gnu" ;;
        *) echo "Unsupported architecture: $arch" >&2; exit 1 ;;
      esac ;;
    *) echo "Unsupported OS: $os" >&2; exit 1 ;;
  esac
}

recorded_stream() {
  if [ -f "$stream_config" ]; then
    sed -n 's/^stream:[[:space:]]*\([a-z]*\).*/\1/p' "$stream_config" | head -n 1
  fi
}

record_stream() {
  mkdir -p "$lf_home"
  config_stage=$(mktemp -d "$lf_home/.install.XXXXXX")
  config_source=/dev/null
  if [ -f "$stream_config" ]; then
    config_source="$stream_config"
  fi
  (umask 077; awk -v stream="$1" '
    /^stream:/ { print "stream: " stream; found = 1; next }
    { print }
    END { if (!found) print "stream: " stream }
  ' "$config_source" > "$config_stage/config.yaml")
  mv -f "$config_stage/config.yaml" "$lf_home/"
}

check_candidate() {
  if ! preview=$("$src" install preflight --json); then
    printf '%s\n' "$preview" >&2
    echo "Promotion preflight refused for $tag" >&2
    return 1
  fi

  # v0.16.0 reports the same unknown tail earlier builds called behind as current.
  printf '%s\n' "$preview" | awk -v tag="$tag" '
    function field(key, line) {
      sub(".*\"" key "\"[[:space:]]*:[[:space:]]*\"", "", line)
      sub(/".*/, "", line)
      return line
    }
    /"latest_known_migration"[[:space:]]*:/ { known = field("latest_known_migration", $0) }
    /"compatibility"[[:space:]]*:[[:space:]]*\{/ {
      sub(/^.*"compatibility"[[:space:]]*:[[:space:]]*\{/, "")
      sub(/\}.*/, "")
      kind = field("kind", $0)
      frontier = field(kind == "behind" ? "applied_frontier" : "frontier", $0)
      if (kind == "behind" || ((kind == "current" || kind == "exact") && known != frontier)) {
        printf "Cannot install %s: store is at %s, candidate knows through %s\n", tag, frontier, known
        exit 1
      }
    }
  ' >&2
}

report_replacement() {
  installed_entry="$home/.local/bin/lf"
  if [ ! -x "$installed_entry" ]; then
    installed_entry="$dst"
  fi
  [ -x "$installed_entry" ] || return 0
  installed=$("$installed_entry" --version) || return 0
  candidate=$("$src" --version) || return 0
  case "$installed:$candidate" in
    "lf "*:"lf "*)
      if [ "$installed" != "$candidate" ]; then
        printf 'replacing %s with %s\n' "${installed#lf }" "${candidate#lf }"
      fi ;;
  esac
}

main() {
  target=$(detect_target)
  version=""
  channel=""
  cli_only="${LF_INSTALL_CLI_ONLY:-0}"
  hold="${LF_INSTALL_HOLD:-0}"

  usage() {
    echo "Usage: install.sh [--channel stable|preview] [--version <X>] [--cli-only] [--hold] [VERSION]" >&2
  }

  while [ $# -gt 0 ]; do
    case "$1" in
      --version)
        if [ $# -lt 2 ]; then
          echo "--version requires a value" >&2
          usage
          exit 1
        fi
        version="$2"
        shift 2
        ;;
      --version=)
        echo "--version requires a value" >&2
        usage
        exit 1
        ;;
      --version=*) version="${1#--version=}"; shift ;;
      --channel)
        if [ $# -lt 2 ]; then
          echo "--channel requires a value" >&2
          usage
          exit 1
        fi
        channel="$2"
        shift 2
        ;;
      --channel=*) channel="${1#--channel=}"; shift ;;
      --cli-only) cli_only="1"; shift ;;
      --hold) hold=1; shift ;;
      -*) echo "Unknown option: $1" >&2; usage; exit 1 ;;
      *) version="$1"; shift ;;
    esac
  done

  account=$(account_home)
  home=${HOME:-$account}
  private_bin=""
  lf_home=${LF_HOME:-$home/.lf}
  if [ -n "$account" ]; then
    account=$(physical_dir "$account")
    if [ "$(physical_dir "$lf_home")" != "$(physical_dir "$account/.lf")" ]; then
      private_bin="$lf_home/bin"
    fi
    if [ "$(physical_dir "$home")" != "$account" ]; then
      # An inherited main LF_HOME must follow the alternate HOME.
      if [ -z "$private_bin" ]; then lf_home="$home/.lf"; fi
      private_bin="$home/.local/bin"
    fi
  elif [ -n "${LF_HOME:-}" ]; then
    private_bin="$lf_home/bin"
  else
    : "${home:?Set HOME to the installation home}"
  fi
  case "$hold" in
    0|1) ;;
    *) echo "LF_INSTALL_HOLD must be 0 or 1" >&2; exit 1 ;;
  esac
  if [ "$hold" = 1 ] && [ -n "$private_bin" ]; then
    echo "Private installs only copy the CLI. Use lf server hold in the selected Home." >&2
    exit 1
  fi
  stream_config="$lf_home/config.yaml"
  install_dir="$(resolve_install_dir)"

  if [ -n "$version" ] && [ -n "$channel" ]; then
    echo "Pass --channel or --version, not both" >&2
    usage
    exit 1
  fi
  stream="$channel"
  if [ -z "$version" ] && [ -z "$stream" ]; then
    stream="$(recorded_stream)"
    stream="${stream:-stable}"
  fi

  if [ -z "$version" ]; then
    case "$stream" in
      stable)
        # Asset downloads end at a CDN URL that no longer contains the release tag.
        if ! release_url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest"); then
          echo "Download failed: stable release lookup" >&2
          exit 1
        fi
        case "$release_url" in
          "https://github.com/$REPO/releases/tag/v"*)
            tag="${release_url##*/}"
            ;;
          *)
            echo "Stable release did not resolve to a pinned tag" >&2
            exit 1
            ;;
        esac
        ;;
      preview)
        if ! releases=$(curl -fsSL "https://api.github.com/repos/$REPO/releases?per_page=20"); then
          echo "Download failed: preview release lookup" >&2
          exit 1
        fi
        tag=$(printf '%s\n' "$releases" | tr ',' '\n' | awk '
          { sub(/^[[:space:]]*\[?[[:space:]]*\{?[[:space:]]*/, "") }
          /^[[:space:]]*"tag_name":/ {
            sub(/^[[:space:]]*"tag_name":[[:space:]]*"/, "")
            sub(/".*/, "")
            candidate = $0; draft = 1
          }
          /^[[:space:]]*"draft":[[:space:]]*false/ { draft = 0 }
          /^[[:space:]]*"published_at":[[:space:]]*"/ {
            sub(/^[[:space:]]*"published_at":[[:space:]]*"/, "")
            sub(/".*/, "")
            if (!draft && candidate != "" && $0 > latest) {
              latest = $0; tag = candidate
            }
            candidate = ""
          }
          END { print tag }
        ')
        if [ -z "$tag" ]; then
          echo "No published release found for the preview stream" >&2
          exit 1
        fi
        ;;
      dev)
        echo "dev builds come from CI and need gh auth; install a release, then run \`lf install --dev\`" >&2
        exit 1
        ;;
      *)
        echo "Unknown channel: $stream (choose stable or preview)" >&2
        usage
        exit 1
        ;;
    esac
  else
    case "$version" in
      v*) tag="$version" ;;
      *) tag="v$version" ;;
    esac
  fi
  release_base="https://github.com/$REPO/releases/download/$tag"
  manifest_url="$release_base/SHA256SUMS"

  echo "Installing lf ($target)..."
  mkdir -p "$install_dir"

  if [ -n "$private_bin" ]; then
    tmpdir=$(mktemp -d "$install_dir/.install.XXXXXX")
  else
    tmpdir=$(mktemp -d)
  fi
  config_stage=""
  mounted="0"
  cleanup() {
    if [ "$mounted" = "1" ]; then
      hdiutil detach "$tmpdir/mount" >/dev/null 2>&1 || true
    fi
    rm -rf "$tmpdir"
    if [ -n "$config_stage" ]; then
      rm -rf "$config_stage"
    fi
  }
  trap cleanup EXIT INT TERM

  manifest="$tmpdir/SHA256SUMS"
  if ! curl -fsSL -o "$manifest" "$manifest_url"; then
    echo "Download failed: $manifest_url" >&2
    echo "No release found for version '$version' ($target)." >&2
    exit 1
  fi

  verify_asset() {
    asset_name="$1"
    asset_path="$2"
    expected=$(awk -v name="$asset_name" '$2 == name || $2 == "*" name { print $1; exit }' "$manifest")
    if [ -z "$expected" ]; then
      echo "SHA256SUMS does not name $asset_name" >&2
      exit 1
    fi
    if command -v shasum >/dev/null 2>&1; then
      actual=$(shasum -a 256 "$asset_path" | awk '{ print $1 }')
    elif command -v sha256sum >/dev/null 2>&1; then
      actual=$(sha256sum "$asset_path" | awk '{ print $1 }')
    else
      echo "Neither shasum nor sha256sum is available" >&2
      exit 1
    fi
    if [ "$actual" != "$expected" ]; then
      echo "Digest mismatch for $asset_name" >&2
      exit 1
    fi
  }

  download_asset() {
    printf 'Downloading %s…\n' "${1##*/}" >&2
    if [ -t 2 ]; then
      curl -fL --progress-bar -o "$2" "$1"
    else
      curl -fsSL -o "$2" "$1"
    fi
  }

  archive_name="lf-$target.tar.gz"
  url="$release_base/$archive_name"
  tarball="$tmpdir/$archive_name"
  if ! download_asset "$url" "$tarball"; then
    echo "Download failed: $url" >&2
    echo "No release found for version '$version' ($target)." >&2
    exit 1
  fi
  verify_asset "$archive_name" "$tarball"
  tar -xzf "$tarball" -C "$tmpdir"

  src="$tmpdir/lf"
  dst="$install_dir/lf"
  chmod +x "$src"
  if [ -n "$private_bin" ]; then
    # Replace the entry itself, including an existing link into an app bundle.
    mv -f "$src" "$install_dir/"
  else
    promote_candidate
  fi

  if [ -n "$channel" ]; then
    record_stream "$channel"
    echo "Following $channel (recorded in $stream_config)"
  fi
  if [ -n "$private_bin" ]; then
    echo "Installed to $dst"
    echo "Run it with LF_HOME=$lf_home"
    return
  fi

  # lf keeps itself current on the recorded stream (daily unless rescheduled).
  if ! LF_INSTALL_DIR="$install_dir" "$dst" install schedule; then
    echo "warning: automatic updates are not scheduled; run \`lf install schedule\`" >&2
  fi
  echo "Installed to $dst"

  case ":$PATH:" in
    *":$install_dir:"*) ;;
    *) echo "Add to PATH: export PATH=\"$install_dir:\$PATH\"" ;;
  esac
}

promote_candidate() {
  check_candidate
  # Published older candidates require a receipt id and recover during promotion.
  # New candidates can finish that switch before destination discovery as well.
  if [ "$hold" = 0 ] && ! "$src" install recover-switch --help | grep -q '^Usage:.*--switch'; then
    "$src" install recover-switch
  fi
  report_replacement
  set -- install promote --cli-target "$dst"
  if [ "$hold" = 1 ]; then
    # An older candidate must reject the flag before it can migrate the store.
    set -- "$@" --hold
  fi
  existing_app=$(linked_app)
  applications_dir="${LF_APPLICATIONS_DIR:-${existing_app%/Loopflow.app}}"
  applications_dir="${applications_dir:-/Applications}"
  # CLI-only skips initial app setup; it cannot split an existing installation.
  if [ "$(uname -s)" = "Darwin" ] && { [ "$cli_only" != "1" ] || [ -n "$existing_app" ] || [ -e "$applications_dir/Loopflow.app" ]; }; then
    if [ ! -d "$applications_dir" ] || [ ! -w "$applications_dir" ]; then
      echo "Application target is not writable: $applications_dir (CLI-only skips the app only when none is installed)" >&2
      exit 1
    fi
    if [ "$cli_only" = "1" ]; then
      echo "Loopflow.app is part of this install; updating it too"
    fi
    dmg_name="Loopflow.dmg"
    dmg="$tmpdir/$dmg_name"
    if ! download_asset "$release_base/$dmg_name" "$dmg"; then
      echo "Download failed: $release_base/$dmg_name" >&2
      exit 1
    fi
    verify_asset "$dmg_name" "$dmg"
    hdiutil verify "$dmg" >/dev/null
    mkdir "$tmpdir/mount"
    hdiutil attach "$dmg" -nobrowse -readonly -mountpoint "$tmpdir/mount" >/dev/null
    mounted="1"
    app_source="$tmpdir/mount/Loopflow.app"
    if [ ! -d "$app_source" ]; then
      echo "Loopflow.dmg does not contain Loopflow.app" >&2
      exit 1
    fi
    codesign --verify --deep --strict "$app_source"
    spctl --assess --type execute "$app_source"
    set -- "$@" --app-source "$app_source" \
      --app-target "$applications_dir/Loopflow.app" \
      --legacy-app-target "$applications_dir/Concerto.app"
  fi
  "$src" "$@" --sync-skills
}

main "$@"
