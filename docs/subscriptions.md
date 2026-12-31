---
layout: default
title: Native authentication
---

# Native authentication

Sign in with each provider's own CLI, then run work through Loopflow:

```bash
lf machine auth login claude    # runs Claude Code's own sign-in (shortcut: `lf login`)
lf -a claude implement

lf machine auth login codex     # runs Codex's own sign-in
lf -a codex implement
```

Signing in with `claude` or `codex login` yourself works the same.

Each launch uses the native client's authentication on the Machine where it
runs. Claude Code and Codex own login, logout, token refresh, and subscription
limits (their API-key configurations work too). Loopflow never polls quotas,
switches logins behind your back, or proxies your API traffic.

## Homes and conversation history

Claude uses `~/.claude` (or `CLAUDE_CONFIG_DIR`); Codex uses `~/.codex` (or
`CODEX_HOME`). Changing your native login applies to subsequent launches.
`lf resume <session-id>` keeps the native conversation ID without copying
credentials, and reports missing history instead of starting a blank chat.

## When a provider refuses work

```bash
lf set --global agents claude,codex
lf run LOO-12
lf work show LOO-12
#   implement is waiting to retry claude until 8:14 AM: provider_credential_invalidated: token_invalidated. It goes on by itself.
```

When headless work moves to the next agent, it prints the provider's error and
records the actual model and fallback reason on the Session. Switching harnesses
starts the new conversation with a plain log of the work so far; same-provider
Claude fallbacks reuse the native thread if it already started. See
[Keep going when a provider runs out](config.md#keep-going-when-a-provider-runs-out).

| Situation | What Loopflow does |
|---|---|
| Flow step, with or without a Task | Follows configured model/harness fallbacks |
| Other headless work (`lf -b <skill>`, commit/PR copy, sync conflicts) | Follows fallbacks immediately and stops when the order runs out |
| Interactive, with or without a Task | Keeps the thread and refusal visible; wait for your retry or `lf -a <harness> resume` |
| Explicit pin (`-a` or `agent:`) | Keeps the harness: bare `claude` walks Claude's ladder downward (`fable → opus → sonnet → haiku`); a named model (`claude:fable`, `claude:opus`) pins that exact model with no fallback and stops with pin-specific advice |
| Preferred model (`default_agent:`) | Leads `agents` without pinning; with no `agents` list, a Claude preference implies the rungs below it (`fable → opus → sonnet → haiku`) |
| Transient failure handled by Loopflow (rate limit, overload, temporary capacity, 5xx, disconnect, startup timeout) | Retries the same agent 4 times (2 s, 5 s, 15 s, 30 s), then follows fallbacks without entering the usage-limit wait |
| Model usage limit (`provider_model_usage_limit`, e.g. Claude Fable limit or Antigravity per-model quota) | Skips the 1m/5m login-refresh wait and moves immediately to the next model or provider; if pinned or the order runs out, a Flow step enters the 5, 15, 30, then 60-minute usage-limit waits and other headless commands stop |
| Flow step refused on an account-wide usage limit or revoked login | Waits 1, then 5 minutes and retries the same agent in a fresh process with the Machine's current login (resuming the thread if started), once per provider; then follows fallbacks |
| Flow step's order exhausted on an account-wide or model usage limit | Waits 5, 15, 30, then 60 minutes, retrying from the first entry after each; then stops with the error |
| Revoked or missing login (once retries are spent, or when signed out before launch) | Skips that provider's remaining models (for Pi and OpenCode, the same upstream provider) and tries the next provider, or stops with sign-in instructions; a missing login never waits |
| Configured harness missing or unsigned-in on this Machine | Falls back to the first usable configured fallback, then a usable installed native harness; explicit `-a` and established threads keep their harness |
| No usable harness or login on this Machine | Reports which executables or logins are missing and stops recovery until inputs change (no backoff retry loop) |

Before selecting a new conversation or worker, Loopflow checks each candidate's
executable. For Claude and Codex it also asks the native client for its login
status. Other clients handle model-specific authentication when they start.

Every retry after a wait starts a fresh provider process using whatever native
login is active on the Machine, so switching accounts, signing in, or renewing
usage picks up automatically: the 1- and 5-minute refusal waits retry the same
agent, and each 5–60 minute wait restarts at the first entry of `agents`.
`lf work show <ID>` shows the wait on the Machine running the Work.

## Sign in on any Machine

Claude reaches other Machines as a token you forward; Codex signs in on each
Machine.

```bash
claude setup-token                                     # here: prints a long-lived token
doppler secrets set CLAUDE_CODE_OAUTH_TOKEN > /dev/null  # paste it at the prompt
lf set --global forward.env '[CLAUDE_CODE_OAUTH_TOKEN]'
lf --machine mini -a claude implement

lf machine auth login codex mini
#   Approve Codex for mini in Chrome (Work) with code ABCD-1234
#   mini: Codex signed in (ChatGPT)
lf --machine mini -a codex implement
```

**Claude.** Every remote launch sets `CLAUDE_CODE_OAUTH_TOKEN` on the
destination from this Machine's environment, else Doppler, and Claude signs in
with it for that run ([per-run secrets](#per-run-secrets)). The destination
keeps no Claude login of its own, and nothing is written there. The token is a
`claude setup-token`: Claude mints it, and you renew it the same way when it
expires. `lf machine auth login claude` with no Machine runs `claude auth login`
here; naming another Machine refuses:

```
Claude reaches mini as a forwarded token: run `claude setup-token`, store it with `doppler secrets set CLAUDE_CODE_OAUTH_TOKEN`, and add CLAUDE_CODE_OAUTH_TOKEN to `forward.env`
```

**Codex.** `lf machine auth login codex [<machine>…]` runs `codex login
--device-auth` on each named Machine, or on this one when none is named, and
opens its approval page here; you approve with the code it prints, within 15
minutes. Each Machine ends up with its own login, written and refreshed by the
unmodified client, and no credential crosses the network. Device code login
must be enabled in ChatGPT security settings. Running `lf machine auth login codex`
again replaces that Machine's login with whichever account approves it.

```bash
lf machine auth ls mini
#   claude    forwarded    CLAUDE_CODE_OAUTH_TOKEN
#   codex     signed in    ChatGPT
#   github    signed in    jack-heart
#   linear    signed out
lf machine auth logout codex mini     # shortcut: `lf logout`
```

`lf machine auth ls [<machine>] [--json]` asks the Machine's own clients
(`claude auth status`, `codex login status`) and checks that stored service
credentials can be decrypted, showing `unknown` when a client can't answer or a
stored login is unreadable (with the recovery step in the account column). On
another Machine, Claude reads `forwarded` when your `forward.env` names
`CLAUDE_CODE_OAUTH_TOKEN` and this Machine has its value (exported or in
Doppler); named with no value here, it shows the Machine's own answer with
`CLAUDE_CODE_OAUTH_TOKEN has no value here`. Each row also shows the provider's last
refusal there, login missing or usage limit, and when. `lf machine auth logout` runs
the provider's logout and clears its stored service token, if any, without
needing the encryption key.

Every launch, local or remote, asks the same clients first, with the launch's
environment, so a forwarded token counts as signed in. A Machine with no
login for a provider skips that provider immediately without waiting
([When a provider refuses work](#when-a-provider-refuses-work)),
and with none left stops before an agent starts:

```
mini has no Codex login; run `lf machine auth login codex mini`
mini has no Claude login; launch where CLAUDE_CODE_OAUTH_TOKEN has a value (`doppler secrets set CLAUDE_CODE_OAUTH_TOKEN`, or run under `doppler run`) and `forward.env` names it (`lf set --global forward.env`)
```

An unknown answer launches anyway. The following command signs Codex in again
on Machines where it is signed out or its last launch was refused. A refusal
means a usage limit, a revoked login, or an unavailable model.

```bash
lf machine auth login codex --refused
```

### Choose who approves

```bash
lf set --global approvers.codex.chrome Work
lf set --global approvers.github.command 'my-approver'
```

| `approvers.<provider>` | What a sign-in does |
| --- | --- |
| unset | Opens the default browser |
| `chrome: <profile>` | Opens that Chrome profile, by name or directory |
| `command: <cmd>` | Runs the command with `LF_APPROVE_PROVIDER`, `LF_APPROVE_URL`, `LF_APPROVE_MACHINE` and, when the page asks for a device code (Codex, GitHub, OpenCode), `LF_APPROVE_CODE`; exit 0 means approved |

The setting covers every sign-in `lf machine auth login` opens a page for: Codex,
GitHub, Linear, Asana and OpenCode. Claude's own login here opens its
page itself. `--chrome-profile <profile>` overrides the setting for one run.
The browser picks the account; Loopflow keeps no list of accounts. A command
approver needs no terminal, so unattended sign-ins use one.

### Rentals

```bash
lf ondemand add code --provider daytona --vcpus 4 --memory-gb 8 --max 2 \
  --max-usd-per-hour 0.40 --logins codex,github
lf run LOO-570 --rent code
```

Task placement signs in to the template's `--logins` or, when unset, to the
providers signed in here that reach another Machine (Codex, GitHub, Linear,
OpenCode). Preparation also signs in to GitHub for a GitHub origin and Linear
for a Linear-backed repository. Each provider needs at most one approval.
Command approvers let sign-in run unattended. Claude uses a forwarded token on
each launch. Task placement requires either a forwarded
`CLAUDE_CODE_OAUTH_TOKEN` or a Codex sign-in before renting.

### Per-run secrets

```bash
lf set --global forward.env '[CLAUDE_CODE_OAUTH_TOKEN, OPENAI_API_KEY]'
lf set --global forward.files '[~/.config/tool/token]'
```

| Setting | What a remote launch does |
| --- | --- |
| `forward.env` | Sets each named variable from this Machine's environment, else Doppler |
| `forward.files` | Copies each home-relative file to the same path, mode 0600 in a 0700 directory, when the destination has none |

Values and file contents travel on the SSH connection's input, never in
arguments, logs, the store or Session records. The forwarded environment is
read and its file removed before the remote command starts; one a failed launch
never read is removed by the next delivery. Only commands that may start an
agent carry anything. A destination that already has a named file keeps its
own, and the launch says so when its copy differs. A named variable with no
value, or a named file missing here, stops the launch, and an on-demand rental,
before anything is rented or sent. `CLAUDE_CODE_OAUTH_TOKEN` is the exception:
it is Claude's login, so without a value the launch goes without it and Claude
reads signed out there, while Codex launches run as usual. Loopflow does not read, choose among or
refresh what it forwards. Forward Claude's setup token, not its login files;
sign Codex in with `lf machine auth login codex`, not by forwarding `auth.json`.

Claude and Codex launches never see an exported `ANTHROPIC_API_KEY`,
`OPENAI_API_KEY` or `CODEX_API_KEY`, so a key in your shell cannot move them
onto API billing. Machine routing, repository setup and execution restrictions
still apply. See [Security](security.md).

Refresh configured `forward.files` on a live Machine with `lf machine auth forward`.

```bash
lf machine auth forward modal-1
lf machine auth forward modal-1 --work LOO-570
lf machine auth forward modal-1 --session session_…
```

The refresh replaces each named file atomically over SSH stdin and reads only
`forward.files`. With `--work` or `--session`, it then restarts the selected
Session's provider on its owning Machine, keeping the same conversation.
The provider keeps running if delivery fails or the refreshed login is unusable.

## Service authentication

```bash
lf machine auth login github
lf machine auth login linear --chrome-profile Work
lf machine auth login linear mini
lf machine auth login opencode mini
lf machine auth login opencode --api-key
```

The same command signs in GitHub, Linear, Asana, Doppler and OpenCode here;
GitHub, Linear and OpenCode also reach another Machine. Sending one to another
Machine signs it in here first if needed, then installs it there over SSH: a
GitHub token, a Linear access token refreshed here, or a fresh OpenCode device
login. A destination already signed in to a different account keeps its own.

SSH sessions and background sync read the same service credentials. If
`lf machine auth ls` shows `unknown` with `stored login unreadable`, restore the
original `$LF_HOME/provider-token.key` (or your `LF_PROVIDER_TOKEN_KEY_PATH`
override) with mode `0600`. On a Mac upgraded from `v0.16.1` that uses the
default home and no explicit key path, unlock the login Keychain once and run
`lf machine auth ls` to recover a missing key.

If the key is lost, sign out every service marked `stored login unreadable` on
that Machine before signing back in. For a Machine named `mini` with only
Linear affected, run

```bash
lf machine auth logout linear mini
lf machine auth login linear mini
```
