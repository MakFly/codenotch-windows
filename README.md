<h1 align="center">CodeNotch for Windows</h1>

<p align="center">
  <strong>Your AI coding quotas at a glance, in a small notch on the edge of the Windows desktop.</strong>
</p>

<p align="center">
  <a href="https://github.com/MakFly/codenotch-windows/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/MakFly/codenotch-windows/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/MakFly/codenotch-windows/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/MakFly/codenotch-windows?sort=semver"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <img alt="Platform: Windows 10/11" src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D6?logo=windows">
  <img alt="Built with Rust and GPUI" src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-dea584?logo=rust">
</p>

<p align="center">
  <img src="docs/images/notch-card-dark.png" width="300" alt="The CodeNotch notch on the right edge of the screen: one ring per account, with the Claude hover card open showing the current session, weekly limits, pace forecast and active Claude Code sessions">
</p>

CodeNotch draws one ring per AI subscription — Claude, Codex, Grok, Cursor, GitHub Copilot,
OpenCode, Command Code, z.ai (GLM), Antigravity, Qoder or any custom JSON endpoint — and tells you
how much of each quota window is used, when it resets and when it will run out at your current
pace. It is a native Windows app written in Rust with [GPUI](https://crates.io/crates/gpui) 0.2.2:
two small executables, no installer, no runtime, no telemetry.

## Contents

- [Screenshots](#screenshots)
- [Features](#features)
- [Supported providers](#supported-providers)
- [Install](#install)
- [Usage](#usage)
- [Updates](#updates)
- [Configuration](#configuration)
- [Privacy and security](#privacy-and-security)
- [Troubleshooting](#troubleshooting)
- [Development](#development)
- [Releasing](#releasing)
- [Project status](#project-status)
- [Credits and license](#credits-and-license)

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/analytics-dark.png" alt="Settings window, Analytics page in the dark theme: KPI cards for API-equivalent cost, tokens, monthly projection and plan value, then sessions, cache hit rate and streak"></td>
    <td width="50%"><img src="docs/images/analytics-light.png" alt="The same Analytics page in the light theme"></td>
  </tr>
  <tr>
    <td align="center"><sub>Analytics: cost, tokens and plan value from local transcripts (dark)</sub></td>
    <td align="center"><sub>Same page in the light theme</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/accounts-dark.png" alt="Accounts page in the dark theme: one card per account with its usage summary, a sign-in button for a signed-out account, and the Claude Code hooks section"></td>
    <td><img src="docs/images/toasts-light.png" alt="General page in the light theme with a stack of toasts: an error, a loading toast and a success toast with an Undo button; the Updates section offers version 0.1.1"></td>
  </tr>
  <tr>
    <td align="center"><sub>Accounts: every provider found on the PC, with its state</sub></td>
    <td align="center"><sub>Toasts and the built-in updater (General page)</sub></td>
  </tr>
  <tr>
    <td><img src="docs/images/sidebar-collapsed-light.png" alt="Appearance page with the sidebar collapsed to its icon rail, showing taskbar mode, show mode, size, theme and weekly ring settings"></td>
    <td align="center"><img src="docs/images/notch-card-light.png" width="260" alt="The notch and its Claude hover card in the light theme"></td>
  </tr>
  <tr>
    <td align="center"><sub>Appearance, with the sidebar collapsed to its icon rail (Ctrl+B)</sub></td>
    <td align="center"><sub>The notch in the light theme</sub></td>
  </tr>
</table>

<sub>All screenshots come from demo mode (`codenotch.exe --demo`): the figures, names and e-mail
addresses are made up.</sub>

## Features

- **Notch** on the left, right, top or bottom edge of any monitor, one ring cell per account,
  optional second ring for the weekly window, three sizes. Always open, a slim tab that opens on
  hover, or hidden (tray only). Drag it along its edge.
- **Hover card** per account: every quota window, its reset time, the account's status and the
  Claude Code sessions that are working or waiting on you.
- **Forecast** per window: when it will run out at your current pace, or how much will be used at
  the reset. It uses the window's history and, for Claude and Codex, your usual hour-by-hour
  activity, so nights and weekends count for little.
- **Taskbar mode**: the same rings drawn in the free space of the Windows taskbar instead of a
  floating notch.
- **Alerts** when a window crosses the watch or critical threshold, is projected to run out soon,
  or renews — as Windows notifications, on Telegram and on Discord. On-screen reset cards with an
  optional sound.
- **Analytics**: tokens and API-equivalent cost per provider, model, project, day and hour from
  your local Claude Code and Codex transcripts, compared with what your plans cost.
- **System page**: the PC's load (CPU, memory, GPU, disk, network), the CPU and memory of each AI
  agent counting every process it started, the busiest apps and the programs listening on a port,
  each with a confirmed "End". It reads the PC only while it is open.
- **Claude Code hooks**: "working" and "waiting on you" states pushed by Claude Code itself;
  busy detection for Codex, Cursor, OpenCode and Antigravity.
- **Settings window** in English and French, light, dark or system theme (after T3 Code's look,
  set in Inter with ClearType text), first-run onboarding, automatic discovery of installed
  providers.
- **Stays out of the way**: folds while a full-screen app or game is in front, game mode, global
  shortcut, tray menu, open at login without admin rights.
- **Self-update** from a JSON manifest, checksum-verified, with notify, automatic and forced modes.
- **Team sync (opt-in, off by default)**: share quota figures and hourly token counts of the
  Claude and Codex accounts you choose with a CodeNotch Teams server. See
  [Team sync](#team-sync).

## Supported providers

Most providers borrow the sign-in that the provider's own tool already holds: sign in with that
tool once and CodeNotch finds it. CodeNotch never writes, refreshes or deletes another tool's
credential files.

| Provider | Sign-in read from | What is shown |
|---|---|---|
| Claude | `~\.claude\.credentials.json` and every `~\.claude-<n>` profile (Claude Code CLI) | Current session, weekly limit, weekly per model, spend limit, extra usage |
| Codex | `~\.codex\auth.json` (Codex CLI) | Current session and weekly limit, Spark and Code review groups |
| Grok | `~\.grok\auth.json` (Grok CLI, Grok Build CLI 2.x) | X Subscription: the weekly pool (Grok Build share in the detail) and paid additional usage. Legacy: SuperGrok credits per product, or the Cursor plan's monthly usage |
| Cursor | The Cursor / Grok Build desktop app's local sign-in (read-only) | Plan usage, API usage, on-demand spend; the weekly pool for an X Subscription account |
| GitHub Copilot | `GH_TOKEN` / `GITHUB_TOKEN`, GitHub CLI | Premium requests and other metered quotas |
| OpenCode | OpenCode's data folder, or a Go API key | OpenCode Go 5-hour, weekly and monthly windows |
| Command Code | `COMMAND_CODE_API_KEY` or `~\.commandcode\auth.json` | Monthly credits, 5-hour and weekly windows |
| z.ai (GLM) | `GLM_API_KEY`, `glm.json`, or Claude Code / ZCode / OpenCode settings | Session, weekly and monthly windows |
| Antigravity | The Antigravity CLI or the IDE's local language server | 5-hour and weekly lanes |
| Qoder | The signed-in `qodercli` session, through the official SDK | Plan usage, add-on credits, organisation package |
| Custom | Any HTTPS endpoint returning JSON windows | The windows the endpoint declares |

<details>
<summary><b>Provider details: exact files, requests and sign-in</b></summary>

For the custom endpoint, GitHub Copilot, OpenCode, Command Code and z.ai, an account can also carry
its own token: from the environment variable named in its `secretEnv`, else from the token stored
for that account in Credential Manager (`CodeNotch/account/<account id>`). In the table, "the
account's token" means that pair. The settings window stores such a token only in the "add a
custom endpoint" form; for the other providers, set `secretEnv` in `config.gpui.json` by hand.

| Provider | Credential read from | Request |
|---|---|---|
| Claude | `<profile>\.credentials.json`, then `<profile>\credentials.json`. Profiles: `~\.claude` and every `~\.claude-<id>` holding a credential, or the account's `profilePath`. | `GET https://api.anthropic.com/api/oauth/usage` |
| Codex | `<profile>\auth.json` (`~\.codex`, or the account's `profilePath`). | `GET https://chatgpt.com/backend-api/wham/usage`. Fallbacks: a hidden `codex.exe app-server`, then the newest rollout file's last rate-limit snapshot. |
| Grok | `~\.grok\auth.json` (or the account's `profilePath`): entries issued by `https://auth.x.ai`, and the Grok Build CLI 2.x session `cursor::session` (a Cursor JWT, sent only when it names no issuer or a `cursor.com` / `cursor.sh` one). | Legacy entry only: `GET https://cli-chat-proxy.grok.com/v1/billing?format=credits`. With `cursor::session`: see [Grok Build](#grok-build-unified-accounts) below. |
| Cursor | `%APPDATA%\Cursor\User\globalStorage\state.vscdb` while it exists, else `%APPDATA%\Grok Build\User\globalStorage\state.vscdb` (both present: Cursor's unless it holds no session), or the account's `profilePath`; opened read-only and re-read on every fetch. The safeStorage key is read from the same folder's `Local State`. | `GET https://cursor.com/api/usage-summary`; when the token is a Cursor JWT, first the [Grok Build](#grok-build-unified-accounts) lookup. |
| GitHub Copilot | First found: the account's token, `GH_TOKEN`, `GITHUB_TOKEN`, the active account's `oauth_token` in GitHub CLI's `hosts.yml`, then `gh auth token --hostname github.com` run hidden. | `GET https://api.github.com/copilot_internal/user` |
| OpenCode | The account's token (used as a Go API key), else OpenCode's data folder (`$XDG_DATA_HOME\opencode`, then `~\.local\share\opencode`): `auth.json` and `opencode.db`, read-only. | `GET https://opencode.ai/zen/go/v1/usage` (Go API key) or `GET https://opencode.ai/inference/go/v1/usage` (OAuth) |
| Command Code | The account's token, `COMMAND_CODE_API_KEY`, else `apiKey` in `~\.commandcode\auth.json`. | Four `GET`s under `https://api.commandcode.ai/alpha` |
| z.ai (GLM) | First found: the account's token, `GLM_API_KEY`, `glm.json` in the data folder, Claude Code `~\.claude\settings.json` (only when its base URL is a z.ai or bigmodel.cn host), ZCode `~\.zcode\v2\config.json` and plaintext values of `credentials.json`, OpenCode `auth.json`. | `GET {https://api.z.ai or https://open.bigmodel.cn}/api/monitor/usage/quota/limit` |
| Antigravity | No token is read. The official CLI (`%LOCALAPPDATA%\agy\bin\agy.exe`) is run hidden with `/usage`; without it, the IDE's local language server on `https://127.0.0.1:<port>`, then the bundled `~\.gemini\bin\agy.exe`, then today's request count from local transcripts. The CLI runs at most once per 5 minutes. Lanes: settings `antigravityLimit`, `antigravityModel`. | CLI, or loopback only |
| Qoder | The signed-in `qodercli` session, through a Node sidecar that uses the official `@qoder-ai/qoder-agent-sdk`. Qoder Desktop's vault is never touched. | Made by the SDK, not by CodeNotch |
| Custom | The account's token (optional). | `GET <endpoint>` |

<a id="grok-build-unified-accounts"></a>**Grok Build (unified accounts).** Since 2026-11-30 the Cursor desktop app is called Grok
Build, and the Grok Build CLI 2.x is its terminal companion. An account on the X Subscription (Free,
Plus, Premium, Super, Ultra) has one weekly usage pool shared by the desktop app, the CLI, Grok Bot
and the Grok apps; legacy plans (Cursor Pro / Pro+ / Ultra, SuperGrok) keep their own meters. For a
Cursor session (the CLI's `cursor::session`, or the desktop app's token when it is a JWT) one shared
reader asks, in this order:

1. `POST https://api2.cursor.sh/aiserver.v1.DashboardService/GetPlanInfo` (merged account, plan;
   cached 1 h),
2. `GET https://api2.cursor.sh/auth/grok-build-xai-token` (mints a short-lived xAI token, kept in
   memory only until 5 minutes before it expires; refused — or a token just minted refused by
   billing — : no new exchange for 5 min doubling up to 6 h; "sign in again in the browser": 1 h;
   429: 15 min doubling up to 6 h),
3. `GET https://cli-chat-proxy.grok.com/v1/billing?format=credits` with the minted token (the
   weekly pool; one answer serves both accounts for 30 s).

Steady state for a unified account: one billing request per refresh (plus `GetPlanInfo` hourly and
one exchange every few hours), shared by the Grok and Cursor accounts. **Any Cursor account signed
in with a JWT, legacy plans included, is checked this way on `api2.cursor.sh` and may get a
short-lived, in-memory xAI token — at most about once an hour**: an account whose `GetPlanInfo`
says "not merged" and that was never seen unified is taken as legacy for an hour, whatever the
xAI side answers (refused, failed, rate limited, not unified). An account once seen unified stays
so until an answer disproves it: a failure then keeps the last weekly reading (stale / rate
limited) or says signed out, and the desktop app's monthly summary is never shown in its place. The Grok account then shows: the weekly pool when unified; else the
legacy `auth.x.ai` SuperGrok meter when the file has one; else the Cursor plan's monthly usage
(`POST https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage`, every refresh);
a refused session falls back to the legacy entry, or "Run grok login". The Cursor account shows the
weekly pool when unified, otherwise its usage summary as before. Without `cursor::session` the Grok
account behaves exactly as before.

When a Grok and a Cursor account read the same pool (same account subject), the notch, taskbar,
tray tooltip, hover cards, alerts and Team sync show it **once**: the unified pool under the Grok
account (labelled "Grok Build" while it keeps its default name), a legacy Cursor plan read by both
under the Cursor account. An account you hid from the notch gives way to the one you left visible;
otherwise, if that account is turned off, removed or failing, the other one is shown. Both rows
stay on the Accounts page; the hidden one says "Same usage as …, shown once". A SuperGrok meter
never merges. Alerts of a shared pool are kept per pool; alerts already sent for an account move to
its pool the first time its reading carries one, so updating repeats none.

**Read-only rule.** SQLite databases are opened read-only. Tokens never go into a reading, the log
or the config file. Two providers may start their own vendor CLI when a token is about to expire,
and that CLI may then renew its own file:

- Claude: when the token expires within 4 minutes, `claude -p` is run hidden (the standalone CLI
  only, not the desktop app's copy), at most every 10 minutes with a growing back-off, killed after
  30 seconds.
- Grok: `grok models` is run hidden, for legacy `auth.x.ai` entries only (never for the Grok
  Build CLI 2.x session).

Codex's `auth.json` is never refreshed. No child process is started at all when
`CODENOTCH_NO_SPAWN=1`.

**Signing in.**

- Claude: the account's sign-in button opens a PowerShell window that runs
  `claude auth login --claudeai` for that profile. "Add a Claude account" creates the next free
  `~\.claude-<n>` folder and signs it in the same way. The standalone Claude Code CLI must be
  installed.
- Other providers: sign in with the provider's own tool (`grok login`, `gh auth login`,
  `opencode auth login`, `qodercli login`, the Cursor / Grok Build desktop app, the Command Code
  app). The card shows
  what to run when a provider is signed out.

**Qoder setup.** The sidecar is not installed by the app. Copy
[`crates/providers-extra/assets/qoder-usage.cjs`](crates/providers-extra/assets/qoder-usage.cjs)
into `<data folder>\qoder-sdk\` and install the SDK there (Node.js required):

```powershell
cd "$env:APPDATA\dev.kev.smashtoken\qoder-sdk"
npm install @qoder-ai/qoder-agent-sdk
```

Sidecar search order: `CODENOTCH_QODER_SIDECAR`, `<data folder>\qoder-sdk\`,
`%APPDATA%\codenotch\qoder-sdk\`, next to the exe, `<exe folder>\resources\`. Node.js comes from
`CODENOTCH_QODER_NODE`, else `node.exe` on `PATH`.

**Custom JSON endpoint.** The URL must use HTTPS (plain HTTP only to localhost). The response:

```json
{
  "windows": [
    { "id": "quota", "label": "Monthly quota", "usedPercent": 42,
      "resetsAt": "2026-11-01T00:00:00Z", "windowSeconds": 2592000 }
  ]
}
```

- Used share: `usedPercent`, `used_percent` or `utilization` (a value up to 1 is read as a
  fraction), or `used` with `limit`.
- Reset: `resetsAt`, `resets_at`, `reset_at` or `resetAt`, as RFC 3339, unix seconds or
  milliseconds.
- Optional: `id` (default: derived from the label), `label` or `name`, `windowSeconds`, `count`,
  `detail`, `group`.
- A top-level array of windows is accepted too. A body without any usable window is an error.

The bearer token is optional. It comes from the environment variable named in the account's
`secretEnv`, else from the token typed in the "add a custom endpoint" form (stored in Credential
Manager). When `secretEnv` names a variable that is not set and nothing is stored, the reading is
an error that names the variable.

</details>

## Install

**Requirements:** Windows 10 or 11 (x64; ARM64 runs the x64 build through emulation). Each
provider needs its own tool installed and signed in.

**One-line install** (PowerShell, no admin):

```powershell
irm https://raw.githubusercontent.com/MakFly/codenotch-windows/main/install.ps1 | iex
```

It downloads the latest release, checks its size and SHA-256, copies `codenotch.exe` and
`codenotch-hook.exe` to `%LOCALAPPDATA%\Programs\CodeNotch`, adds a "CodeNotch" Start Menu shortcut
and starts the app. The binaries are not code-signed; the script clears their "downloaded from the
internet" mark, which keeps SmartScreen prompts to a minimum. Running it again updates or repairs the install (the app also updates itself).
Options are environment variables set before the command: `CODENOTCH_VERSION=0.1.0` (a specific
release), `CODENOTCH_INSTALL_DIR`, `CODENOTCH_NO_SHORTCUT=1`, `CODENOTCH_NO_LAUNCH=1`. Downloaded
as a file, it takes the same options as parameters:
`powershell -ExecutionPolicy Bypass -File install.ps1 -Version 0.1.0 -NoLaunch`.

**Uninstall** (your settings in `%APPDATA%\dev.kev.smashtoken` are kept):

```powershell
$env:CODENOTCH_UNINSTALL=1; irm https://raw.githubusercontent.com/MakFly/codenotch-windows/main/install.ps1 | iex
```

It closes the app, removes its files, the shortcut and the "Open at login" entry.

**Manual install** from the zip:

1. Download `CodeNotch-<version>.zip` from the
   [latest release](https://github.com/MakFly/codenotch-windows/releases/latest). Its SHA-256 is
   published next to it.
2. Unzip it anywhere you like, for example `%LOCALAPPDATA%\Programs\CodeNotch`.
3. Run `codenotch.exe`. On the first start the onboarding opens and the providers found on the PC
   are added as accounts.

Keep `codenotch-hook.exe` in the same folder as `codenotch.exe`: the app looks for it there. The
binaries are not code-signed, so Windows SmartScreen may ask for confirmation the first time.

**From source**, with Rust (MSVC toolchain) and [GNU Make for Windows](#development):

```powershell
git clone https://github.com/MakFly/codenotch-windows
cd codenotch-windows
make install    # release build, copied to %LOCALAPPDATA%\Programs\CodeNotch
```

`make install` creates no shortcut, registry or autostart entry; turn on "Open CodeNotch at login"
in the settings for that. `make uninstall` removes the executables again (not your data).

## Usage

- **Notch**: hover the tab on the screen edge to open it, hover a ring for its card, click a ring to
  refresh it, right-click a ring for its menu, drag the notch along its edge. It folds shortly after
  the pointer leaves, or at once when you click anywhere outside it (any mouse button; the click
  still reaches what you clicked). In "always" mode the bar stays and only the card closes.
- **Taskbar strip** (Settings → Appearance → Taskbar): the same rings in the free space of the
  taskbar. Hover for the card, click to refresh, right-click for the settings. A click outside the
  strip and its card closes the card at once.
- **Tray icon**: "Refresh all", "Settings…", "Game mode" and "Quit CodeNotch". Its tooltip can list
  the percentages.
- **Settings window**: Accounts, Analytics, System, Appearance, Notifications and General pages. Ctrl+B
  collapses the sidebar to an icon rail. The Accounts page opens with the account that runs out
  first before its reset, if any.
- **Global shortcut** (Settings → General, for example `Ctrl+Alt+N`): show or hide the notch.
- A second launch does not start a second app: it brings the running one's settings to the front.

### Command line

```text
codenotch [--settings | --settings-page=<page> | --demo [--theme=<mode>] | --once | doctor | --version]
```

| Argument | What it does |
|---|---|
| (none) | Start the notch. |
| `--silent` | Same as no argument. This is what "Open at login" registers. |
| `--settings` | Start and open the settings window. |
| `--settings-page=<page>` | Open the settings on `accounts`, `appearance`, `notifications`, `analytics`, `system`, `teams` or `general`. |
| `--demo` | GUI on made-up figures for the providers found on this PC. No engine, no network, no single-instance lock. The System page shows made-up processes and cannot end a real one. `--theme=light\|dark\|system` forces the theme. |
| `--once` | Fetch every enabled account once, print one line each, exit. Writes nothing. |
| `doctor` (or `--doctor`) | Print what the app sees on this machine (presence only, never a secret), exit. |
| `--version` (or `-V`) | Print `codenotch 0.3.0`, exit. |
| `--help` (or `-h`) | Print the version and the usage, exit. |
| `--updated-from=<version>`, `--wait-pid=<pid>` | Set by the self-updater when it restarts the app. Not for manual use. |

If several are given, the first match in this order wins: version, help, doctor, once, demo,
settings. Release builds have no console window; the CLI modes attach to the console they were
started from.

<details>
<summary><b>More about <code>--once</code> and <code>doctor</code></b></summary>

`--once` prints one line per enabled account:

```text
<account name> (<provider>): <window> <percent> (<reset countdown>) · <window> <percent> ...
```

When a reading has no figures, the line carries the provider's note or error instead. A stale
reading gets its age in brackets at the end. With no enabled account it prints `no enabled
account`. Tokens are never printed; messages go through the same redaction as the log. It also
runs provider discovery (the result is not saved), fetches in parallel and stops after 130 seconds
at most. It can start helper programs (for example `codex.exe app-server`, `gh auth token`, the
Antigravity CLI); set `CODENOTCH_NO_SPAWN=1` to prevent that.

`doctor` is read-only. It creates nothing and prints presence only: version and executable path;
data folder; `config.gpui.json` status, accounts, language, refresh period, onboarding;
`state.json`, history samples, log path; each provider (detected or not, configured accounts);
each account (profile folder, credential file, endpoint host, token variable, stored token, last
reading, back-off); Telegram and Discord secrets present or absent; Teams sync (switch, server,
paired team, device token stored or absent, outbox present or absent); hook helper, hooks
installed, hook port and token file; open at login and the global shortcut.

</details>

### Alerts

All alerts follow the `notifications` switch (Settings → Notifications → Desktop notifications),
except reset cards, which follow `resetCards` alone.

- **Threshold alerts**: a window crosses the watch threshold (`alertPercent`, default 80) or the
  critical threshold (`criticalPercent`, default 95) upward between two fresh readings. One alert
  per window, kind and reset period, remembered across restarts.
- **Forecast alerts** (`forecastAlerts`): the last hour of history projects the window to run out
  within `forecastMinutes` (default 30) and before its own reset.
- **Reset alerts** (`resetAlerts`) and **reset cards** (`resetCards`, `resetSound`) when a window
  renews.
- While a full-screen app or game is in front (or `gameMode` is on), on-screen output is held back,
  except critical alerts when `criticalInFullscreen` is on. Telegram and Discord are not affected.

**Telegram and Discord.** Settings → Notifications has a section for each, with a test button.
The bot token and the webhook URL are stored in Windows Credential Manager
(`CodeNotch/telegram-token`, `CodeNotch/discord-webhook`), or read from `CODENOTCH_TELEGRAM_TOKEN`
and `CODENOTCH_DISCORD_WEBHOOK` (a variable wins). The Telegram chat id is stored in the config
(`telegramChatId`) and hidden from logs. Accepted formats: bot token
`<digits>:<at least 20 letters, digits, _ or ->`; chat id a number (negative for groups) or
`@channelname`; webhook `https://discord.com/api/webhooks/<id>/<token>` (also `discordapp.com`,
`ptb.discord.com`, `canary.discord.com`, an optional `/vN` after `/api`). Each request has an
8-second timeout and one retry on a transient failure.

### Claude Code hooks

Hooks let Claude Code tell CodeNotch when a session is working or waiting for you. Install them in
Settings → Accounts → Claude Code → "Install hooks". Without hooks, activity is still guessed from
the transcript files.

<details>
<summary><b>What the installer changes, and how the hooks work</b></summary>

Installing:

- works on every Claude Code profile folder that exists: `~\.claude`, every `~\.claude-*`,
  `CLAUDE_CONFIG_DIR`, and the profile folder of any Claude account set in the config;
- merges entries into that folder's `settings.json` (created if missing) for the events
  `SessionStart`, `UserPromptSubmit`, `PreToolUse` (matcher `*`), `PostToolUse` (matcher `*`),
  `Notification`, `Stop` and `SessionEnd`. Each entry runs
  `"<folder of codenotch.exe>\codenotch-hook.exe" <event>` with a 5-second timeout;
- keeps everything else exactly as it was, including other tools' hooks on the same events;
- is idempotent, writes atomically and, the first time it changes an existing file, keeps a copy
  as `settings.json.codenotch.bak` (never overwritten afterwards);
- never writes a file that is not valid JSON or whose `hooks` has an unexpected shape;
- fails with a notice when `codenotch-hook.exe` is not next to `codenotch.exe`.

Removing ("Remove hooks") deletes only commands containing `codenotch-hook` (or the legacy names
`eatbean-hook`, `pacman-hook`). A matcher group, an event or the `hooks` object is removed only
when that removal emptied it.

The hook server listens on `127.0.0.1:<hookPort>` (default 48666) while `hooksEnabled` is on.
`codenotch-hook.exe` reads the hook's JSON from stdin (at most 256 KiB), the port from
`config.gpui.json` and the token from `auth_token`, then posts the event with a 300 ms connect and
700 ms I/O timeout. When the TCP listener table shows nothing on that port (CodeNotch closed) it
stops at once instead of waiting for the connect timeout. It never prints, always exits 0 and does
not start CodeNotch when nothing listens.

</details>

### Analytics

Settings → Analytics covers `analyticsDays` days (default 7): tokens and cost per provider, model,
project, day and hour, in USD and EUR (`usdToEur`), compared with plan prices (`planPricesEur`).
The sources are read-only: Claude Code's `<profile>\projects\**\*.jsonl` and Codex's
`<profile>\sessions\**\rollout-*.jsonl` (and `archived_sessions`). Only usage numbers, model ids,
working directories and timestamps are read, never message content. The index in
`analytics-cache.json` is incremental and refreshed 2 seconds after start, every 15 minutes, on
"Refresh", and when the page opens with nothing computed yet. It holds token counts only: costs are
worked out from them with the current prices on every refresh.

The page leads with one sentence (the API-equivalent cost of the period against the plan price),
then the period, provider and model filters (plus machine, see below), an overview of six figures (API-equivalent cost,
monthly projection, tokens, sessions, cache hit rate, active days), the evolution chart, the
activity heatmap, the share of each model, the activity hours and the **Plans**: for Claude Code
and Codex, what the period's use would have cost at API prices against what the plan cost over the
same days (×N, a meter that turns green once the plan pays off), next to each plan's monthly price
(empty = the public list price, 0 = left out). Providers that keep no usage log on the PC (Cursor,
Grok, Copilot…) are not compared. While a refresh runs, the previous figures stay on screen. Last
comes **Machines**, the other machines read over SSH (see below). Large figures stay short:
billions of tokens read "12.3B" ("12,3 Md" in French), amounts of 1,000 or more drop their cents,
and chart axes switch to "$25k" from 10,000.

Built-in prices (read on 2026-12-29) cover Anthropic Claude models and OpenAI's models up to the
GPT-6 line, standard tier and short context: OpenAI's long-context premium (above 272K input
tokens) and Claude fast mode are not modelled. A model without a price is never priced at 0: its
tokens are counted as unpriced, the page names those models and the totals are shown as a lower
bound. Add or override prices in [`pricing.json`](#pricingjson).

#### Other machines (SSH)

Analytics can also count the Claude Code and Codex usage of other machines you work on (a dev
server, a second PC), read over SSH. Tokens and costs only: no live activity and no quotas come
from them. Nothing is installed on the machine, nothing is written there and no port is opened:
each read runs the system OpenSSH client (`%SystemRoot%\System32\OpenSSH\ssh.exe`, else `ssh` on
`PATH`) as `ssh -T -o BatchMode=yes … -- <host> "nice -n 19 python3 -I -c '…'"` and sends a small
Python script (standard library only, Python 3.8 or later on the machine, any login shell) on the
connection's stdin. It lists `$CLAUDE_CONFIG_DIR` or `~/.claude` and every `~/.claude-*` profile,
and `$CODEX_HOME` or `~/.codex` (`sessions`, `archived_sessions`, plain and `.jsonl.zst`), and
sends back, for each usage line, a new object holding only the type, timestamp, request and message
ids, model, working directory and token counts. **Prompts, answers, code and tool output never
leave the machine.** Compressed rollouts need Python 3.14 (`compression.zstd`) or the `zstd`
command there; otherwise they are skipped and counted as skipped.

To add a machine:

1. Make sure `ssh <host>` works in a terminal without typing anything (a key in ssh-agent or
   without passphrase, and the host key accepted once).
2. In Settings → Analytics → **Machines**, type the alias from `~/.ssh/config` or `user@host` in
   "SSH name or user@host". The field is checked as you type (letters, digits and `. _ @ : -`, no
   machine twice). **Test** is optional: it connects without saving anything and shows the Python
   version and how many Claude Code and Codex sessions it found, or what went wrong.
3. Press **Add** (or Enter). The machine is named after its host and its first read starts at
   once.

Each machine row shows where its reading stands ("First read in progress…", "Read 3m ago · 214
sessions", or the error, with the figures already read kept), a switch to stop reading it (its
figures are hidden, its history kept) and a "…" menu: **Read now**, **Same subscriptions as this
PC** (`samePlans`), **Rename** and **Remove…**. Removing asks first: the history read from the
machine is deleted from this PC, sessions the machine has already deleted cannot be read again,
and nothing changes on the machine. Machines can also be listed by hand in `remoteMachines` (see
the settings reference). CodeNotch never accepts a host key for you: an unknown key asks you to run
`ssh <host>` once, and a changed key stops the reads until you have checked why.

With at least one machine configured, a third filter next to provider and model picks **All
machines**, **This PC** or one machine; it applies to every figure and chart of the page and
narrows the provider and model choices. Subscriptions are per account, not per machine: with one
machine picked, the heading gives that machine's API-equivalent cost without the paid comparison,
and the Plans section keeps covering every machine that shares the plans (a caption names the
machines set to other subscriptions).

The first read catches up with the history in rounds of at most 45 seconds at the lowest CPU
priority on the machine; after that, reads are incremental, shortly after start, every 15 minutes
and on "Refresh". Every figure carries the machine it comes from, so the page can filter on it.
Totals count every enabled machine; the plan comparison and the forecasts' usual hours count a
machine only when it is set to the same plans (`samePlans`, on by default: its use draws on the same
subscriptions). Sessions the machine deletes stay counted on this PC until they leave the period;
an unreachable machine changes nothing in the figures. Remote usage is never sent to
[Team sync](#team-sync).

### System page

Settings → System shows what the PC is doing, refreshed every second:

- **Cards** for CPU (with the number of processes and logical processors), memory (used of
  total), GPU (the busiest engine, as Task Manager, and its kind: 3D, video decode…), disk (the
  busiest disk's active time, read and write) and network (received and sent on the hardware
  adapters, with the last minute's peak). The CPU, memory and GPU cards also name the program
  using them most. Each card has the last minute as a graph. A card says "Not available" when
  this PC does not offer the counter, and shows a placeholder, never a false 0 %, until a rate
  can be computed.
- **AI agents**: one row per agent (Claude Code, Codex, OpenCode, Grok, Cursor) with the CPU,
  memory and number of every process it started, `node`, `cargo` and the rest; expand it to list
  them. A process counts once, for its nearest agent. Cursor's total includes the editor itself.
- **Busiest apps**: processes grouped by program (by full path, so the Claude desktop app and
  Claude Code stay apart), each with its own icon, sorted by CPU or memory, searchable by name or
  PID. The first 15 are shown, then "Show all". Icons are read from the programs' files on this
  PC (local drives only; a Microsoft Store app's from its package's logo), kept in memory while
  the page is open, and never saved.
- **Ports**: the TCP ports programs listen on, with the address, the program, its PID and whether
  only this PC or the network can reach it. Search by port, program or PID.

Once you scroll down the page, a "Back to top" button appears at the bottom right.

"End" always asks first, naming the program and the number of processes, with its folder when
another program has the same file name (the Claude desktop app and Claude Code are both
`claude.exe`) and its PID when it is one process. Only the processes listed are ended (a PID
reused since by another program is left alone); the processes they started keep running. It is
not offered for core Windows processes or CodeNotch itself.

Limits:

- An agent is recognised by its program: `claude.exe`, `codex.exe`, `opencode.exe`, `grok.exe`,
  `Cursor.exe`. An agent that runs as a Node.js script appears as Node.js under the busiest apps,
  not as an agent (telling it apart would mean reading command lines, which CodeNotch does not).
- CodeNotch never asks for administrator rights: a process of another user, an elevated one or a
  protected one cannot be ended, and the message says so.
- CPU figures are based on time and can differ slightly from Task Manager's, which also weighs
  the clock speed.
- Sampling stops when you leave the page, close the window or minimise it. Sampling itself costs
  about 0.1 % of the CPU on the development PC (16 threads).

### Taskbar mode

Settings → Appearance → Taskbar → "Show rings in": Notch, Taskbar left or Taskbar right
(`taskbarMode`: `off`, `left`, `right`). The floating notch is then hidden and the cells are drawn
over the free space of the primary taskbar. The strip hides when there is no room, the taskbar is
hidden or an app is full screen.

Limits: only the primary, horizontal, left-to-right taskbar at the bottom or top of the primary
monitor; vertical, secondary and third-party taskbars are not supported. The free space is
measured with UI Automation — nothing is injected into Explorer — and Explorer's layout is not a
public API, so a future Windows build may break the measurement; the strip then hides after
6 seconds.

## Updates

CodeNotch updates itself from a small JSON **manifest**. By default it reads
[`update.json`](update.json) at the root of this repository
(`https://raw.githubusercontent.com/MakFly/codenotch-windows/main/update.json`); Settings →
General → "Update address" (`updateManifestUrl`) points it elsewhere.

It checks at start (in the background, so the **Update** button below appears as soon as the app
opens), then every 6 hours, unless `updateMode` is `off`. An automatic check that fails, often
because the network is not up yet at Windows logon, is retried silently after 15 seconds, 1
minute, 5 minutes, then every 30 minutes until one succeeds, before going back to every 6 hours.
"Check for updates" in Settings → General checks at once in every mode and says "up to date" or
what went wrong; when it finds a version, its "Checking…" toast just goes away. No pop-up or
Windows notification announces a new version. While one is on offer:

- a blue **Update** button sits at the bottom of the settings sidebar, above "Quit CodeNotch",
  with the version; a click downloads it with the progress drawn inside the button, installs it
  and restarts (a failure shows a toast);
- the General → Updates row says "Version 0.3.0 is available", with **Install update** and, when
  the manifest has a release page, a small **Notes** button that opens it;
- the tray menu starts with "Update to 0.3.0", which opens the settings window (hidden while a
  check, download or install runs).

| Mode (`updateMode`) | With a newer version |
|---|---|
| `notify` (default) | The **Update** button and the tray entry above; nothing installs until you click. |
| `auto` | Downloaded in the background and installed when CodeNotch is idle (no Claude Code or Codex session working, settings window not in use), or at the next start. |
| `off` | No automatic check; the button still works. |

**Forced updates.** A running version below the manifest's `min_version` is a required update:
downloaded and installed at once, in every mode, under a toast that cannot be dismissed.

<details>
<summary><b>How an update is installed</b></summary>

1. The zip is downloaded to `<data folder>\updates\<version>\` (https only; redirects never to a
   non-https address). Its size and SHA-256 must match the manifest, or it is deleted and the
   update fails.
2. `codenotch.exe` and `codenotch-hook.exe` are unpacked from it by file name (paths inside the zip
   are ignored); nothing else is kept, and nothing is run.
3. Windows cannot overwrite a running exe but can rename it: each installed exe is renamed
   `<name>.old` and the new one moved into the install folder (the folder of the running
   `codenotch.exe`). A rename is retried for 2 seconds. Any failure puts the old files back.
4. The new `codenotch.exe` is started with `--updated-from=<old version> --wait-pid=<old pid>`; it
   waits for the old process to exit, deletes the `.old` files and the package, and shows "Updated
   to …". If it cannot be started, the old files are put back. If a restart does not run the
   expected version, that version is reported and never installed automatically again.

The update toasts ("Checking…", "up to date", errors, "Required update…", "Restarting…",
"Updated to …") appear in the settings window when it is open, otherwise in a small click-through
window at the top centre of the notch's screen. An exe running from a cargo `target\` folder never
updates itself ("Self-update is off for development builds."); `CODENOTCH_UPDATE_ALLOW_DEV=1`
allows it.

A hot reload session (`make dev`) checks for updates like any build but never installs one, even
with `CODENOTCH_UPDATE_ALLOW_DEV=1`: it runs from a copy of the exes in `.dev\bin`. A required
update is shown there as a plain offer and nothing downloads on its own. **Update** does a dry
run: the real download and checks (size, SHA-256, package) with the progress in the button, into
a temporary folder deleted right after; no file is replaced, nothing restarts, and nothing is
written to `<data folder>\updates`. The button then reads "Downloaded, not installed (dev mode)",
as does the General row; a click runs it again, "Check for updates" goes back to the plain offer.
A failed download or check is reported as usual.

</details>

### Manifest format

```json
{
  "version": "0.2.0",
  "min_version": "0.1.0",
  "published_at": "2026-12-01",
  "notes": "Short release notes.",
  "notes_url": "https://github.com/MakFly/codenotch-windows/releases/tag/v0.2.0",
  "windows_x64": {
    "url": "https://github.com/MakFly/codenotch-windows/releases/download/v0.2.0/CodeNotch-0.2.0.zip",
    "sha256": "<64 hex digits: SHA-256 of the zip>",
    "size": 12345678
  }
}
```

| Field | Meaning |
|---|---|
| `version` | Latest version, semantic versioning (a leading `v` is accepted), compared with strict semver precedence: `1.1.0-rc.1` < `1.1.0` < `1.10.0`. Required. |
| `min_version` | Optional. A running version below it updates without asking. |
| `published_at`, `notes` | Optional, informational. |
| `notes_url` | Optional release page for the **Notes** button (https only). |
| `windows_x64` | The package, as `make dist` builds it: a zip holding `codenotch.exe` (required) and `codenotch-hook.exe`. `url` (https), `sha256` (hex), `size` (exact bytes). Needed only when `version` is newer than the running one. |

One file per channel; unknown fields are ignored.

<details>
<summary><b>Testing an update locally</b></summary>

`CODENOTCH_UPDATE_URL` overrides the manifest address and also accepts `file:///C:/…/update.json`
or a plain path (local files are otherwise accepted only by debug builds), with a `file:///` zip URL
inside. In a debug build, `CODENOTCH_UPDATE_PRETEND_VERSION=0.0.9` makes the updater believe it
runs 0.0.9 (not passed to the restarted exe). With `--demo`, the updater runs only when
`CODENOTCH_UPDATE_URL` is set.

To see the sidebar's **Update** button and try it without installing anything, pretend to run an
older version in a hot reload session (debug build, environment passed through by `make dev`):

```powershell
$env:CODENOTCH_UPDATE_PRETEND_VERSION='0.1.0'; make dev
```

The published `update.json` (0.2.0, `min_version` 0.1.0) is then a plain, not required, offer;
it appears after the first automatic check (at start) or at once with "Check for updates", and
**Update** downloads and verifies the real package without installing it.

A dry run: copy `codenotch.exe` and `codenotch-hook.exe` to a scratch folder, zip a second copy as
`CodeNotch-0.1.0/…`, write a manifest with its SHA-256 and size (add `"min_version": "0.1.0"` to
make it install without a click), then start the copy with `CODENOTCH_DATA_DIR`,
`CODENOTCH_UPDATE_URL`, `CODENOTCH_UPDATE_PRETEND_VERSION=0.0.9` and `--demo`.

</details>

## Configuration

Everything is set from the settings window. The files below are for reference, scripting and
troubleshooting.

### Where data lives

The data folder is `%APPDATA%\dev.kev.smashtoken` (the folder earlier versions already used).
`CODENOTCH_DATA_DIR` replaces it when set and not empty.

| File | Written by | What it holds |
|---|---|---|
| `config.gpui.json` | app | Accounts and settings. Saved atomically. Unknown keys are kept. |
| `config.gpui.unreadable-<date>-<time>.json` | app | A copy of a `config.gpui.json` that could not be loaded, made just before an explicit save replaces it. Earlier copies are kept. |
| `state.json` | app | Last reading per account, rate-limit back-off deadlines, alert bookkeeping. |
| `history.jsonl` | app | One line per quota window per fresh reading: `{"a":"<account id>","l":"<window label>","t":<unix secs>,"u":<percent used>,"r":<reset time or null>}`. Pruned to `historyHours`, except samples of a window whose period has not ended yet (kept up to 32 days, thinned to one per 10 minutes) so weekly and monthly forecasts see their whole period. |
| `analytics-cache.json` | app | Incremental index of the transcripts: per file, bytes read, model, working directory, hourly token counts. No message content. |
| `analytics-remote-<id>.json` | app | Only for a [remote machine](#other-machines-ssh): the same index for that machine's transcripts (keyed by profile and relative path, or Codex session name), last successful read. Kept when the machine is disabled; deleted when you remove the machine. |
| `analytics-remote-<id>.unreadable-<unix time>.json` | app | A remote index that could not be read, moved aside (it may hold history the machine no longer has) before a new one is started. |
| `auth_token` | app | The hook server token (64 hex characters). |
| `logs\codenotch.log` | app | The log, rotated at 1 MiB to `codenotch.1.log` … `codenotch.3.log`. |
| `updates\` | app | Downloaded update packages, removed after a successful update. |
| `teams.json` | app | Only once paired with a team ([Team sync](#team-sync)): server origin, team id and name, device id, consent version, data epoch, first hour that may be sent, backfill agreement, last send, and the counters needed to send each figure once. No token. |
| `teams-outbox.jsonl` | app | Only while paired and Team sync is on: events waiting to be sent, first line binding the file to one pairing. Deleted when you detach, and when the pairing it is bound to changes. Capped at 10 000 events / 20 MB. |
| `pricing.json` | you (optional) | Model price overrides for analytics. |
| `glm.json` | you (optional) | A z.ai key file. |
| `glyphs\<provider id>.svg` or `.png` | you (optional) | Replaces the built-in provider mark. |
| `qoder-sdk\` | you (optional) | The Qoder sidecar and its Node SDK. |

For `glm.json` and `qoder-sdk\`, the older folder `%APPDATA%\codenotch\` is also searched.
`config.gpui.json` and `history.jsonl` files from the 0.2.x and 0.3.0 apps keep working: every key
keeps its name and meaning, unknown keys survive a save, and a bad value for a choice setting falls
back to its default instead of failing the whole file.

Outside the data folder, the app writes only:

- Windows Credential Manager generic credentials `CodeNotch/telegram-token`,
  `CodeNotch/discord-webhook` and `CodeNotch/account/<account id>`, when you save a secret, and
  `CodeNotch/teams-device-token` while the PC is paired with a team;
- `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `CodeNotch` = `"<exe>" --silent`,
  when "Open CodeNotch at login" is on (turning it on also clears a "disabled" flag Task Manager
  may have set under `…\Explorer\StartupApproved\Run`);
- `HKCU\Software\Classes\AppUserModelId\dev.kev.CodeNotch`, so Windows accepts the app's
  notifications;
- Claude Code's `settings.json`, only when you install or remove the [hooks](#claude-code-hooks);
- `~\.claude-<n>\`, only when you use "Add a Claude account" (removed again if the sign-in does not
  leave a credential).

### Settings reference

All settings live under `settings` in `config.gpui.json`. Keys are camelCase.

<details>
<summary><b>Keys from 0.2 and 0.3 (names frozen)</b></summary>

| Key | Meaning | Default |
|---|---|---|
| `language` | UI language: `en` or `fr`. `auto`, `system` or empty follow the Windows UI language. Anything else falls back to English. | `"en"` |
| `theme` | `system`, `light` or `dark`. Applies to the notch, its cards, the reset cards and the settings window. | `"system"` |
| `pollSeconds` | Automatic refresh period in seconds, clamped to 30–300. | `60` |
| `notifications` | Master switch for threshold, forecast and reset alerts. | `true` |
| `alertPercent` | Watch threshold in percent used (also the "watch" colour), clamped to 1–99. | `80` |
| `widget` | Legacy "show the notch". `false` means hidden when `showMode` is absent. | `true` |
| `widgetPosition` | Screen edge: `left`, `right`, `top`, `bottom`. | `"right"` |
| `autoHide` | Legacy 0.3 "expand on hover". Kept for round trip; not used. | `true` |
| `hideInFullscreen` | Legacy 0.3 "hide in full screen". Kept for round trip; `foldForFullScreen` is used instead. | `true` |
| `gameMode` | Hide everything and stop non-critical alerts. | `false` |
| `widgetPlacement` | `{ "monitor": "<device name, empty = primary>", "x": 1.0, "y": 0.5 }`. `y` is the position along the edge, 0–1. `x` is legacy and not used. | `{"monitor":"","x":1.0,"y":0.5}` |
| `onboardingDone` | Whether the first-run onboarding was finished. Absent: existing accounts count as onboarded. | absent |
| `criticalPercent` | Critical threshold in percent used, clamped to (watch + 1)–100. | `95` |
| `forecastAlerts` | Forecast alerts on or off. | `true` |
| `forecastMinutes` | Forecast lead time in minutes. | `30` |
| `resetAlerts` | Desktop notification when a window resets. | `true` |
| `criticalInFullscreen` | Let critical alerts through while a full-screen app is in front. | `true` |
| `telegramEnabled` | Send alerts to Telegram. | `false` |
| `telegramChatId` | Telegram chat id (the bot token is not stored here). | `""` |
| `discordEnabled` | Send alerts to Discord. | `false` |
| `launchAtStartup` | Open CodeNotch at login. | `false` |
| `trayShowsUsage` | Show the highest usage as a bar on the notification-area icon. The tooltip lists exact percentages. | `true` |
| `hotkey` | Global shortcut, for example `"Ctrl+Alt+N"`. `null` = none. | `null` |
| `historyHours` | Hours of history kept in `history.jsonl`. | `24` |
| `analyticsDays` | Analytics period in days. | `7` |
| `usdToEur` | Conversion rate for costs in EUR. | `0.92` |
| `planPricesEur` | Plan prices in EUR per month. Keys: `"<Provider> <plan>"` (`"Claude Max"`) or the provider name alone. Values: a number or a numeric string. Readers also accept an account id, account name, bare plan name or provider id. | `{}` |

</details>

<details>
<summary><b>Keys added in 0.1.0 (all optional)</b></summary>

| Key | Meaning | Default |
|---|---|---|
| `notchSize` | `small` (0.8×), `medium` (1.0×), `large` (1.25×). | `"medium"` |
| `showMode` | `always`, `hover` (folded tab until hovered) or `hidden` (no pill; the tray icon stays and reset cards still appear). Absent (0.3 file): `hover`, or `hidden` when `widget` is `false`. | `"hover"` on a fresh install |
| `foldForFullScreen` | Fold the pill while a full-screen app is in front of its monitor. | `true` |
| `adaptivePill` | The folded pill turns dark or light from the brightness behind it. | `false` |
| `notchAlwaysDark` | Legacy "notch always dark". Kept for round trip; ignored: the notch and its cards follow `theme`. | `true` |
| `weeklyRing` | Second ring for the weekly window: `off`, `inside`, `outside`. | `"off"` |
| `weeklyRingDashed` | Draw the weekly ring dashed. | `false` |
| `showRemaining` | Show remaining instead of used (the colour still grades the used share). | `false` |
| `showUsagePace` | Show the usage pace figure on the card. | `false` |
| `showForecast` | Show the exhaustion forecast on the card and the Accounts page. | `true` |
| `colorTransition` | Ring colour change: `hard_step` or `ramp`. | `"hard_step"` |
| `taskbarMode` | `off`, `left`, `right` (see [Taskbar mode](#taskbar-mode)). | `"off"` |
| `resetCards` | On-screen card when a window renews. | `true` |
| `resetSound` | Play the system sound with the reset card. | `true` |
| `providerOrder` | Provider ids in display order, completed with the default order. Empty = default. | `[]` |
| `hiddenAccounts` | Account ids that are fetched but not drawn on the notch. | `[]` |
| `removedAccounts` | Detected accounts you removed (`provider`, `profilePath`, `name`), so discovery does not add them back. "Removed accounts" in the settings adds one again. | `[]` |
| `hooksEnabled` | Claude Code hooks installed; the hook server runs while on. | `false` |
| `hookPort` | Hook server port on 127.0.0.1. | `48666` |
| `updateMode` | `notify`, `auto` or `off` (see [Updates](#updates)). Absent (older file): `off` when `updateChecks` is `false`, else `notify`. | `"notify"` |
| `updateManifestUrl` | Update manifest address (https). Absent or empty: the official `update.json`. | absent |
| `updateChecks` | Legacy switch, superseded by `updateMode` and kept in sync with it (`false` exactly when the mode is `off`). | `true` |
| `antigravityLimit` | Antigravity lane: `automatic`, `5h`, `weekly`. | `"automatic"` |
| `antigravityModel` | Antigravity model family: `gemini` or `3p` (Claude and GPT models). | `"gemini"` |
| `settingsSidebarCollapsed` | Settings window: sidebar collapsed to its icon rail (toggle button or Ctrl+B). A window narrower than 900 px shows the rail without changing this key. | `false` |
| `teamsSyncEnabled` | [Team sync](#team-sync). While `false`, nothing is sent, no Teams file is created and no Teams thread runs. Not written while `false`. | `false` |
| `teamsEndpoint` | Teams server origin, `https://host[:port]` (`http://` only to `localhost`, `127.0.0.1` or `[::1]`); no path, query or user info. Empty: the official server — none is built in yet, so pairing needs this key. Not written while empty. | `""` |
| `teamsExcludedAccounts` | Account ids never shared with the team. Not written while empty. | `[]` |
| `remoteMachines` | [Other machines](#other-machines-ssh) whose Claude Code / Codex usage Analytics also counts, read over SSH. Each entry: `id` (stable, `[a-z0-9-]`, names the cache file), `name`, `sshHost` (an alias from `~/.ssh/config`, `host` or `user@host`; letters, digits and `. _ @ : -` only, never starting with `-`), `enabled` (default `true`; `false` keeps the cache file and hides its figures), `samePlans` (default `true`: counts in the plan comparison and the forecasts). Managed in Settings → Analytics → Machines. Not written while empty. | `[]` |

Default provider order: `claude`, `codex`, `glm`, `opencode`, `commandcode`, `cursor`, `grok`,
`copilot`, `antigravity`, `qoder`, `custom`.

</details>

<details>
<summary><b>Account keys</b></summary>

Each entry of `accounts`:

| Key | Meaning |
|---|---|
| `id` | Stable unique id. |
| `name` | Name shown to you. |
| `provider` | `claude`, `codex`, `glm`, `opencode`, `commandcode`, `cursor`, `grok`, `copilot`, `antigravity`, `qoder`, `custom`. `gemini` is read as Antigravity, `zai` and `z.ai` as GLM. An unknown value is kept as it is. |
| `enabled` | Disabled accounts are neither fetched nor shown. |
| `profilePath` | The provider's profile folder. Empty = the provider's default folder. |
| `endpoint` | Custom JSON endpoint URL. Any account with an endpoint is read as a custom endpoint. |
| `secretEnv` | The **name** of an environment variable holding the token, never the token itself. |
| `hasSecret` | Informational flag. |

</details>

### pricing.json

Add or override model prices in `<data folder>\pricing.json`:

```json
{
  "models": {
    "gpt-7-nova":      { "input": 1.25, "output": 10.0, "cacheRead": 0.125, "cacheWrite": 1.25 },
    "claude-opus-5-5": { "input": 4.0, "output": 20.0, "cacheRead": 0.2, "cacheWrite": 5.0, "cacheWrite1h": 8.0 },
    "claude-opus-4-1": null
  }
}
```

- Keys are model ids, normalised like transcript ids (lower case; prefixes such as `anthropic.` or
  `openai/`, date suffixes such as `-20250514` or `@20250514`, Bedrock `-v1:0` and `[1m]` tags
  removed), then matched exactly: `gpt-5` never prices `gpt-5-pro`.
- Every rate is USD per million tokens. `input`, `output`, `cacheRead` and `cacheWrite` (5-minute
  cache writes) are required; `cacheWrite1h` is optional and defaults to `cacheWrite`. The
  snake_case spellings `cache_read`, `cache_write`, `cache_write_1h` are accepted too.
- An entry missing a required rate is ignored (and logged). `null` removes a built-in price. An
  unreadable file is ignored (and logged).

### Environment variables

<details>
<summary><b>Every variable the app reads</b></summary>

| Variable | Effect |
|---|---|
| `CODENOTCH_DATA_DIR` | Use this folder instead of `%APPDATA%\dev.kev.smashtoken`. Also gives the instance lock its own name, so a test copy can run beside the installed one. Read by `codenotch-hook.exe` too. |
| `CODENOTCH_NO_SPAWN` | `1` = start no child process: no Claude/Grok renewal, no sign-in window, no `codex.exe app-server`, no `gh`, no Antigravity CLI, no Qoder sidecar, no PowerShell or `netstat` probes, no `ssh` for remote machines. |
| `CODENOTCH_NOTCH_NO_REGION` | Any value other than `0`: the notch window is not clipped to its visible shapes. For diagnosing the notch window. |
| `CODENOTCH_TELEGRAM_TOKEN` | Telegram bot token. Wins over Credential Manager. |
| `CODENOTCH_DISCORD_WEBHOOK` | Discord webhook URL. Wins over Credential Manager. |
| `CODENOTCH_QODER_SIDECAR` | Path of `qoder-usage.cjs`, searched first. |
| `CODENOTCH_QODER_NODE` | Path of `node.exe` for the Qoder sidecar. |
| `CODENOTCH_UPDATE_URL` | Update manifest address, instead of the setting. Also accepts `file://` URLs and paths. With `--demo`, starts the updater. |
| `CODENOTCH_UPDATE_ALLOW_DEV` | `1` = allow self-update of an exe running from a cargo `target\` folder (never in a hot reload session). |
| `CODENOTCH_UPDATE_PRETEND_VERSION` | Debug builds only: the version the updater compares with (dry runs). |
| `CLAUDE_CONFIG_DIR` | An extra Claude Code profile folder for the hooks installer, and the default Claude folder for analytics. |
| `CODEX_HOME` | The Codex folder for analytics and activity, instead of `~\.codex`. |
| `XDG_DATA_HOME` | OpenCode's data folder parent. |
| `GH_CONFIG_DIR`, `XDG_CONFIG_HOME` | Where GitHub CLI's `hosts.yml` is looked for. |
| `GH_TOKEN`, `GITHUB_TOKEN` | GitHub token for Copilot. |
| `GLM_API_KEY` | z.ai key. |
| `COMMAND_CODE_API_KEY` | Command Code key. |
| `HTTPS_PROXY`, `HTTP_PROXY` (and lower-case), `NO_PROXY` | Proxy. When none is set, the app copies the Windows (WinINet) proxy into them at start, and sets `NO_PROXY` to loopback plus the Windows bypass list. |
| any name in an account's `secretEnv` | That account's token. |

`PATH`, `ProgramFiles`, `ProgramFiles(x86)` and `SystemRoot` are read to find provider CLIs and
system tools. `CODENOTCH_CLAUDE_CLI` is set by the app for its own sign-in window; it is not an
input.

</details>

## Privacy and security

**Read locally, never uploaded:** your providers' sign-in files (read-only), Claude Code and Codex
transcripts (usage numbers, model ids, working directories and timestamps only — never message
content), and the app's own history, state and analytics index.

While the [System page](#system-page) is open it reads the running processes (names, paths, CPU
and memory; never command lines) and the listening TCP ports. They stay in memory for the page: never
saved, logged or sent, Team sync included.

**Sent over the network:**

- to each provider's own usage endpoint, with that provider's credential only: `api.anthropic.com`,
  `chatgpt.com`, `cli-chat-proxy.grok.com`, `cursor.com`, `api2.cursor.sh` (Grok Build: plan
  info, the xAI token exchange and the Cursor plan's usage), `api.github.com`, `opencode.ai`,
  `api.commandcode.ai`, `api.z.ai` or `open.bigmodel.cn`, and your custom endpoint. Antigravity is
  read through its CLI or a loopback address; the Qoder SDK makes its own requests;
- alerts to `api.telegram.org` and your Discord webhook, only when you turn them on;
- the update manifest (`raw.githubusercontent.com` by default) and, when you update, the package
  from the address it gives (GitHub release assets by default);
- quota figures and hourly token counts to your team's CodeNotch Teams server, only when you turn
  on [Team sync](#team-sync) and pair this PC;
- an SSH connection to each [remote machine](#other-machines-ssh) you add, through your own
  OpenSSH client and keys: it carries a read-only script to the machine and brings back usage
  numbers, model ids, working directories, timestamps and transcript names. Prompts, answers, code
  and tool output stay on the machine. The host key is never accepted on your behalf.

There is no telemetry, analytics beacon or crash reporting.

### Team sync

The Settings > Teams page (and `--settings-page=teams`) appears once a team server is configured:
an official origin compiled in, or a non-empty `teamsEndpoint`.

Off by default. While it is off, or while the PC is not paired, CodeNotch makes no Teams request,
creates no Teams file and runs no Teams thread. `--demo` and `--once` never use it.

**Pairing.** Settings > Teams: turn on Team sync, set the server address (`teamsEndpoint`), paste
the invite link your team admin sent and press Connect. The app first shows the team name, what the
team sees (usage by member name) and the server, with the lists below; nothing is paired until you
press "Accept and connect". An invite link is only accepted for the configured server: a link to
any other host is refused before any request. The device token the server returns is stored in
Credential Manager (`CodeNotch/teams-device-token`) and only ever sent to that server, which must
answer directly (redirects are not followed).

**What leaves this PC**, for the Claude and Codex accounts you share (each can be excluded):

- tool, plan code, quota windows (closed ids such as `session` or `seven_day`) with percent used,
  reset time and length;
- token counts per model and UTC hour (input, output, cache read, cache write), from scan roots
  that belong to exactly one shared account; hours before pairing only with the separate "Include
  the 45 days before pairing" agreement;
- an account reference derived on this PC from a random device id (not an account name or
  e-mail), the app version, and queue counters;
- when you declare it: who pays for a shared account's plan (your company, or you without
  reimbursement) and, if you pay, the monthly price you enter.

Every value sent is checked against a closed list; an unknown model or plan is sent as
`unknown`.

**What never leaves this PC**: prompts, code and model responses; file paths, folder, project and
repository names; sign-in e-mails, logins and provider tokens; accounts you do not share and every
other provider.

**Sending.** One background thread, started only while Team sync is on and the PC is paired, keeps
a durable queue (`teams-outbox.jsonl`) and sends batches of at most 100 events / 64 KiB at most
once a minute, with back-off (30 s doubling to 15 min, `Retry-After` honoured). It never triggers a
provider refresh of its own. A revoked device, or a team that changed what it sees, stops sending
until you act; a server that asks for a newer app pauses sending for 6 hours. The Teams page shows
why.

**Detach this device** deletes the device token, `teams.json` and the queue from this PC (and tells
the server when Team sync is on). **Delete my data on the server** asks the server to erase what
this member sent; sync goes on from then.

<details>
<summary><b>Security details</b></summary>

- **Hook server**: bound to `127.0.0.1` only. It accepts only `POST /event` with the token from
  `auth_token` (compared in constant time), rejects non-loopback `Host` and `Origin` headers and
  cross-site browser requests, and caps headers at 16 KiB and bodies at 256 KiB.
- **Secrets** (Telegram token, Discord webhook, account tokens) are kept in Windows Credential
  Manager or read from environment variables. They are never written to `config.gpui.json`,
  `state.json`, history, snapshots or logs, and their `Debug` output is `***`. The config stores
  only the name of a token's environment variable. The Telegram chat id is the exception: it is
  stored in the config, and hidden from debug output and logs.
- **Logs** are redacted before writing (bearer tokens, `token=` style values, Telegram bot tokens,
  long letter-and-digit runs). `doctor` prints presence only.
- **Child processes** (provider CLIs, `gh`, PowerShell, `netstat`, Node) run hidden, with a
  timeout, and not at all with `CODENOTCH_NO_SPAWN=1`.
- **Updates** are accepted only over https and only when the package's size and SHA-256 match the
  manifest. The binaries are not code-signed.
- **Links** opened from the app must be `http` or `https`. "Open data folder" shows a folder and
  never runs a file.
- Grok sessions are sent only when issued by `https://auth.x.ai`. Grok Build keeps a strict token
  boundary, checked in one place: a Cursor JWT (no issuer, or a `cursor.com` / `cursor.sh` one)
  goes only to `https://api2.cursor.sh` (and the desktop app's cookie only to
  `https://cursor.com`); an xAI token (minted from it, or issued by `https://auth.x.ai`) only to
  `https://cli-chat-proxy.grok.com`. No redirect is followed. The minted token stays in memory,
  is never written or logged; of a JWT only `sub`, `exp` and `iss` are decoded. Pool keys saved in
  `state.json` are a hash of the account subject, never an e-mail or a token, and are never sent
  to Teams. The Antigravity loopback client accepts a self-signed certificate for `127.0.0.1`
  only.

</details>

## Troubleshooting

- **Log**: `<data folder>\logs\codenotch.log` (`make logs` shows its end). Debug builds log at
  debug level, release builds at info level.
- **What does the app see?** Run `codenotch.exe doctor`. It is read-only and prints no secrets.
- **Readings without side effects**: `$env:CODENOTCH_NO_SPAWN = "1"; codenotch.exe --once`.
- **Try with a clean data folder**: set `CODENOTCH_DATA_DIR` to an empty folder. In development,
  `make dev FRESH=1` starts the hot reload session on an empty `.dev\state` (onboarding and
  default settings again).
- **Notch drawing or mouse problems**: start with `CODENOTCH_NOTCH_NO_REGION=1` to see whether
  the window region is involved.
- **Build fails with "Access is denied (os error 5)"**: a running `codenotch.exe` locks its file.
  Quit it from the tray or run `make stop`.
- **"codenotch-hook.exe was not found" when installing hooks**: build the hook
  (`cargo build -p codenotch-hook`, or `--release`) so it sits next to `codenotch.exe`.
- **Config unreadable**: the app starts on defaults, shows the error and never writes the file on
  its own (discovery, sign-in, hooks). The original stays in place until you save the settings
  yourself; that save first copies it to a new `config.gpui.unreadable-<date>-<time>.json` and is
  refused if the copy fails.
- **Hook server port taken by another program**: the hook server's state is not shown in the UI
  yet. Quit CodeNotch, set `hookPort` in `config.gpui.json` to a free port and start it again; the
  helper reads the port on every call, so the hooks do not need to be reinstalled.

## Development

**Requirements:** Windows, [rustup](https://rustup.rs) with the MSVC toolchain, PowerShell 5.1 or
later, and optionally GNU Make 4.x for Windows (`winget install ezwinports.make`) for the `make`
targets. Hot reload also requires Bun.

The Rust version is pinned in [`rust-toolchain.toml`](rust-toolchain.toml) (with `rustfmt`,
`clippy` and the `x86_64-pc-windows-msvc` target); rustup installs it on the first `cargo` call,
and CI and the release workflow use the same file. To bump it, set `channel` to the new stable
version (`rustup check` shows it), run `make ci` and fix any new clippy lints, then commit the file.

```powershell
make demo        # debug build, then the GUI on made-up figures (no engine, no network)
make dev         # rebuild on save and restart the debug app (alias: make hot); FRESH=1 = clean data
make ci          # fmt-check + clippy -D warnings + tests: run before every push
```

`cargo build` alone builds only the app (the workspace's default member). Build both executables
with `cargo build --workspace` or `cargo build --release -p codenotch -p codenotch-hook`.
`codenotch-hook.exe` must sit next to `codenotch.exe`.

Use `make check` while editing Rust and build when you need to run the app. The dev profile
keeps source locations in workspace backtraces and omits dependency debug symbols. Incremental
compilation is disabled so repeated edits do not accumulate incremental build state.
To reclaim existing debug and test artifacts after changing profiles, stop any local builds
or hot reload sessions, inspect `cargo clean --profile dev --dry-run`, then run `make clean-dev`.
Use `cargo build -j 2` or `CARGO_BUILD_JOBS=2` in your environment if compiler processes use
too much RAM. Lowering the job count limits concurrent compilation.
For new GPUI projects, see the [Rust + GPUI Windows starter](https://github.com/MakFly/rust-gpui-windows-starter).

Hot reload keeps the current app running during compilation and after a failed build. It runs
copies of both executables from `.dev\bin` (so cargo can relink `target\`) on its own data folder,
`.dev\state` at the repository root (git-ignored, kept by `cargo clean`): settings, onboarding,
accounts, history and the analytics cache are kept from one `make dev` to the next, apart from
the installed app's `%APPDATA%\dev.kev.smashtoken`. A `CODENOTCH_DATA_DIR` already set in your
environment is used instead. `make dev FRESH=1` (or `--fresh`) deletes `.dev\state` first, and only
that folder (never a `CODENOTCH_DATA_DIR`, nor a link or junction, nor anything outside the
repository): the way to see the onboarding again. The watcher ignores `.dev`.

The session checks for updates but never installs one (see [Updates](#updates)). It never
touches "Open at login" (the Windows Run entry belongs to the installed app; the setting is only
saved), but **Install hooks** in a session does point Claude Code's hooks at
`.dev\bin\codenotch-hook.exe` (Claude Code's settings are shared): reinstall them from the
installed app afterwards. A second `make dev` at the same time shares `.dev\state`: its app sees
the first one running (instance lock), asks it to open its settings and exits, so only one
instance ever uses the folder.

Ctrl+C (or a rebuild) closes stdin of the app, which then quits through its normal shutdown:
pending settings edits are sent, the config and state are written, then it exits. If Windows
Make asks to terminate the batch job, confirm the prompt; make may report exit code 130 for the
interrupt. To run hot reload directly, use `bun run scripts/hot.ts -- --demo` (`--fresh` before
`--`).

<details>
<summary><b>All <code>make</code> targets</b></summary>

`make` alone prints this list.

| Target | What it does |
|---|---|
| `make build` | Debug build of the whole workspace (app and hook in `target\debug`). |
| `make release` | Release build of `codenotch.exe` and `codenotch-hook.exe`. |
| `make hook` | Debug build of `codenotch-hook.exe` only. |
| `make check` | `cargo check --workspace`. |
| `make demo` | Debug build, then `--demo`. |
| `make run` | Debug build, then start the real app. |
| `make hot` / `make dev` | Rebuild on changes to `crates/`, `Cargo.toml`, `Cargo.lock` or `.cargo/`, then restart the debug copy (`.dev\bin`) on its kept data folder `.dev\state` after a successful build. `FRESH=1` deletes `.dev\state` first. |
| `make run-release` | Release build, then start the real app. |
| `make settings` | Debug build, then start with the settings window open. |
| `make once` / `make once-safe` | Debug build, then `--once` (`once-safe` sets `CODENOTCH_NO_SPAWN=1`). |
| `make doctor` | Debug build, then `doctor`. |
| `make version` | Debug build, then `--version`. |
| `make test` | `cargo test --workspace`. |
| `make test-crate CRATE=<package>` | `cargo test -p <package>`. |
| `make lint` | `cargo clippy --workspace --all-targets -- -D warnings`. |
| `make fmt` / `make fmt-check` | `cargo fmt --all` / `cargo fmt --all -- --check`. |
| `make ci` | `fmt-check`, `lint` and `test`. |
| `make dist` | Release build, then `dist\CodeNotch-<version>\` and its `.zip` ([`scripts/dist.ps1`](scripts/dist.ps1)). |
| `make update-manifest` | Write `update.json` from the zip ([`scripts/update-manifest.ps1`](scripts/update-manifest.ps1)). |
| `make install` / `make uninstall` | Copy both release executables to `%LOCALAPPDATA%\Programs\CodeNotch` / remove them. |
| `make stop` | Kill every running `codenotch.exe` (a running exe makes the next build fail to link). |
| `make logs` | Show the end of the log (`TAIL=50`, `FOLLOW=1` to keep following). |
| `make data-dir` | Print the data folder path (`make dev` uses `.dev\state` instead). |
| `make clean-dev` | Remove debug and test build artifacts while keeping release builds and `dist\`. |
| `make clean` | `cargo clean` and remove `dist\`. |
| `make size` / `make loc` | Size of the release executables / lines of Rust per crate. |

Variables: `ARGS=...` adds arguments to the run targets (`make hot ARGS=--demo SAFE=1`), `SAFE=1`
sets `CODENOTCH_NO_SPAWN=1` for them, `FRESH=1` makes `hot`/`dev` start from an empty
`.dev\state`, `CRATE=` picks the package for `test-crate`, `INSTALL_DIR=` changes the install
folder, `CARGO=` the cargo executable.

</details>

### Project layout

| Crate | Package | Role |
|---|---|---|
| [`crates/core`](crates/core) | `codenotch-core` | Shared model, config, paths, history, state, secrets API, HTTP client, i18n, formatting, logging. No GPUI, no Win32. |
| [`crates/providers`](crates/providers) | `codenotch-providers` | Claude, Codex, Grok and the custom JSON endpoint. |
| [`crates/providers-extra`](crates/providers-extra) | `codenotch-providers-extra` | Cursor, Copilot, OpenCode, Command Code, GLM, Antigravity, Qoder. |
| [`crates/notify`](crates/notify) | `codenotch-notify` | Threshold, forecast and reset alerts; Windows toasts, Telegram, Discord. |
| [`crates/analytics`](crates/analytics) | `codenotch-analytics` | Token and cost analytics from local Claude and Codex transcripts, and from other machines' over SSH (`remote`, with the read-only script `codenotch_remote.py` and the `remote_check` example). |
| [`crates/activity`](crates/activity) | `codenotch-activity` | Hook server, transcript watcher, hooks installer, busy state. |
| [`crates/hook`](crates/hook) | `codenotch-hook` | `codenotch-hook.exe`, the helper Claude Code calls. |
| [`crates/platform`](crates/platform) | `codenotch-platform` | Win32 services: full-screen detection, autostart, hotkey, tray, single instance, Credential Manager, taskbar measurement, the System page's sampling (`monitor`, with the `monitor_cost` example). |
| [`crates/ui-kit`](crates/ui-kit) | `codenotch-ui-kit` | GPUI shared kit: UI model, theme, bundled Inter font and Lucide / Tabler icons, ring painter, controls, toasts, overlay windows. |
| [`crates/ui-notch`](crates/ui-notch) | `codenotch-ui-notch` | Notch pill, hover card, reset card, taskbar strip, provider marks. |
| [`crates/ui-settings`](crates/ui-settings) | `codenotch-ui-settings` | Settings window (including the Teams and System pages), onboarding, analytics view. |
| [`crates/teams-schema`](crates/teams-schema) | `codenotch-teams-schema` | Team sync event contract: closed value sets, validation, JSON schema. |
| [`crates/teams`](crates/teams) | `codenotch-teams` | Team sync client: privacy filter, durable outbox, revisions, pairing. No UI, no thread of its own. |
| [`crates/engine`](crates/engine) | `codenotch-engine` | Scheduler, back-off, persistence, self-update, the Team sync worker; turns providers, activity and alerts into snapshots. |
| [`crates/app`](crates/app) | `codenotch` | `codenotch.exe`: CLI and wiring. |
| [`vendor/gpui`](vendor/gpui) | `gpui` | GPUI 0.2.2 with ClearType text and pixel-snapped SVGs ([`CODENOTCH.md`](vendor/gpui/CODENOTCH.md)), used through `[patch.crates-io]`; not a workspace member. |

Tests that read the real machine are `#[ignore]`d and never run by default. Run them by hand (read-only,
aggregate output only):

```powershell
cargo test -p codenotch-core -- --ignored real_config
cargo test -p codenotch-analytics --test real_sanity -- --ignored --nocapture
cargo run -p codenotch-providers-extra --example live_check
```

### Continuous integration

[`ci.yml`](.github/workflows/ci.yml) runs on every push to `main` or `develop` and every pull
request targeting them, on `windows-latest`, with the toolchain from `rust-toolchain.toml`: `cargo fmt --check` and `cargo clippy --workspace --all-targets -D warnings`.
The test suite is not run in CI (it is slow to build on hosted runners): run `make ci` (or
`make test`) locally before pushing.

## Releasing

1. Set the new version in [`Cargo.toml`](Cargo.toml) (`[workspace.package] version`), run
   `cargo check` so `Cargo.lock` follows, and add a `## X.Y.Z — YYYY-MM-DD` section to
   [`CHANGELOG.md`](CHANGELOG.md).
2. Run `make ci` (the tests run locally only), commit, push to `main` and wait for CI to pass.
3. Tag and push: `git tag -a vX.Y.Z -m "CodeNotch X.Y.Z"` then `git push origin vX.Y.Z`.
4. [`release.yml`](.github/workflows/release.yml) checks that the tag matches the Cargo version,
   builds the release, packages it with [`scripts/dist.ps1`](scripts/dist.ps1) (the same script
   `make dist` runs) and publishes the GitHub release with the CHANGELOG section as notes and three
   assets: `CodeNotch-X.Y.Z.zip`, its `.sha256` and a ready `update.json`.
5. The update is published automatically: once the release is out, the workflow's
   `publish-manifest` job commits the release's `update.json` to the root of `main` and `develop`
   (`chore: publish update manifest for vX.Y.Z`, nothing if the file is already identical).
   Installed apps pick it up within 6 hours (raw.githubusercontent.com may serve the old file for
   a few minutes). Its `notes` are generic (`CodeNotch for Windows X.Y.Z.`) and `min_version` is
   carried over: to change either, edit the root `update.json` on `main` afterwards (and on
   `develop`) and push.

Without the workflow, `make dist` builds the zip locally, you upload it to the release yourself,
and `make update-manifest` writes `update.json` from that same zip.

Always publish the zip **before** the manifest: a manifest pointing at a missing file makes every
update fail.

## Project status

0.1.0 is the first release of a complete rebuild. The original `MakFly/codenotch-windows`
repository (last version 0.2.1) was lost; a short-lived partial reconstruction, 0.3.0, is kept as
the first commit of this repository. Version numbers restart at 0.1.0 with the rebuild. See
[`CHANGELOG.md`](CHANGELOG.md).

What has been checked:

- The workspace builds and clippy passes in CI; the test suite (several hundred unit and
  integration tests) passes locally.
- The GUI was checked in demo mode (the screenshots above), and the headless modes `--version`,
  `doctor` and `--once` run.
- Existing 0.3 settings files round-trip without losing any key; the analytics indexer was run on
  real Claude Code and Codex transcripts.
- Read live against real accounts: Codex and Grok. The other providers are covered by unit tests
  with simulated responses only.

Not verified yet: live readings for Claude, Cursor, Copilot, OpenCode, Command Code, z.ai,
Antigravity and Qoder; Grok Build unified accounts (the X Subscription weekly pool, the token
exchange, `GetPlanInfo` / `GetCurrentPeriodUsage` and the `%APPDATA%\Grok Build` folder are
covered by simulated answers only; their shapes are undocumented); real Telegram, Discord and Windows notifications; the Claude Code hooks
against a real session; taskbar mode on screen. Reports are welcome in
[Issues](https://github.com/MakFly/codenotch-windows/issues).

Not included: an installer and code signing; sealed ZCode keys for GLM (`enc:v1:` values are
skipped, never decrypted); Antigravity's token in Windows Credential Manager.

## Credits and license

- Design and behaviour after [CodeNotch by Vinz](https://github.com/vinzdg/codenotch) (MIT),
  including its Windows port. This project is a clean re-implementation in GPUI: no code was
  copied.
- Provider marks: SVG files from [lobe-icons](https://github.com/lobehub/lobe-icons)
  (`@lobehub/icons-static-svg`, MIT License, © LobeHub). Their notice and the trademark note are in
  [`crates/ui-notch/assets/glyphs/NOTICE.md`](crates/ui-notch/assets/glyphs/NOTICE.md). The marks
  are trademarks of their owners and identify the product whose usage is shown.
- Look after [T3 Code](https://github.com/pingdotgg/t3code) (MIT, © T3 Tools Inc.): its dark and
  light appearance is reproduced; no code was copied.
- The System page's sampling adapts parts of [RustWTM](https://github.com/RustWTM/RustWTM) (MIT,
  © 2026 Ersin KOÇ): the process list, the GPU and disk counters, the network figures.
- Typeface: [Inter](https://rsms.me/inter/) (SIL Open Font License 1.1), embedded. Icons:
  [Lucide](https://lucide.dev) (ISC License), embedded unmodified, and one
  [Tabler](https://tabler.io/icons) icon (MIT License), its dots filled instead of stroked.
- UI framework: [GPUI](https://github.com/zed-industries/zed) 0.2.2 (Apache License 2.0), vendored
  in `vendor/gpui` with the changes listed in its `CODENOTCH.md`.
- Every licence text is in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md), which ships with
  the release.
- CodeNotch for Windows is released under the [MIT License](LICENSE).
