# Spec - System monitor

- **Slug:** system-monitor
- **Date:** 2026-12-31
- **Status:** Approved (2026-12-31)

## Context

CodeNotch shows what AI coding tools cost in quota, not what they cost the PC. An agent that runs
builds, test watchers and dev servers can saturate the machine, and finding out which one means
opening another tool.

[RustWTM](https://github.com/RustWTM/RustWTM) (MIT) is a full task manager whose overview page,
process list and port list answer that question well. This feature brings those parts into
CodeNotch, in CodeNotch's own look, and adds the one thing a general task manager does not have:
**resource use per AI agent**, counting everything the agent started.

RustWTM is a reference for behaviour and layout. Its egui interface cannot be reused with GPUI, and
it calls Win32 through the `windows` crate where CodeNotch uses `windows-sys`.

## User stories

- **US-1** - As a developer, I want the load of my PC on one page, so that I see what is saturated.
- **US-2** - As a developer running AI agents, I want the CPU and memory used by each agent and
  its child processes, so that I know which one slows the PC down.
- **US-3** - As a developer, I want the busiest apps and a way to end one, so that I can free the PC.
- **US-4** - As a developer, I want to know which program listens on a port and stop it, so that a
  forgotten dev server no longer blocks me.
- **US-5** - As a CodeNotch user, I want this to cost nothing while I am not looking at it.

## User flow

```mermaid
flowchart TD
    start(["User opens Settings > System"]) --> sample["Sampling starts"]
    sample --> counters{"Counter available?"}
    counters -- "yes (AC-1.1)" --> cards["CPU, Memory, GPU, Disk, Network cards"]
    counters -- "no (AC-1.3)" --> na["That card shows Not available"]
    cards --> pick{"What does the user look at?"}
    pick -- "agents (AC-2.1)" --> agents["CPU and memory per agent tree"]
    pick -- "apps (AC-3.1)" --> apps["Busiest apps, grouped"]
    pick -- "ports (AC-4.1)" --> ports["Listening ports and their program"]
    apps --> ask["Confirmation (AC-3.2)"]
    ports --> ask
    ask -- "confirmed" --> ended{"Windows ends it?"}
    ended -- "yes (AC-3.3)" --> gone["Row disappears, success toast"]
    ended -- "refused (AC-3.4)" --> err["Error toast with the reason"]
    start -. "page left or window closed (AC-5.1)" .-> stop(["Sampling stops"])
```

## Acceptance criteria

### US-1 - Overview

- **AC-1.1** - Main path
  - Given the System page is open
  - When two samples have been taken
  - Then five cards show CPU, memory, GPU, disk and network: current value, a gauge or bar where a
    percentage exists, and a graph of the last 60 seconds, refreshed every second
- **AC-1.2** - Edge case: first sample
  - Given the page has just opened
  - When a rate cannot be computed yet
  - Then the card shows a placeholder, never a false 0 %
- **AC-1.3** - Error case
  - Given a counter is missing (for example no GPU counters)
  - When the page is open
  - Then that card says "Not available" and the others keep working

### US-2 - AI agents

- **AC-2.1** - Main path
  - Given Claude Code is running and has started `node` and `cargo`
  - When the page is open
  - Then one Claude Code row shows the total CPU, memory and process count of the whole tree, and
    can be expanded to list its processes
- **AC-2.2** - Edge case: none running
  - Given no known agent is running
  - Then the section says so
- **AC-2.3** - Edge case: nested agents
  - Given an agent was started by another agent
  - Then each process is counted once, for its nearest agent

### US-3 - Busiest apps

- **AC-3.1** - Main path
  - Given the page is open
  - Then processes are grouped by program with CPU, memory and count, sortable by CPU or memory and
    searchable by name or PID
- **AC-3.2** - Confirmation
  - When the user chooses "End"
  - Then a confirmation names the program and the number of processes, and warns about unsaved work
- **AC-3.3** - Ending
  - Given the user confirmed
  - Then only the processes listed are ended; a PID reused since by another program is left alone
- **AC-3.4** - Error case
  - Given the process belongs to an administrator or is protected
  - Then an error toast says why; CodeNotch never asks for elevation
- **AC-3.5** - Protected
  - Given a process critical to Windows, or CodeNotch itself
  - Then "End" is not offered
- **AC-3.6** - Icons
  - Given the page lists a program (an app row or a port's owner)
  - Then its own icon shows before its name (a Microsoft Store app's logo from its package), at
    the same place whether or not it has arrived yet;
    a program without a readable icon (protected, kernel name, no icon, network path) shows a
    neutral icon instead, never an empty space; reading icons never blocks the page

### US-4 - Ports

- **AC-4.1** - Main path
  - Given a program listens on TCP port 3000
  - When the user types `3000` in the search
  - Then the row shows the port, the address, the program, its PID, and whether it is reachable from
    this PC only or from the network
- **AC-4.2** - Freeing a port
  - When the user chooses "End" on the row
  - Then AC-3.2 to AC-3.5 apply
- **AC-4.3** - Edge case
  - Given the owner cannot be read
  - Then the row shows its PID without a name

### US-5 - Cost and privacy

- **AC-5.1** - Given the page is left, or the window is closed or minimised, then sampling stops within
  2 seconds
- **AC-5.2** - Given the page is open on an 8-core PC, then CodeNotch's own CPU use stays under 1 % of
  the total, on average over a minute
- **AC-5.3** - Process names and ports are never written to disk, logged, or sent over the network,
  Teams sync included; command lines are not read
- **AC-5.4** - `--demo` shows made-up processes and cannot end a real one
- **AC-5.5** - The page exists in English and French, in both themes

## Out of scope

Later candidates, each its own feature:

- Going back in time (which programs were busy at a past moment). In RustWTM it relies on an
  installed service; without one, it would only cover the time CodeNotch is running.
- Finding which program holds a file.
- CPU or memory in the notch itself, and alerts on them.

Not planned, because they need a service running as LocalSystem, administrator rights or a driver,
and CodeNotch installs none: per-app limits and rules, core placement, power plans, temperatures and
fan curves, network use per process, replacing Ctrl+Shift+Esc.

Not planned, because they are unrelated to CodeNotch: Docker, startup apps, services, installed
apps, disk cleanup, AI assistant, MCP server, live map.

## Assumptions

- The feature is a new "System" page in the settings window, not a separate window.
- An agent is recognised by its executable name and process tree. A process whose parent has exited
  may no longer be linked to its agent.
- For agents that are desktop apps (Cursor), the total includes the editor itself.

## Open questions

- [x] First scope confirmed; "going back in time" stays a later candidate.
- [x] Ending a process is included, with confirmation.
