# HyprSets

HyprSets is a fast, lightweight TUI and CLI launcher for Hyprland worksets — define or snapshot a set of apps and tiled splits and floating windows, then reopen or organize whole workspaces from the terminal, a keybinding, or login startup.

> **Maintained fork of [`agata/hyprsets`](https://github.com/agata/hyprsets):** Rebuilt around direct `hyprctl` JSON + Hyprland `0.55–0.57+` Lua dispatchers (`hl.dispatch`), workspace capture (CLI and in-app TUI), multi-workspace & multi-monitor sets, native Hyprland tab groups, window reuse, silent launching, and Omarchy desktop integration.

## Demo

![HyprSets screencast](demo.gif)

## What's New & Fixed in This Fork

- **Hyprland 0.55–0.57+ Lua Compatibility:** Removed the unmaintained `hyprland 0.4.0-beta.3` crate and replaced it with a direct `hyprctl` JSON + `hyprctl eval "hl.dispatch(...)"` engine across all dispatchers (`exec_cmd`, `focus`, `window.close`, `workspace.toggle_special`, `layout("splitratio <val> exact")`, `layout("preselect r/d")`, `window.move`, `workspace.move`, and `group.toggle`), checking both exit status and `"ok"` output.
- **Enforced Split Directions:** Each split node's `direction` (`horizontal` or `vertical`) is enforced via `layout("preselect r")` / `layout("preselect d")` before launching the second pane rather than relying on automatic dwindle guessing.
- **Live Workspace Capture (CLI & In-App TUI):** `hyprsets capture` and the Home TUI `[s Capture]` dialog snapshot active, named, or `--all-workspaces` desks — recursively inferring tiled split trees and ratios, collapsing native Hyprland tab groups into `group = [...]`, and resolving Omarchy `.desktop` apps, web apps, browsers, and terminal working directories.
- **Multi-Workspace & Monitor Targeting:** A single workset can span multiple workspaces (`[[workset.workspaces]]`) and pin workspaces to monitors by name (`DP-1`, `eDP-1`) or description substring (`monitor`).
- **Grouped / Tabbed Windows per Slot:** Slots support `group = [...]` to launch multiple windows stacked inside one native Hyprland tab group.
- **Window Reuse & Silent Launching:** `--reuse` (`reuse = true`) returns each window to the slot it was launched for, including terminals and several windows of one app, and otherwise matches open windows by `match_class` or conservative command inference; `--silent` (`silent = true`) uses Hyprland `exec_cmd(..., { workspace = "... silent" })`, checks launch identity before moving newly opened layout windows across workspaces, and restores original focus.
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
- `dwindle:preserve_split = true` in Hyprland for layouts with splits. Omarchy sets this by default. Without it, Hyprland picks each split direction from the window's shape, and HyprSets warns before launching.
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
- `hyprsets validate` — check the saved config without contacting Hyprland. Returns a nonzero exit code for invalid TOML, duplicate IDs, broken tab references, invalid layouts, missing directories, malformed environment keys, and missing commands. Checks literal executables against the effective working directory and `PATH`. It does not evaluate shell expressions or verify running window classes.
- `hyprsets run <id> [--clean | --keep] [--reuse] [--silent] [--dry-run]` — run a workset without the TUI:
  - `--dry-run` previews the selected workset using read-only Hyprland queries. It shows workspace and monitor targets, cleanup candidates, reuse, moves, grouped tabs, and launch commands. A missing `match_class` match can mean the app is closed or its class changed. Without a live session, the preview marks cleanup and reuse as unknown.
  - Before closing windows, HyprSets checks the selected workset across all its workspaces using the same static checks as `validate`. Cleanup waits for the selected windows by address and process ID.
  - `--clean`: close existing windows on the target workspace(s) without prompting (preserves reusable matches when `--reuse` is active).
  - `--keep`: leave existing windows open without prompting (also the safe default when stdin is non-interactive).
  - `--reuse`: reuse already-open windows instead of launching duplicates. See [Window reuse](#window-reuse).
  - `--silent`: launch in the background via workspace launch rules. Layouts with splits or grouped tabs need focus while they are built, so those switch briefly and then restore your original monitor, workspace and hidden special workspaces.
- `hyprsets capture <id> [--name <NAME>] [--desc <DESC>] [--workspace <WS> | --all-workspaces] [--tab <TAB_ID>] [--force] [--include-self] [--dry-run]` — snapshot a live workspace (or all non-empty numbered and named workspaces except special workspaces with `--all-workspaces`) as a workset:
  - Records floating sizes and monitor-relative positions, including workspaces with only floating windows. The Home capture dialog uses the same logic.
  - Infers the recursive tiled split tree, ratios, monitor, and native Hyprland tab groups (`group = [...]`).
  - Resolves launch commands for Omarchy web apps (`omarchy-launch-webapp`), browsers (`omarchy-launch-browser`), `.desktop` entries, and plain terminals with working directories (`cwd`).
  - Automatically excludes `hyprsets` itself and its parent terminal unless `--include-self` is passed; `--dry-run` prints generated TOML to stdout without touching your config file.
- `hyprsets list [--json]` — list configured worksets with workspace targets, monitors, slot counts, flags, and tabs (`--json` outputs structured JSON).
- `hyprsets edit <id>` — open the visual layout editor for a workset.
- `hyprsets version` — print the installed version and exit.

### Check a workset before launching

Use the ID from `hyprsets list`. For example, with the bundled sample config:

```bash
hyprsets -c packaging/sample-worksets.toml validate
hyprsets -c packaging/sample-worksets.toml run sample --dry-run --clean --reuse
```

Both checks leave the config untouched, even if the file is missing. The preview never runs commands, closes windows, moves workspaces, or changes focus. It reflects a single snapshot, so the actual launch can differ if windows change. Checks run only on request.

### Launch behavior
- **Layout runs:** Each split enforces its `direction` (`horizontal` → `preselect r`, `vertical` → `preselect d`) and applies `splitratio <val> exact`. After each window appears, HyprSets waits `150ms` to settle by default (or `wait_after_ms` if configured on the slot), while checking new windows against the slot being launched.
- **Window matching** — Each layout slot and grouped tab gets a unique `HYPRSETS_LAUNCH_ID`. During launch, HyprSets checks that marker in the new process’s environment before moving a window from another workspace. Apps that open windows through an existing process or strip the marker can still match by class on the target workspace. If no unique match appears within 8 seconds (or the slot's `launch_timeout_ms`), HyprSets skips that window and launches the rest. The neighboring slot takes the free space, and grouped tabs of a missing first window are not launched. The run then lists the missing windows and exits with an error. Set `match_class` for a slot whose application class differs from its command.
- **Sequential runs (no layout):** Executes `commands` in order with a `1s` pause between launches.
- **Workspace & monitor targeting:** `workspace` accepts a numeric ID, workspace name (`name:dev` or `dev`), or `special[:name]` (empty uses the workspace active at launch). Optional `monitor` moves that workspace to a matching output by name or description substring.
- **Existing windows prompt:**
  - Interactive CLI: asks `[y/N]` unless `--clean` or `--keep` is passed (non-interactive runs default to keeping existing windows).
  - The TUI counts windows across all targets, excluding HyprSets, its parent terminals, and windows reserved for reuse anywhere in the workset. Only windows in the confirmation can be closed. The **Close existing windows?** modal offers `[y Close & launch]`, `[k Keep & launch]`, and `[n Cancel]`.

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

The home and editor shortcut bars wrap onto extra rows as the terminal narrows. Small home screens keep the primary actions visible. Press `?` for the full keyboard reference. Uppercase `K` and `J` mean Shift+K and Shift+J.

#### Home tools

| Key | Action |
| --- | --- |
| `/` | Fuzzy search by name, ID or description in the current tab. Use ↑ and ↓ to choose, Enter to select, or Esc to cancel. Selecting a result leaves you on the home screen. |
| `p` | Toggle the saved layout beside the list on terminals at least 100 columns wide and 15 rows tall. On smaller screens, open a full-screen preview. Use `[` and `]` to switch workspaces. |
| `r` | Preview the selected launch, including cleanup candidates, matches, moves and commands. Reopen the report to refresh the snapshot. |
| `V` | Validate the saved configuration and local commands. |
| `E` | Edit launch settings. Use Tab to change fields, Space to toggle reuse or silent launch, and ← or → to select the workspace whose monitor you want to edit. A blank monitor inherits the workset default. Enter saves and Esc cancels. |
| `?` | Show keyboard shortcuts. Scroll reports with ↑, ↓, Page Up, Page Down or the mouse wheel. Esc closes the report. |

The layout preview reads the loaded workset. The dry run queries Hyprland on demand. The interface waits for input with no periodic refresh or background worker. During launch, the terminal shows workspace, command, slot and grouped tab progress.

**Home:**
- `Enter` run, `e` edit, `n` new, `s` capture (snapshot live workspace), `c` duplicate, `d` delete (with confirm), `Shift+J`/`Shift+K` reorder, `a` assign tab, `t` tab menu, `0–9` quick-select, `Left`/`Right`/`Tab`/`BackTab` switch tabs, `q`/`Esc` quit.
- Arrow keys or `j`/`k` to move; mouse click/double-click/scroll and clickable toolbar buttons supported.

**Launch confirmation modal:**
- `y` Close & launch, `k` Keep & launch, `n`/`Esc` Cancel.

**Capture modal (`s`):**
- Type `Name` (optional; blank uses workspace name), `Desc`, `ID`, or target `Workspace` (blank = active workspace).
- `Space` toggles `All workspaces`, `Left`/`Right`/`Space` cycles UI `Tab`, `Tab`/`Shift+Tab` switches fields, `Enter` captures and saves, `Esc` cancels.

**Editor:**
- Use `[` and `]` to switch between workspaces. Slot edits and the workspace target apply to the selected entry. The name, ID, description, and tab apply to the whole workset.
- Command-only entries show all commands in launch order. Editing commands, swapping them, or changing metadata keeps sequential launching. Splitting, resizing, changing placement, or setting a slot delay converts the selected entry to a layout.
- Navigation: `Tab`/`Shift+Tab` or `j`/`k`/`l` to move between slots.
- Split: `h` for horizontal, `v` or `s` for vertical; drag split bars with the mouse.
- Ratio: `+` / `-` to adjust the active split.
- Press `f` or click **Placement** for the selected slot. On Mode, press ←, → or Space to cycle Default, Tiled and Floating. Use Tab or Shift+Tab to move through width, height, X and Y. Backspace removes a digit and Delete clears the field. Enter saves and Esc cancels.
- Undo: `u` reverts the last saved change, including a deleted slot. Repeated `+` / `-` presses count as one change.
- Commands & delay: `Enter`, `c` or a double-click to edit the current slot command and optional `wait_after_ms`.
- Workset info: `e` or `F2` to edit name, ID, target workspace, description, or tab.
- Delete / swap: `x` or `d` to delete a slot (with confirmation); `w` swaps the selected slot with the next one.
- `q`/`Esc` saves and returns.

### UI Tabs
- Tabs at the top of the Home screen are **category folders inside HyprSets** (`version = 2` with `[[tab]]` entries alongside the built-in `All` tab) — separate from Hyprland native window tab groups (`group = [...]`).
- Manage tab membership with `a` or open the tab menu with `t`.
- Last selected tab is saved atomically to `~/.config/hyprsets/state.toml`.

## Configuration
Before replacing a changed config, HyprSets keeps up to five previous copies beside it. The newest is `hyprsets.toml.bak.1` and the oldest is `hyprsets.toml.bak.5`. For a custom config, these suffixes follow its filename. If the config is a symlink, saves update the file it points to and backups stay beside the link. If the file changes on disk while the home screen is open, HyprSets reloads it instead of overwriting it, and you can repeat your edit. To restore a copy, close the editor and copy the backup over the config. Backups may contain private environment values and are saved with owner-only permissions. A split drag saves once on release. Idle sessions and tab selection do not rotate backups.

HyprSets writes a starter config automatically if missing. Minimal single-workspace example:
```toml
version = 1

[[workset]]
id = "sample"
name = "Sample Workset"
desc = "Code + Browser example"
workspace = ""   # optional; empty uses the workspace active at launch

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
- HyprSets ignores setting names it does not recognise and removes them on the next save. `hyprsets validate` lists them.
- `workspace` accepts a workspace ID, name, or `special[:name]`.
- `monitor` moves the target workspace to a matching monitor by output name (e.g. `DP-1`, `eDP-1`) or description substring.
- `reuse = true` and `silent = true` enable `--reuse` and `--silent` persistently on a workset.
- `match_class` overrides window class matching for new layout windows and `--reuse`; `group = [...]` launches additional windows tabbed inside the same Hyprland window group.
- `[[workset.workspaces]]` lets one workset span multiple workspaces and monitors, each with its own `workspace`, `monitor`, `commands`, `cwd`, `env`, and `layout`.
- `cwd` and `env` can be set per workset, workspace entry, or slot (more specific layers override defaults; `env` keys must be valid POSIX names `[A-Za-z_][A-Za-z0-9_]*` and are exported for compound commands).
- `wait_after_ms` on a layout slot overrides the default `150ms` settle pause after its window appears.
- `launch_timeout_ms` on a layout slot sets how long to wait for its window, and for each of its grouped tabs. The default is `8000`. Raise it for apps that start slowly at login.
- Slot `command` strings are executed through Hyprland's `hl.dsp.exec_cmd`, so shell quoting applies.

### Window reuse

HyprSets tags each window it launches with the slot it belongs to. You can see the `hyprsets:…` tags in `hyprctl clients`. With `--reuse` or `reuse = true`:

1. A tagged window goes back to its own slot, even if other windows have the same class.
2. Any other slot takes an open window that matches its `match_class` or command, preferring windows that belong to no slot. Terminals need a tag or a `match_class`, because their class does not say what runs inside.
3. Slots with no match launch as usual.

- Changing a slot's command, working directory, `match_class` or ID changes its tag. The same goes for changing the workset ID or the order of its workspaces.
- Windows opened before v0.6.0 have no tag. They get one the first time a slot reuses them.
- Entries that use `commands` do not wait for their windows. If an app opens the window from a process that was already running, that window is not tagged.
- The dry run, the cleanup prompt and the launch follow the same plan, so the dry run shows which window each slot will get.

### Per-window placement

Set these fields on any layout leaf, including under `[[workset.workspaces]]`. For example, this workset opens a single floating terminal.

```toml
[[workset]]
id = "notes"
name = "Notes"
desc = "Floating terminal"

[workset.layout]
type = "leaf"
slot_id = 1
command = "xdg-terminal-exec"
mode = "floating"
width = 800
height = 550
x = 120
y = 80
```

- Omitting `mode` or setting `mode = "default"` leaves the window state to Hyprland, as in older configs. Use `"tiled"` to force tiling or `"floating"` to float new and reused windows.
- Only floating slots accept geometry. Width and height are independently optional positive integers in logical pixels. A blank dimension keeps the window’s current size on that axis.
- Omit both `x` and `y` to center after resizing. Set both to signed offsets from the destination monitor’s top left. Capture subtracts the source monitor origin, so changing monitors preserves local offsets. Sizes and positions do not scale to fit a smaller display. Apps and compositor rules may constrain geometry.
- The editor gives each slot a selectable cell. Launch and the Home preview remove floating cells from the split tree and keep the remaining split ratios. Floating windows follow tiled windows in editor order. Use `p` for the layout, `r` for the launch preview, or `hyprsets run notes --dry-run` to check placement without moving anything.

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
