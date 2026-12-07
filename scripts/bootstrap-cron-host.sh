#!/usr/bin/env bash
# Install daily telemetry on the Wave's placed Machine: gui-domain
# LaunchAgents on macOS, so they reach the login Keychain, and crontab lines
# elsewhere. Each schedule runs a generated wrapper around a plain lf command.
#
# Run this from the placed Machine after installing a release `lf`. The script
# reconstructs the unattended environment from host-local paths.
#
# Usage: scripts/bootstrap-cron-host.sh [wave]
#   scripts/bootstrap-cron-host.sh infrastructure
set -euo pipefail

wave="${1:-infrastructure}"
repo_root="$(git rev-parse --show-toplevel)"
main_repo="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")"
if [ "$repo_root" != "$main_repo" ]; then
  printf 'run bootstrap from the authoritative main checkout %s, not %s\n' \
    "$main_repo" "$repo_root" >&2
  exit 1
fi
cd "$repo_root"

step() { printf '\n== %s ==\n' "$1"; }

step "installed lf"
# An install replaces the binary behind this entry gate, which cron pins.
lf_bin="$HOME/.lf-machine/install/gates/1/lf"
if [ ! -x "$lf_bin" ]; then
  printf 'no installed lf at %s; run lf self install first\n' "$lf_bin" >&2
  exit 1
fi
"$lf_bin" --version
host_path="$(dirname "$lf_bin"):$PATH"

step "placed Machine"
local_machine="$("$lf_bin" machine self)"
# This is the inherited placement preference, not any existing Task's claim.
placed_machine="$("$lf_bin" --work "$wave" config explain machine.tasks --json | jq -er '
  if has("value") and .value == null then ""
  elif (.value | type) == "string" and (.value | length) > 0 then .value
  else error("expected a Machine ID or null from config explain machine.tasks") end
')"
if [ -z "$placed_machine" ]; then
  printf 'Wave %s has no Machine default; it runs on this Machine\n' "$wave"
elif [ "$placed_machine" != "$local_machine" ]; then
  printf 'Wave %s is placed on Machine %s\n' "$wave" "$placed_machine" >&2
  exit 1
else
  printf 'Wave %s is placed on this Machine\n' "$wave"
fi

lf_home="${LF_HOME:-$HOME/.lf}"
# The checks below and the job wrapper run in this one environment.
minimal_env=(
  env -i
  "HOME=$HOME"
  "USER=${USER:-}"
  "PATH=$host_path"
  "LF_HOME=$lf_home"
  "TMPDIR=${TMPDIR:-/tmp}"
  "LANG=${LANG:-C}"
)

step "unattended tool path"
"${minimal_env[@]}" sh -c '
  missing=0
  for tool in lf jq; do
    if ! command -v "$tool" >/dev/null 2>&1; then
      printf "missing: %s\n" "$tool" >&2
      missing=1
    fi
  done
  if ! command -v codex >/dev/null 2>&1 && ! command -v claude >/dev/null 2>&1; then
    printf "missing: codex or claude provider CLI\n" >&2
    missing=1
  fi
  exit "$missing"
'

step "install telemetry schedule"
log_dir="$repo_root/.lf/logs"
# Each schedule runs a generated wrapper that holds the full command: cron
# reads only 999 bytes of a command line, and the host PATH alone can exceed it.
cron_dir="$repo_root/.lf/cron"
mkdir -p "$log_dir" "$cron_dir"
cron_env="$(printf '%q ' "${minimal_env[@]}")"
wrapper="$cron_dir/$wave.telemetry-daily.sh"
log="$log_dir/telemetry-daily.log"
write_wrapper() {
  printf '#!/bin/sh\ncd %q && exec %s%q --work %q -b run standalone telemetry-daily >> %q 2>&1\n' \
    "$repo_root" "$cron_env" "$lf_bin" "$wave" "$log" >"$wrapper"
  chmod 0755 "$wrapper"
}

if [ "$(uname -s)" = Darwin ]; then
  # cron's jobs run outside the login session, where the login Keychain that
  # holds provider credentials is out of reach. A LaunchAgent in
  # the user's gui domain runs inside that session.
  uid="$(id -u)"
  agent_dir="$HOME/Library/LaunchAgents"
  mkdir -p "$agent_dir"
  xml() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g' <<<"$1"; }
  # macOS may hold `crontab -` on a permission prompt. Retire the old cron
  # entries before changing their wrapper or loading the LaunchAgent.
  if crontab -l 2>/dev/null | grep -q "# loopflow:$wave:"; then
    { crontab -l | grep -v "# loopflow:$wave:" || true; } | crontab -
    printf 'removed crontab lines # loopflow:%s:\n' "$wave"
  fi
  write_wrapper
  label="loopflow.cron.$wave.telemetry-daily"
  plist="$agent_dir/$label.plist"
  cat >"$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key>
  <array><string>/bin/sh</string><string>$(xml "$wrapper")</string></array>
  <key>StartCalendarInterval</key>
  <dict><key>Hour</key><integer>9</integer><key>Minute</key><integer>0</integer></dict>
  <key>ProcessType</key><string>Standard</string>
  <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
PLIST
  launchctl bootout "gui/$uid/$label" 2>/dev/null || true
  if ! launchctl bootstrap "gui/$uid" "$plist"; then
    printf 'could not load %s into gui/%s; log in to this Machine so its jobs reach the login Keychain\n' \
      "$label" "$uid" >&2
    exit 1
  fi
  printf 'loaded %s: daily at 09:00\n' "$label"

  run_telemetry() {
    local service="gui/$uid/$label" info code
    # Started by launchd, the run has the same session a scheduled firing has.
    launchctl kickstart -k "$service" || return 1
    while :; do
      info="$(launchctl print "$service")" || return 1
      # The job's own fields carry one tab of indent; nested ones carry more.
      code="$(sed -n 's/^[[:space:]]last exit code = \([0-9][0-9]*\)$/\1/p' <<<"$info")"
      if ! grep -q '^[[:space:]]state = running' <<<"$info"; then
        [ -n "$code" ] && return "$code"
        # A job killed by a signal reports the signal instead of an exit code.
        grep -q '^[[:space:]]last terminating signal' <<<"$info" && return 1
      fi
      sleep 5
    done
  }
else
  telemetry_line="$(printf '0 9 * * * /bin/sh %q # loopflow:%s:telemetry-daily' "$wrapper" "$wave")"
  bytes="$(printf '%s' "$telemetry_line" | wc -c)"
  if [ "$bytes" -ge 1000 ]; then
    printf 'crontab line for telemetry-daily is %d bytes; cron runs only the first 999\n' "$bytes" >&2
    exit 1
  fi
  write_wrapper
  {
    crontab -l 2>/dev/null | grep -v "# loopflow:$wave:" || true
    printf '%s\n' "$telemetry_line"
  } | crontab -
  installed="$(crontab -l | grep "# loopflow:$wave:")"
  printf '%s\n' "$installed"
  if ! grep -q "# loopflow:$wave:telemetry-daily\$" <<<"$installed"; then
    printf 'crontab is missing telemetry-daily\n' >&2
    exit 1
  fi
  run_telemetry() { /bin/sh "$wrapper"; }
fi

step "scheduled-path telemetry run"
if ! run_telemetry; then
  tail -n 40 "$log" >&2 || true
  printf '\nbootstrap installed the schedule, but the telemetry run is red; inspect the log above\n' >&2
  exit 1
fi
tail -n 20 "$log"
printf '\nbootstrap complete: this Machine runs daily telemetry for Wave %s\n' "$wave"
