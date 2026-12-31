# Changelog

## 0.5.0 — 2026-12-31

### Added

- System page (Settings → System, `--settings-page=system`): cards for CPU, memory, GPU, disk and
  network with the last minute as a graph; CPU and memory per AI agent (Claude Code, Codex,
  OpenCode, Grok, Cursor) counting every process it started, each process once for its nearest
  agent; the busiest apps, grouped by full path (the Claude desktop app and Claude Code stay apart),
  each with its own icon (read from its file, or from its package's logo for Microsoft Store
  apps; kept in memory only; a neutral icon when there is none), sorted by CPU or memory and searchable by name or PID; the listening TCP ports with their program,
  PID and reach (this PC only or the network). "End" asks first, names the program (with its folder
  when another program has the same name) and the number of processes, ends only those (a reused PID
  is left alone) and says why when Windows refuses; it is not offered for core Windows processes or
  CodeNotch, and CodeNotch never asks for elevation. Sampling runs only while the page is shown and
  the window is not minimised (sampling itself: about 0.1 % of the CPU on a 16-thread PC). Nothing
  it reads is saved, logged or sent, Team sync included; command lines are never read. `--demo`
  shows made-up processes and cannot end a real one. In English and French.
- Credit and licence for RustWTM (MIT), whose process, counter and network code was adapted.

### Fixed

- Single-line text that is cut with an ellipsis no longer stays reduced to "…" when its first layout
  pass had no width (vendored GPUI, whole app).
- Progress rings no longer show a grey fringe along the inner edge of their track in the light theme.

## 0.4.0 — 2026-12-30

### Added

- Grok Build (Cursor became the Grok Build desktop app on 2026-11-30): the Grok account reads the
  Grok Build CLI 2.x session (`cursor::session` in `~\.grok\auth.json`). An X Subscription
  account (unified) shows its one weekly pool ("Weekly limit", the Grok Build share of it in the
  detail, `Cursor` and `GrokBuild` product lines summed) and the paid additional usage ("$x of
  $y"), with the plan (Plus, Premium, Super, Ultra) from `GetPlanInfo`, never "SuperGrok" from the
  CLI's cache. Not unified: the legacy SuperGrok meter as before, or, without a legacy entry, the
  Cursor plan's monthly usage; a refused session falls back to the legacy entry or "Run grok
  login". Without `cursor::session` nothing changes. The Cursor account reads the same weekly pool
  through the same code when its session is unified, otherwise its usage summary as before.
  One in-memory token exchange serves both accounts; a 429 keeps the last reading and backs off.
  Any Cursor account signed in with a JWT, legacy plans included, is checked on `api2.cursor.sh`
  and may get a short-lived in-memory xAI token, at most about once an hour (a legacy account is
  remembered as such for an hour whatever the xAI side answers). An account once seen unified
  stays so until an answer disproves it: a failed lookup keeps its last weekly reading, never the
  monthly summary.
- New host `api2.cursor.sh` (plan info, token exchange, the Cursor plan's usage). A Cursor JWT is
  only ever sent there (and the desktop app's cookie to `cursor.com`), an xAI token only to
  `cli-chat-proxy.grok.com`, checked in one place; tokens are never logged or written.
- One ring for one pool: a Grok and a Cursor account reading the same pool (same account subject)
  show one ring, one taskbar / tray entry, one hover card, one set of alerts and one Team sync
  reading. The unified pool is shown by the Grok account ("Grok Build" while it keeps its default
  name), a legacy Cursor plan read by both by the Cursor account; when that one is turned off,
  removed or failing the other is shown (an account hidden from the notch gives way to the visible
  one), and a passing failure never splits the ring. Alerts already sent move to the pool's
  bookkeeping, so updating repeats none. Both rows
  stay on the Accounts page, the hidden one saying "Same usage as …, shown once". Its activity
  counts for the shown ring. Readings carry an opaque pool key in `state.json` (a hash, no e-mail
  or token; older files load unchanged).
- List prices of the X Subscription for Grok (and Cursor when read through it): Plus $8, Premium
  $30, Super $100, Ultra $200 a month, as of 2026-12 (docs.grok.com/x-subscription/pricing); the
  other list prices keep their 2026-06 date.
- Analytics counts the Claude Code and Codex tokens and costs of other machines too, read over SSH
  (`remoteMachines`): no live activity, no quotas, nothing installed on or written to the machine,
  no port opened. The system OpenSSH client runs a read-only Python script (standard library,
  3.8+, any login shell, lowest CPU priority) that sends back only usage numbers, model ids,
  working directories, timestamps and ids, never prompts, answers, code or tool output. Reads are
  incremental and resumable (rounds of at most 45 s; a session archived or compressed by Codex is
  never counted twice; `.jsonl.zst` with Python 3.14 or the `zstd` command), one cache file per
  machine (`analytics-remote-<id>.json`) that keeps the history the machine deletes. Every figure
  carries its machine (`machine` on facts, `UsageFilter::machines`); totals count every enabled
  machine, the plan comparison and the forecasts' usual hours only the machines set to the same
  plans (`samePlans`, default on); Team sync never exports remote usage. Clear errors for a missing
  OpenSSH client, a refused key, an unknown or changed host key, an unreachable machine and a
  missing `python3`. `cargo run -p codenotch-analytics --example remote_check -- <host>` reads a
  machine and prints aggregates only.
- Analytics → **Machines**: add a machine by its SSH alias or `user@host` (checked as you type, no
  machine twice; an optional **Test** shows the Python version and the Claude Code / Codex session
  counts found, or the error; Enter adds and the first read starts by itself). Each row shows
  where the reading stands ("First read in progress…", "Read 3m ago · N sessions", or the error
  with the figures already read kept, and the compressed Codex sessions the machine could not
  read), an on/off switch and a "…" menu: Read now, Same subscriptions as this PC, Rename,
  Remove… (asks first: the machine's saved history is deleted from this PC, sessions it already
  deleted cannot be read again, nothing changes on the machine). A caption says what leaves the
  machine.
- Analytics: a machine filter (All machines / This PC / each machine) next to provider and model,
  shown once a machine is configured. It applies to every figure and chart and narrows the
  provider and model choices; it falls back to All when the machine is turned off or removed.
  With one machine picked, the heading gives its API-equivalent cost without the paid comparison
  and the Plans section says it covers every machine sharing the plans; with All, a caption names
  the machines on other subscriptions. The period folds into a select whenever the filters would
  not fit on one line.

### Changed

- Cursor: the desktop app's profile is read from `%APPDATA%\Cursor` while its `state.vscdb`
  exists, else from `%APPDATA%\Grok Build` (both: Cursor's unless it holds no session), with the
  `Local State` key of the same folder; discovery and the Cursor activity follow. An explicit
  `profilePath` still wins. Sign-in texts say "Cursor / Grok Build".
- Accounts: the drag handle of each account row is now always shown, in the text colour, and
  matches the one in shadcn's tables: Tabler's six-dot grip at 12 px, centred in a 28 px grab zone
  8 px from the list edge, with 8 px of clear space before the provider logo (the row content
  moves 28 px right; the floating copy while dragging shows the same grip in the same place).

### Fixed

- Analytics: large figures stay short and readable: billions of tokens read "B" ("Md" in French),
  a figure just under a unit rounds into the next one ("1.0M", never "1000.0k"), amounts of 1,000
  or more drop their cents in the overview, the heading and the By model rows, chart axes show
  "$25k" from 10,000, and session counts are grouped ("2,417").

## 0.3.0 — 2026-12-30

### Changed

- The first automatic update check runs at start instead of 20 s later (on the updater's own
  thread), so the settings sidebar's **Update** button shows as soon as the app opens. An
  automatic check that fails (often no network yet at Windows logon) is retried silently after
  15 s, 1 min, 5 min, then every 30 min until one succeeds, instead of waiting 6 h; a successful
  check, manual or automatic, goes back to every 6 h, and `updateMode` `off` stops the retries.
- New look for every window, after T3 Code's dark and light appearance: neutral surfaces (black
  and #111 in dark, near-white and white in light), a sidebar of 32 px rows meeting the page at a
  hairline, sections as a title over one 12 px-radius surface of hairline rows, and one blue
  primary kept for the primary action, switches that are on, focus and selection. All text is
  set in Inter (bundled; Segoe UI as the fallback) with semibold page headings and tabular
  figures, and the settings icons are Lucide's (the caption buttons keep the Windows glyphs).
  Status text (emerald, amber, red) passes 4.5:1 everywhere; meters, rings and the tray bar use
  the matching fills. The notch pill is black or white with a hairline and its cards take the
  raised surface; Claude's mark is drawn in its own orange.
- Sharper text and icons: the settings window draws text with ClearType when Windows smooths
  text with ClearType (following its subpixel order); the notch, its cards and the toasts keep
  grayscale text, placed on whole pixels at 100 % scaling. Icons and provider marks are rendered
  at their exact size on whole pixels instead of being scaled down from a double-size bitmap.
  This comes from a copy of GPUI 0.2.2 in `vendor/gpui` with these changes
  (`vendor/gpui/CODENOTCH.md`).
- Accounts: the heading says which account runs out first before its reset (or that none does),
  and each account is one row with its plan, a usage meter, the forecast or reset under it, the
  switch and its menu, aligned in columns. Analytics opens with the API-equivalent cost of the
  period against the plan price.
- Buttons (32 px), selects, segmented controls, switches (30 × 18), inputs (a 3 px focus ring),
  sliders, menus, tooltips, toasts and the remove dialog are restyled as one family with hover,
  pressed, focus and disabled states.
- The settings window opens at 1180 × 820 (still fitted to the work area).
- New app icon: a white open ring closed by a blue notch on a near-black tile, drawn from a master SVG
  (`crates/app/assets/codenotch-logo.svg`) with dedicated small frames.
- Third-party notices (T3 Code, Inter, Lucide, GPUI, lobe-icons) are collected in
  `THIRD_PARTY_NOTICES.md`, which now ships in the release folder.
- While a newer version is on offer, the settings sidebar shows a blue **Update** button above
  "Quit CodeNotch" (Apple's button blue in both themes, white text): "Update" over "Version 0.3.0
  available" (or "ready to install"), "Downloading…" with the percent and a darker fill, then
  "Restarting…". It stays through a re-check or a failed download, is an icon with a tooltip on
  the collapsed rail, and works from the keyboard (Tab, Enter or Space). The download's progress
  shows only there (no "Downloading…" toast).
- A new version is no longer announced by a pop-up: the "CodeNotch 0.2.0 is available" toast
  (**Update** / **Notes**) and the Windows notification are gone; the **Update** button replaces
  them. A manual "Check for updates" that finds a version just takes its "Checking…" toast away;
  "up to date", errors, required updates, "Restarting…", failed installs and "Updated to …" still
  show a toast. The release notes moved to a small **Notes** button on the General → Updates row,
  and the "Propose" mode now reads "an Update button appears in this window".
- The tray menu starts with "Update to 0.3.0" ("Mettre à jour vers 0.3.0") while a version is on
  offer, so it can be found with the settings window closed; it opens the settings window and is
  hidden while a check, download or install runs.
- A mouse press anywhere outside the open notch (left, right or middle button) folds it at once,
  with its animation, and closes its card, instead of waiting for the fold delay; the click still
  reaches the app behind (the buttons are polled while the notch is open, no global hook). The
  same goes for a press on the empty parts of the notch's window. In "always" mode only the card
  closes. The notch opens again when the pointer comes back. The taskbar strip's card also closes
  on a press outside the strip and the card.
- Hot reload sessions (`make dev`) now run the updater in a check-only mode: checks work, nothing
  is ever installed (not even with `CODENOTCH_UPDATE_ALLOW_DEV=1`), a required update shows as a
  plain offer and nothing downloads on its own. **Update** there is a dry run: the real download
  and checks (size, SHA-256, package) with the progress in the button, into a temporary folder
  deleted right after, without replacing a file, restarting, or writing to the `updates` folder;
  the button and the General row then read "Downloaded, not installed (dev mode)", a click runs it
  again and a re-check returns to the plain offer. A failed download is reported as usual. An exe
  run from a cargo `target\` folder still answers "Self-update is off for development builds."
  (reworded from "... (running from a target folder)").
- Hot reload sessions keep their data between two `make dev`: the data folder is `.dev\state` at
  the repository root (git-ignored, kept by `cargo clean`) instead of a temporary folder deleted
  on exit, so settings and the finished onboarding stay. A `CODENOTCH_DATA_DIR` already set is
  used instead. `make dev FRESH=1` (`--fresh`) deletes `.dev\state` first, and only that folder.
  The exes run from `.dev\bin` (a copy still running there is moved aside), so hooks installed
  from a session keep pointing at an existing `codenotch-hook.exe`. A session no longer changes
  the Windows "Open at login" entry, which belongs to the installed app.
- Analytics page reworked around the four charts, which are unchanged. The paid / used story is
  told once by the heading; the filters sit on one row (period on the left, provider and model on
  the right); the period summary is one untitled surface of six figures in a 3 × 2 grid (2 × 3
  when narrow) — API-equivalent cost, monthly projection, tokens, sessions, cache hit rate, active
  days — each with one caption line and details on hover; a line under it names the models that
  have no public price. The "Plans" section merges outcome and price: one row per Claude Code /
  Codex plan with used vs paid over the period on one meter (×N, green once the plan pays off)
  next to its monthly price field, and the dollar rate last. Plans of providers that keep no
  usage log on the PC (Cursor, Grok, Copilot…) no longer show a price field (their saved prices
  are kept) and a caption says they are not compared.
- Analytics no longer blanks during a refresh or a period change: the previous figures stay,
  dimmed, until the new ones arrive. Opening the page with nothing computed starts the
  computation by itself (once; "Retry" after an error), and the first automatic run starts 2 s
  after launch instead of 10 s.
- Built-in API prices read on 2026-12-29: Claude Opus 5.6 and Sonnet 5.6, and OpenAI GPT-5.3
  Codex, GPT-5.4 (mini, nano, pro), GPT-5.5 (pro), GPT-5.6 (sol, terra, luna) and the GPT-6 line
  (astra, sol, terra, luna and their 6.1 / 6.2 / 6.3 versions), with GPT-5.6 / 6.x cache writes at
  1.25 × input (30 minutes) and 2.5 × input (12 hours). Their tokens were counted as unpriced
  until now. Costs are worked out from the cached token counts on every refresh, so existing
  data is priced at once.

### Fixed

- Codex cache writes were counted twice (once inside the input tokens, once as cache writes), in
  token totals and costs. They are now counted once, at the cache-write rate (ordinary input = input − cached − cache
  writes, as OpenAI's prompt-caching guide bills it), including the data already in
  `analytics-cache.json`.
- "Check for updates" in a hot reload session (`make dev`) always failed with "the check could
  not start": the session ran without an updater at all.
- Quitting could lose the last settings change: edits still in the settings window's short
  debounce were sent after the engine had stopped, and a save sent just before quitting could be
  overtaken by the stop. They are now sent first and written before the engine stops (the hot
  reloader closing stdin goes through the same path). A hot reload session also quits cleanly on
  Ctrl+C / Ctrl+Break reaching it instead of being ended on the spot.
- A `config.gpui.json` that fails to load (invalid JSON, or held by another program) is no longer
  replaced by defaults: the read is retried briefly on a sharing violation, and while the error
  stands nothing the app does on its own (discovery, sign-in, hooks result, recentre) writes the
  file, prunes state of unseen accounts, prunes history or shows the welcome screen. An explicit
  save first copies the file to a new `config.gpui.unreadable-<date>-<time>.json` and is refused if
  the copy fails. Loading no longer writes `config.gpui.unreadable.json`.
- `codenotch-hook.exe` returns in a few milliseconds instead of ~300 ms when CodeNotch is closed: it
  checks the TCP listener table before connecting (and connects as before if the check fails).
- GitHub Copilot uses the active GitHub CLI account's token from a multi-account `hosts.yml`, never
  another account's; when that token is in the keyring, `gh auth token` provides it.
- serde_json updated to 1.0.157 (RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659).

## 0.2.0 — 2026-11-30

### Added

- Team sync (opt-in, off by default): pair this PC with a CodeNotch Teams server from the new
  Settings > Teams page (invite preview and consent, shared accounts, plan payer declaration,
  backfill agreement, send now, detach, erase on the server). Only quota figures and hourly token
  counts of the shared Claude and Codex accounts leave the PC, through one bounded background
  thread; nothing runs while it is off. New crates `teams-schema` and `teams`, settings keys
  `teamsSyncEnabled`, `teamsEndpoint`, `teamsExcludedAccounts`, `--settings-page=teams`, and a
  `teams:` line in `doctor`. The Teams page appears once a team server is configured (official
  origin compiled in or `teamsEndpoint` set); until then `--settings-page=teams` opens the default page.
- One-line PowerShell installer (`install.ps1`): `irm …/install.ps1 | iex` installs or updates to
  `%LOCALAPPDATA%\Programs\CodeNotch` after checking size and SHA-256, adds a Start Menu shortcut
  and starts the app; `CODENOTCH_UNINSTALL=1` removes it again (data kept).
- Dev workflow: Bun hot reload (`scripts/hot.ts`, replaces `scripts/dev.ps1`), a leaner dev
  profile (line-tables-only debug info, no incremental state) and `make clean-dev` to drop debug
  and test artifacts while keeping release builds and `dist\`.

### Changed

- Desktop UI refresh: new app icon and settings logo, refreshed settings navigation, widgets,
  pages and toasts, analytics accents, compact session details in the hover card, and reworked
  taskbar strip rendering and hover behaviour.
- The notification-area icon shows the highest usage as a bar instead of a percentage badge; the
  tooltip lists the exact percentages (`trayShowsUsage`).
- Statistics: the "Last N days" summary card is now "Paid vs used": the plan price and the
  API-equivalent cost over the period as two bars on one scale, the ×N value ratio as the card's
  prominent figure, and six figure rows (tokens, sessions, cache hit rate, monthly projection,
  cost per active day, active days). English and French.

### Fixed

- Account discovery no longer adds a duplicate provider account for an email already configured.

## 0.1.0 — 2026-11-12

A complete rebuild from scratch, and the first release published from this repository. It
replaces the 0.3.0 reconstruction (kept as the first commit of the repository); version numbers
restart at 0.1.0 with the rebuild. Design and behaviour follow CodeNotch by Vinz (MIT); no code was copied
from it.

### Added

- Cargo workspace of 13 crates: core, providers, providers-extra, notify, analytics, activity,
  hook, platform, ui-kit, ui-notch, ui-settings, engine, app.
- Providers: Grok (read again), Cursor, GitHub Copilot, OpenCode (Go plan), Command Code, z.ai
  (GLM), Antigravity, Qoder, alongside Claude, Codex and the custom JSON endpoint.
- Several Claude profiles (`~\.claude-<n>`), "Add a Claude account", and in-app Claude sign-in
  through the Claude Code CLI.
- Automatic discovery of installed providers (adds accounts, never removes or renames).
- Notch: four edges, three sizes, show modes (always, hover, hidden), optional weekly ring,
  remaining-instead-of-used, usage pace, adaptive pill, colour ramp, drag to place, folding in full
  screen and game mode. Hover card per account. Reset cards with optional sound.
- Taskbar mode: rings drawn in the free space of the primary taskbar.
- One app theme (Light, Dark or System) for the notch, its hover card, the reset cards, the
  taskbar strip's card and the settings window. A change in Settings, or a Windows light/dark
  switch under System, applies at once. The taskbar strip's own rings and figures follow the
  taskbar's light/dark mode, for contrast. `notchAlwaysDark` is kept in the file but ignored.
- Settings window (Accounts, Appearance, Notifications, Analytics, General) and first-run
  onboarding. English and French. It opens at 1120 × 900, shrunk to fit smaller screens, and
  centered. Layout after the shadcn/ui `dashboard-01` block: sidebar on the window background
  (app identity, 32 px items, Quit at the bottom), collapsible to a 48 px icon rail with instant
  label tooltips (toggle button, Ctrl+B; 200 ms ease-out, instant with reduced motion; saved as
  `settingsSidebarCollapsed`; automatic under 900 px without touching the setting), and an inset
  content panel (8 px margin, 12 px radius, border) whose 48 px header bar holds the toggle, the
  page title, page actions and the caption buttons.
- Statistics page in the same style: period toggle group (90 / 30 / 7 days; a select when
  narrow), four KPI cards (API-equivalent cost, tokens, monthly projection, plan value) with a
  trend badge and an interpretation footer when the change vs the previous period is reliable,
  the secondary figures in one compact card, and the "Evolution" area chart with its metric as a
  toggle group (subtle y labels, grid at half the border colour). Refresh is in the header bar.
- Tray menu: "Refresh all", "Settings…", "Game mode" (check mark, toggles the switch),
  "Quit CodeNotch"; optional usage tooltip.
- Exhaustion forecast per quota window (hover card and Accounts page): run-out time or percent at
  reset, from the window's history over its whole period, the recent slope and, for Claude and
  Codex, the usual hour-of-week activity. `showForecast` switch (on by default). Samples of
  weekly and monthly windows are kept in `history.jsonl` until their period ends.
- Global shortcut to show or hide the notch. Open at login.
- Alerts: watch and critical thresholds, forecast alerts, reset alerts. Delivery as Windows
  notifications, to Telegram and to Discord, with test buttons. Secrets in Windows Credential
  Manager or in `CODENOTCH_TELEGRAM_TOKEN` / `CODENOTCH_DISCORD_WEBHOOK`.
- Token and cost analytics from local Claude Code and Codex transcripts, with an incremental index
  and an optional `pricing.json`.
- Claude Code hooks: `codenotch-hook.exe`, a loopback hook server with a token, and a merge-only
  installer for `settings.json`. Busy detection for Codex, Cursor, OpenCode and Antigravity.
- Self-update from a JSON manifest (`update.json` at the repository root by default;
  `updateManifestUrl` to use another address): `version`, `min_version`, `notes`, `notes_url`
  and the Windows zip's `url`, `sha256` and `size`. Checks 20 s after start, every 6 h and on
  demand. `updateMode`: `notify` (default; toast with **Update** / **Notes** and a Windows
  notification), `auto` (background download, install when idle or at the next start) or `off`
  (the button only); a version below `min_version` installs at once under a sticky toast. The zip
  is downloaded to `<data folder>\updates\`, refused unless its size and SHA-256 match, then the
  two exes are swapped in place (running ones renamed `.old`, everything rolled back on failure)
  and the new version restarts (`--updated-from`, `--wait-pid`) and cleans up. Never from a cargo
  `target\` folder unless `CODENOTCH_UPDATE_ALLOW_DEV=1`. `updateChecks` is migrated (`false` →
  `off`) and kept in sync. Settings → General shows the version, the last check, "Check for
  updates", "Install update", the mode and the address. `make update-manifest` writes
  `update.json` from `dist\`.
- A standalone toast window at the top centre of the notch's screen hosts the app's toasts while
  the settings window is closed (click-through around the toasts, gone when empty). Toasts can
  carry two buttons and be non-dismissable.
- CLI: `doctor`, `--demo`, `--once`, `--version`, `--help`, `--silent`, `--settings`.
- Environment variables `CODENOTCH_DATA_DIR`, `CODENOTCH_NO_SPAWN`, `CODENOTCH_NOTCH_NO_REGION`,
  `CODENOTCH_QODER_SIDECAR`, `CODENOTCH_QODER_NODE`, `CODENOTCH_UPDATE_URL`,
  `CODENOTCH_UPDATE_ALLOW_DEV`, `CODENOTCH_UPDATE_PRETEND_VERSION` (debug builds).
- `make dev`: watch mode that rebuilds and restarts the debug app on save (`scripts\dev.ps1`, no
  extra tool).
- Rotating log file in `<data folder>\logs\`, with redaction.
- GitHub Actions: CI (fmt and clippy on Windows; tests run locally with `make ci`) and a
  tag-triggered release workflow that builds the zip with `scripts\dist.ps1` (shared with
  `make dist`), its SHA-256 and `update.json`.
- Provider marks from lobe-icons (MIT), with their notice.
- Toasts in the manner of react-hot-toast (`ui-kit::toast`): top-centre stack (bottom-right
  possible), success / error / loading / custom, in-place update (loading → result), optional
  action button, timers paused on hover, spring enter and fade-out exit (fades only with reduced
  motion). The settings window uses them for saves, engine notices, statistics refreshes and
  reordering; any window can host the app's toaster.
- Accounts: "Remove account…" in each card's menu, behind a confirmation dialog, with a 6 s
  undo. Only CodeNotch forgets the account; a removed detected account is remembered in
  `removedAccounts` so discovery does not add it back, and "Removed accounts" adds it again.

### Changed since 0.3.0

- The settings window comes to the front when opened from the notch, the tray or a second
  launch, instead of only flashing in the taskbar (Windows foreground lock worked around).

- The single `gpui-app` crate is replaced by the workspace. The app package is now `codenotch` in
  `crates/app`.
- `config.gpui.json` keeps every 0.2/0.3 key with its name and meaning. Keys added by the
  rebuild are optional. Unknown keys survive a save. A bad value for a choice setting falls back
  to its default instead of failing the whole file. An unparsable file is copied to `config.gpui.unreadable.json`.
- `history.jsonl` keeps its format. Old localised labels are mapped to the current ones.
- A 0.3 file without `showMode` shows the pill on hover, like a fresh install (hidden when
  `widget` is `false`).
- `analytics-cache.json` keeps the format the 0.3 app left behind, with optional additions.
- New files in the data folder: `state.json`, `auth_token`, `logs\`.

### Not included

- An installer and code signing. Updates are trusted through the manifest's SHA-256 (served over
  https from the repository), not a signature.
- Sealed ZCode keys for GLM (`enc:v1:` values) are skipped, never decrypted.
- Antigravity's token in Windows Credential Manager is not read.

### Known unverified

- The GUI was checked in demo mode only (notch, hover card, settings pages, toasts). The tray,
  hotkey, taskbar mode and reset cards were not checked against real use.
- Read live against real accounts: Codex and Grok only. Claude was not read live (expired saved
  token, automatic renewal disabled during testing). Cursor's session was rejected by its API.
  Copilot's token read was skipped. OpenCode, Command Code, GLM, Antigravity and Qoder were not
  installed; they are covered by unit tests with simulated responses only.
- No real Telegram message, Discord message or Windows toast was sent.
- The hooks were never tried against a real Claude Code session.
- GPT-6-family Codex models have no built-in price; their cost is shown as a lower bound.

What was checked: the workspace builds, the tests pass, clippy is clean, `--version`, `doctor` and
`--once` run, and the analytics indexer ran on real transcripts.

## Earlier 0.3.0 (before the rebuild, never released)

Reconstruction after the 0.2.1 repository was lost.

- GPUI notch, settings, tray quit, and the existing `config.gpui.json`.
- Claude and Codex quota readings, plus custom JSON endpoints.
- Grok, Telegram, Discord, the updater, and in-app sign-in are not restored.

## 0.2.1 and earlier

The history of 0.2.1 and earlier versions was lost with the original repository.
