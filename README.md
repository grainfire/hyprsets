# HyprSets

HyprSets is a fast, lightweight TUI and CLI launcher for Hyprland worksets — define or snapshot a set of apps and a tiled split layout, then reopen or organize whole workspaces from the terminal, a keybinding, or login startup.

> **Maintained fork of [`agata/hyprsets`](https://github.com/agata/hyprsets):** Rebuilt around direct `hyprctl` JSON + Hyprland `0.55–0.57+` Lua dispatchers (`hl.dispatch`), workspace capture (CLI and in-app TUI), multi-workspace & multi-monitor sets, native Hyprland tab groups, window reuse, silent launching, and Omarchy desktop integration.

## Demo

![HyprSets screencast](demo.gif)

## What's New & Fixed in This Fork

- **Hyprland 0.55–0.57+ Lua Compatibility:** Removed the unmaintained `hyprland 0.4.0-beta.3` crate and replaced it with a direct `hyprctl` JSON + `hyprctl eval "hl.dispatch(...)"` engine across all dispatchers (`exec_cmd`, `focus`, `window.close`, `workspace.toggle_special`, `layout("splitratio <val> exact")`, `layout("preselect r/d")`, `window.move`, `workspace.move`, and `group.toggle`), checking both exit status and `"ok"` output.
- **Enforced Split Directions:** Each split node's `direction` (`horizontal` or `vertical`) is enforced via `layout("preselect r")` / `layout("preselect d")` before launching the second pane rather than relying on automatic dwindle guessing.
- **Live Workspace Capture (CLI & In-App TUI):** `hyprsets capture` and the Home TUI `[s Capture]` dialog snapshot active, named, or `--all-workspaces` desks — recursively inferring tiled split trees and ratios, collapsing native Hyprland tab groups into `group = [...]`, and resolving Omarchy `.desktop` apps, web apps, browsers, and terminal working directories.
- **Multi-Workspace & Monitor Targeting:** A single workset can span multiple workspaces (`[[workset.workspaces]]`) and pin workspaces to monitors by name (`DP-1`, `eDP-1`) or description substring (`monitor`).
- **Grouped / Tabbed Windows per Slot:** Slots support `group = [...]` to launch multiple windows stacked inside one native Hyprland tab group.
- **Window Reuse & Race-Free Silent Launching:** `--reuse` (`reuse = true`) preserves and moves matching already-open windows (`match_class` or conservative command inference) instead of spawning duplicates; `--silent` (`silent = true`) uses Hyprland `exec_cmd(..., { workspace = "... silent" })`, tracks new clients globally to pull stray spawns back, and restores original focus.
- **Safe Launch Modes & Non-Interactive CLI:** The TUI launch prompt offers `[y Close & launch]`, `[k Keep & launch]`, and `[n Cancel]`; the CLI adds `--clean` / `--keep` and safely keeps existing windows on non-TTY stdin.
- **Light & Dark Theme Support + Reliability Fixes:** Removed hardcoded black/white TUI colors in favor of terminal-default `Color::Reset` + `Modifier::REVERSED`, added atomic config/state saves, added POSIX env-key validation and `export` scoping for compound commands, updated the `.desktop` entry to `xdg-terminal-exec --app-id=TUI.float`, and added `hyprsets list [--json]`.

## Features
- TUI home screen to launch, capture, create, duplicate, reorder, edit, or delete worksets with keyboard or mouse.
- Category tabs inside the TUI to group worksets, reorder tabs, and remember the last active tab.
- Visual layout editor to split slots horizontally/vertically, drag dividers, adjust ratios, and configure commands/delays.
- Capture a live Hyprland workspace (or all normal workspaces) directly from `[s Capture]` in the TUI or `hyprsets capture` on the CLI.
- Supports single-workspace layouts, multi-workspace worksets (`[[workset.workspaces]]`), monitor targeting, native Hyprland window groups (`group = [...]`), `--reuse`, and `--silent` background launches.
- Clean config stored atomically in TOML at `~/.config/hyprsets/hyprsets.toml` (auto-created with a starter template).

## Requirements
- Hyprland `0.55+` with Lua config / `hyprctl eval` support and `hyprctl` on `PATH` (tested on Hyprland `0.57.2` / Omarchy `4.6`).
- Rust `1.88+` (Edition 2024 + `let_chains`).
- `python3` only when running `scripts/package.sh`.

## Installation

### From source with `.desktop` launcher (recommended)
Builds a release binary and installs `hyprsets` into `~/.local/bin/hyprsets` alongside `hyprsets.desktop` (`xdg-terminal-exec --app-id=TUI.float`) and a starter config:
```bash
git clone https://github.com/grainfire/hyprsets.git
cd hyprsets
./scripts/package.sh            # runs fmt + clippy + release build (use --skip-checks to skip fmt/clippy)
./dist/hyprsets-*/install.sh --user
```
*(If your system uses a `rustup` override or `mise`, ensure Rust `1.88+` is active, e.g. `env RUSTUP_TOOLCHAIN=stable PATH="$HOME/.cargo/bin:$PATH" ./scripts/package.sh`.)*

### Quick binary install via Cargo
```bash
git clone https://github.com/grainfire/hyprsets.git
cd hyprsets
cargo install --path .
# or build only:
cargo build --release
```
The binary lives at `~/.cargo/bin/hyprsets` (with `cargo install`) or `target/release/hyprsets`.

### Prebuilt releases (when published)
Download `hyprsets-<version>-<target>.tar.gz` from the [Releases page](https://github.com/grainfire/hyprsets/releases) (or use [`scripts/install-latest.sh`](scripts/install-latest.sh) once releases are tagged), extract it, and run `./install.sh --user`.

## Updating
From a cloned checkout (keeps your existing `~/.config/hyprsets/hyprsets.toml` via `--no-config`):
```bash
cd hyprsets
git pull
./scripts/package.sh
./dist/hyprsets-*/install.sh --user --no-config
```
Or if installed via `cargo install`:
```bash
git pull
cargo install --path . --force
```

## Usage
Config path: `~/.config/hyprsets/hyprsets.toml` by default (override with `-c, --config <PATH>`). Pass `-v` anywhere for verbose `hyprctl` launch/wait logs.

### Commands
- `hyprsets` — open the TUI home screen.
- `hyprsets run <id> [--clean | --keep] [--reuse] [--silent]` — run a workset without the TUI:
  - `--clean`: close existing windows on the target workspace(s) without prompting (preserves reusable matches when `--reuse` is active).
  - `--keep`: leave existing windows open without prompting (also the safe default when stdin is non-interactive).
  - `--reuse`: reuse matching already-open windows instead of launching duplicates.
  - `--silent`: launch in the background via workspace launch rules and restore your original monitor/workspace focus afterward.
- `hyprsets capture <id> [--name <NAME>] [--desc <DESC>] [--workspace <WS> | --all-workspaces] [--tab <TAB_ID>] [--force] [--include-self] [--dry-run]` — snapshot a live workspace (or all non-empty normal workspaces with `--all-workspaces`) as a workset:
  - Infers the recursive tiled split tree, ratios, monitor, and native Hyprland tab groups (`group = [...]`).
  - Resolves launch commands for Omarchy web apps (`omarchy-launch-webapp`), browsers (`omarchy-launch-browser`), `.desktop` entries, and plain terminals with working directories (`cwd`).
  - Automatically excludes `hyprsets` itself and its parent terminal unless `--include-self` is passed; `--dry-run` prints generated TOML to stdout without touching your config file.
- `hyprsets list [--json]` — list configured worksets with workspace targets, monitors, slot counts, flags, and tabs (`--json` outputs structured JSON).
- `hyprsets edit <id>` — open the visual layout editor for a workset.
- `hyprsets version` — print the installed version and exit.

### Launch behavior
- **Layout runs:** Each split enforces its `direction` (`horizontal` → `preselect r`, `vertical` → `preselect d`) and applies `splitratio <val> exact`. After each window appears, HyprSets waits `150ms` to settle by default (or `wait_after_ms` if configured on the slot), while catching windows that spawn on the wrong workspace and moving them back.
- **Sequential runs (no layout):** Executes `commands` in order with a `1s` pause between launches.
- **Workspace & monitor targeting:** `workspace` accepts a numeric ID, workspace name (`name:dev` or `dev`), or `special[:name]` (empty uses the active workspace). Optional `monitor` moves that workspace to a matching output by name or description substring.
- **Existing windows prompt:**
  - Interactive CLI: asks `[y/N]` unless `--clean` or `--keep` is passed (non-interactive runs default to keeping existing windows).
  - TUI: opens the **Close existing windows?** modal with `[y Close & launch]`, `[k Keep & launch]`, and `[n Cancel]`.

### Keybindings & Autostart (Omarchy / Hyprland Lua)

To bind **HyprSets** as a floating launcher in Omarchy (`~/.config/hypr/bindings.lua`):
```lua
-- Launch HyprSets in a floating Omarchy terminal (automatically ignored by Capture)
o.bind("SUPER + SHIFT + H", "HyprSets", "uwsm-app -- xdg-terminal-exec --app-id=TUI.float -e $HOME/.local/bin/hyprsets")
```

To run worksets automatically on login in Hyprland Lua (`~/.config/hypr/autostart.lua`):
```lua
hl.exec_cmd("$HOME/.local/bin/hyprsets run ws-1 --keep --silent")
hl.exec_cmd("$HOME/.local/bin/hyprsets run ws-scratch --keep --silent")
```
*(In a traditional `hyprland.conf`, use `exec-once = $HOME/.local/bin/hyprsets run ws-1 --keep --silent`.)*

Example worksets for explicit workspaces:
```toml
[[workset]]
id = "ws-1"
name = "Project Atlas"
workspace = "1"
commands = [
  'kitty --title "API Logs" sh -c "cd ~/projects/atlas && tail -f logs/dev.log"',
  'omarchy-launch-browser --new-window https://status.example.com'
]

[[workset]]
id = "ws-scratch"
name = "Scratchpad Notes"
workspace = "special:scratchpad"
commands = [ 'kitty --title "Notes" nvim ~/notes/quick.md' ]
```

### TUI shortcuts
**Home:**
- `Enter` run, `e` edit, `n` new, `s` capture (snapshot live workspace), `c` duplicate, `d` delete (with confirm), `Shift+J`/`Shift+K` reorder, `a` assign tab, `t` tab menu, `0–9` quick-select, `Left`/`Right`/`Tab`/`BackTab` switch tabs, `q`/`Esc` quit.
- Arrow keys or `j`/`k` to move; mouse click/double-click/scroll and clickable toolbar buttons supported.

**Launch confirmation modal:**
- `y` Close & launch, `k` Keep & launch, `n`/`Esc` Cancel.

**Capture modal (`s`):**
- Type `Name` (optional; blank uses workspace name), `Desc`, `ID`, or target `Workspace` (blank = active workspace).
- `Space` toggles `All workspaces`, `Left`/`Right`/`Space` cycles UI `Tab`, `Tab`/`Shift+Tab` switches fields, `Enter` captures and saves, `Esc` cancels.

**Editor:**
- Navigation: `Tab`/`Shift+Tab` or `j`/`k`/`l` to move between slots.
- Split: `h` for horizontal, `v` or `s` for vertical; drag split bars with the mouse.
- Ratio: `+` / `-` to adjust the active split.
- Commands & delay: `Enter` or `c` to edit the current slot command and optional `wait_after_ms`.
- Workset info: `e` or `F2` to edit name, ID, target workspace, description, or tab.
- Delete / swap: `x` or `d` to delete a slot (with confirmation); `w` swaps the selected slot with the next one.
- `q`/`Esc` saves and returns.

### UI Tabs
- Tabs at the top of the Home screen are **category folders inside HyprSets** (`version = 2` with `[[tab]]` entries alongside the built-in `All` tab) — separate from Hyprland native window tab groups (`group = [...]`).
- Manage tab membership with `a` or open the tab menu with `t`.
- Last selected tab is saved atomically to `~/.config/hyprsets/state.toml`.

## Configuration
HyprSets writes a starter config automatically if missing. Minimal single-workspace example:
```toml
version = 1

[[workset]]
id = "sample"
name = "Sample Workset"
desc = "Code + Browser example"
workspace = ""   # optional; empty uses the active workspace

# Fallback sequential commands when no layout tree is defined
commands = [
  'code -n "$HOME/ws/demo"',
  'omarchy-launch-browser --new-window "https://example.com"'
]

# Layout tree takes precedence over commands
[workset.layout]
type = "split"
direction = "horizontal"   # or "vertical"
ratio = 1.2                # width/height ratio between left/right (or top/bottom)

[workset.layout.left]
type = "leaf"
slot_id = 1
command = 'code -n "$HOME/ws/demo"'

[workset.layout.right]
type = "leaf"
slot_id = 2
command = 'omarchy-launch-browser --new-window "https://example.com"'
```

Multi-workspace example with `monitor`, `group`, `match_class`, `reuse`, and `silent`:
```toml
[[workset]]
id = "studio"
name = "Studio"
desc = "Multi-workspace coding & comms setup"
monitor = "DP-1"
reuse = true
silent = true

[[workset.workspaces]]
workspace = "1"
monitor = "DP-1"

[workset.workspaces.layout]
type = "split"
direction = "horizontal"
ratio = 1.5

[workset.workspaces.layout.left]
type = "leaf"
slot_id = 1
command = "code"
match_class = "Code"
group = ["xdg-terminal-exec"]

[workset.workspaces.layout.right]
type = "leaf"
slot_id = 2
command = "omarchy-launch-browser"
match_class = "chromium"

[[workset.workspaces]]
workspace = "2"
monitor = "eDP-1"
commands = ["omarchy-launch-webapp 'https://app.slack.com/client'"]
```

Configuration notes:
- `workspace` accepts a workspace ID, name, or `special[:name]`.
- `monitor` moves the target workspace to a matching monitor by output name (e.g. `DP-1`, `eDP-1`) or description substring.
- `reuse = true` and `silent = true` enable `--reuse` and `--silent` persistently on a workset.
- `match_class` overrides window class matching for `--reuse`; `group = [...]` launches additional windows tabbed inside the same Hyprland window group.
- `[[workset.workspaces]]` lets one workset span multiple workspaces and monitors, each with its own `workspace`, `monitor`, `commands`, `cwd`, `env`, and `layout`.
- `cwd` and `env` can be set per workset, workspace entry, or slot (more specific layers override defaults; `env` keys must be valid POSIX names `[A-Za-z_][A-Za-z0-9_]*` and are exported for compound commands).
- `wait_after_ms` on a layout slot overrides the default `150ms` settle pause after its window appears.
- Slot `command` strings are executed through Hyprland's `hl.dsp.exec_cmd`, so shell quoting applies.

## Development
- Run before pushing:
  ```bash
  cargo fmt --all -- --check
  cargo clippy --all-targets --all-features -- -D warnings
  cargo test --all-features
  # Optional read-only smoke test against a running Hyprland session:
  cargo test --all-features -- --ignored --nocapture
  ```
- `./scripts/package.sh` builds the release archive and runs `cargo fmt` + `cargo clippy` unless `--skip-checks` is passed.
