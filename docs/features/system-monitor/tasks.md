# Tasks - System monitor

- **Slug:** system-monitor
- **Design:** [design.md](design.md)

Each task must be independently testable and leave the codebase working.

## Execution order

```mermaid
flowchart LR
    T1["T1 - core::monitor model"] --> T2["T2 - platform::monitor sampling"]
    T2 --> T3["T3 - platform::monitor::end"]
    T1 --> T4["T4 - System page"]
    T3 --> T5["T5 - App wiring"]
    T4 --> T5
    T5 --> T6["T6 - Docs and credit"]
    T6 --> T7["T7 - Review and QA"]
```

## Tasks

- [x] **T1** - Types, `MonitorSource`, grouping by path, agent trees, demo source
  - Covers: AC-1.2, AC-1.3, AC-2.1 to AC-2.3, AC-3.1, AC-3.5, AC-5.4
  - Files: `crates/core/src/monitor.rs`, `crates/core/src/lib.rs`
  - Done when: `cargo test -p codenotch-core monitor` passes
- [x] **T2** - Processes, CPU, memory, GPU, disk, network and listening ports; cost example
  - Covers: AC-1.1, AC-1.3, AC-4.1, AC-4.3, AC-5.2
  - Files: `crates/platform/src/monitor/`, `crates/platform/examples/monitor_cost.rs`
  - Done when: integration tests pass and the measured cost is recorded below
  - Measured (`monitor_cost`, release, sampler only): on average 0.099 % of a 16-thread PC over
    60 s; first sample 15.8 ms
- [x] **T3** - Ending processes safely
  - Covers: AC-3.3, AC-3.4, AC-3.5, AC-4.2
  - Files: `crates/platform/src/monitor/end.rs`
  - Done when: tests end a child they started, and refuse a wrong start time and a critical process
- [x] **T4** - System page: cards, agents, apps, ports, end dialog, French
  - Covers: AC-1.1 to AC-1.3, AC-2.1, AC-2.2, AC-3.1, AC-3.2, AC-4.1 to AC-4.3, AC-5.1, AC-5.5
  - Files: `crates/ui-settings/src/`, `crates/ui-kit/src/sparkline.rs`
  - Done when: pure state is unit tested and the crate compiles without warnings
- [x] **T5** - Real or demo source injected, `--settings-page=system`
  - Covers: AC-5.4
  - Files: `crates/app/src/main.rs`, `crates/app/src/gui.rs`
  - Done when: argument tests pass and the app builds
- [x] **T6** - README, changelog, third-party notice
  - Covers: AC-5.3
  - Files: `README.md`, `CHANGELOG.md`, `THIRD_PARTY_NOTICES.md`
  - Done when: the text matches what was built
- [x] **T7** - Review of the whole diff, then every acceptance criterion
  - Done when: format, clippy and tests pass, and each criterion is marked below

## Notes

Deviations from the design:

- T1: `EndOutcome::Protected` was added, for what CodeNotch itself refuses (PID 0 or 4,
  CodeNotch, a core Windows process), apart from `Critical` (Windows cannot live without it).
- T3: the platform repeats the name rule of `may_end` when asked to end a process, so a caller
  that skips the page's check still cannot end a core Windows process.
- T2: the GPU and disk counters are opened on a helper thread after the first sample (opening
  them can take seconds); their cards show a placeholder until then. GPU is "Not available" when
  Windows lists no engine at all, 0 % only when engines exist and are idle.
- T2: `Sample.listeners` is a `Reading`, so the page says the port list cannot be read instead
  of "no port" when the table fails.
- T4: the five resource colours are theme tokens in `ui-kit/src/theme.rs` (`Resource`,
  `resource_color`, and `network_sent_color` for the network's sent line), with a contrast test
  against the card, rather than colours in the page. The cards are the neutral surface of the
  Analytics page (`card` fill, `border` hairline, 12 px radius): the hue is only in the dot,
  the gauge and the graph.
- T4: the end dialog reuses the remove dialog, but Enter presses the focused button (Cancel
  when it opens) instead of confirming by itself. The existing dialog has no Tab trap (Tab is
  gpui-component's `Root` action, which the window cannot intercept without new key bindings);
  none was added.
- T4: the two search boxes are fields of the window like the others (`Field::AppSearch`,
  `Field::PortSearch`); nothing typed in them is saved.
- T4: a failed sample opens a new session on the next try (once a second), and is logged once
  per visit of the page, without any process name.
- T4: agent rows have no "End" (the spec asks for it on apps and ports only). An app row can be
  expanded only when it has more than one process.
- T4: the end dialog also names which program it is when another one has the same file name: the
  end of its folder (the hint the rows show), frozen with the targets, and the PID when it ends
  one process. These lines wrap rather than truncate. Port rows add the same hint to their
  detail line.
- T4: card layout (revised after a first look): CPU, memory and GPU in a row, then disk and
  network, each row filling the content width (under 560 px: two, two, then network across).
  Every card is 192 px tall in every state: a 13 px muted header (dot and label), the value at
  28 px semibold with a 48 px gauge at the top right, two 13 px detail lines, then a 56 px
  graph edge to edge (to the card's sides and bottom, its bottom corners following the radius,
  two hairline gridlines; the card's bottom border is its baseline). CPU: processes and logical
  processors, then the busiest program ("Most:", French "En tête :", the same label on every
  card at every width); memory: used of total, then the busiest program; GPU: the busiest engine's
  kind (parsed from the PDH instance name), then the program using it most (PID from the same
  instances), or a line saying nothing uses it; disk: read, then write; network: no gauge,
  received and sent side by side (24 px figures, arrows in their lines' colours), their
  captions and their peaks of the last minute. A big percentage shows its "%" at the unit size
  (3 px apart in French, none in English). Until a graph has a minute of samples, a faint dashed
  line (25 % of the card's colour, no fill, stopping short of the first value) runs on the
  baseline from the left edge, so it reads as "no data yet", never as 0 %. Wording that may not
  fit has a shorter variant chosen from the card's width and the language only, measured with
  the widest plausible value (9999 processes, the longest engine name), never the current one,
  and estimated from Inter's advance widths (gpui cannot measure text in a unit test without a
  window); a test checks every fixed string in both languages against
  the narrowest card (three to a row at 560 px of content: 178.7 px, 144.7 px of text). French
  says "{n} processus · {c} cœurs logiques" (shorter than "processeurs logiques") so both
  languages name the logical processors at the default window (874 px of content); narrower
  cards (under about 860 px of content in English, 820 px in French) show the process count
  alone. The End dialog can be opened for a capture with `CODENOTCH_DEV_UI=confirm-end=<text>`
  (debug only; it never confirms).
- T4: the End column is 100 px, so "Terminer" keeps 16 px from the memory figure (header,
  process rows and ports included).
- T4: "Back to top" (asked after the first look): an arrow-up icon button (Lucide `arrow-up`,
  added like `activity`) floating at the bottom right of the settings pane, in its right
  gutter, its right edge 4 px from the pane's (in the gutter: 4 px clear of the content in the
  40 px gutter, over the tables' own right padding only in the 24 px one), shown from 300 px
  scrolled down (`widgets::shows_back_to_top`, tested). It reads the
  pane's scroll handle each frame (gpui repaints the view on scroll; a page change starts a new
  handle at the top) and jumps to the top on click (the app has no smooth-scroll pattern). The
  page keeps 64 px under its last row so it can be scrolled clear of the button. Reusable with
  `widgets::back_to_top`; only the System page turns it on (`view.rs`, one line).
- T4: program icons (AC-3.6, asked after the first look). `platform::monitor::icons` reads the
  first icon of the executable with `PrivateExtractIconsW` at 64 px and `GetIconInfo` +
  `GetDIBits` into a top-down 32-bit DIB (the mask gives the transparency of icons without
  alpha), every GDI object and icon released by guards; local drive paths only (no UNC or device
  path, so a dead share cannot block), no COM, no shell. `core::monitor::downscale_icon` brings it
  to 20 px × the scale factor with an area average on premultiplied alpha. Straight BGRA, as
  gpui's `RenderImage` takes it (its sprites blend with source alpha). `MonitorSource::icon`
  defaults to none; the demo draws coloured rounded squares (none for `svchost.exe` and `git.exe`,
  so the fallback shows). The page keeps an `IconCache` on its state: asked only for the rows
  listed, a batch of 24 at a time on the background executor, once per program (a failure is
  remembered), one repaint per batch, at most 256 icons, those of programs gone dropped; textures
  released when they go, on a scale change and when the page is left (the batch stops with it).
  The slot is 20 px with the row's 8 px gap; the fallback is Lucide `app-window` in the muted
  colour; the "Program" headers line up with the names; expanded process rows keep their 16 px
  indent from their row's name. `ui-settings` depends on `image` for the frame type: the exact
  version gpui already pulls (an exception like the `windows` one), so Cargo.lock only gains a
  dependency line.
- T4: Microsoft Store and system apps whose exe embeds no icon (WhatsApp, Phone Link) get their
  package's logo (`platform::monitor::store_logo`): under `…\WindowsApps\<package>\` or
  `…\SystemApps\<package>\`, the `Square44x44Logo` of the manifest's `<Application>` for that
  exe (manifest at most 4 MiB, read with `roxmltree`), a path that must stay in the package, the
  best qualified file (unplated target size ≥ 64 px, else the largest; then plain target sizes;
  then the largest scale; then the plain file; contrast and theme variants left out), decoded
  with `image`'s PNG decoder within 4 MiB and 1024 px. A one-colour white or black glyph is
  refused (it would vanish on one theme: the fallback shows), and a wide transparent margin is
  trimmed. `roxmltree` and `image` are the versions gpui already pulls (same exception), so
  Cargo.lock only gains dependency lines.
- T4: every card text showed "…": gpui kept the first measurement of a text that does not wrap,
  and that first pass could offer about 0 px. Fixed in the vendored gpui (item 6 of
  `vendor/gpui/CODENOTCH.md`); the cards' fixed texts are cut by the card, not ellipsised.

## Acceptance status (2026-12-31)

Checked by automated tests, code review and captures of the demo window (light and dark, French and
English, 1180x820 and 800x560). "To confirm" means nobody has tried it in the running app yet.

| Criterion | Status |
|---|---|
| AC-1.1, AC-1.2, AC-1.3 | Passed; seen in captures |
| AC-2.1, AC-2.3 | Passed |
| AC-2.2 | Code review only |
| AC-3.1, AC-3.3, AC-3.4, AC-3.5 | Passed |
| AC-3.6 | Extraction, scaling, cache and demo passed; to confirm on screen |
| AC-3.2 | Text and dialog passed, seen in captures; keyboard focus to confirm |
| AC-4.1, AC-4.3 | Passed |
| AC-4.2 | Same code path as apps; to confirm |
| AC-5.1 | Code review only: stopping within 2 s to confirm |
| AC-5.2 | Sampler passed (0.099 %); drawing the page not measured |
| AC-5.3 | Passed by code review: no file, log, command or snapshot carries a name or port |
| AC-5.4 | Passed |
| AC-5.5 | Passed; seen in captures |
