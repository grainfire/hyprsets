# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

## [0.6.0] - 2026-12-22
### Added
- Recognise windows that HyprSets launched, using Hyprland window tags. `--reuse` now works for terminals without `match_class` and returns several windows of one app to their own slots.

### Changed
- The dry run, the cleanup prompt and the launch follow one plan made from the same list of open windows. A window that closes in the meantime is launched again.
- When matching by class, prefer windows that do not belong to another slot.

### Fixed
- Keep split windows out of a neighbouring slot's tab group when Hyprland's `group:auto_group` is on, which is the default.

## [0.5.3] - 2026-12-22
### Added
- Undo changes in the layout editor with `u`.
- Report setting names that HyprSets does not recognise, such as typos. `hyprsets validate` lists them as errors, and launches, captures and the home screen warn about them.
- Warn when Hyprland will ignore a layout's split directions because `dwindle:preserve_split` is off.

### Changed
- Double-clicking a slot in the editor edits its command instead of splitting it. Splitting selects the new slot.
- Repeated ratio changes in the editor save once and count as one undo step.
- `--silent` leaves focus alone unless a layout has splits or grouped tabs, which need it briefly.
- Launches that keep existing windows report configuration problems as warnings and open what still works.

### Fixed
- Return to the home screen with the error when a launch started there fails.
- Hide a special workspace again after a silent launch opened it.
- Launch into the unnamed `special` workspace instead of timing out.
- Open both windows when two slots share an ID.
- Move a workset to the chosen tab with `capture --force --tab` instead of leaving it in two tabs.
- Show the workspace and monitor of a single `[[workset.workspaces]]` entry in `hyprsets list`.
- Show the real default wait in the slot editor.
- Restore the terminal if HyprSets crashes.

## [0.5.2] - 2026-12-21
### Added
- Set `launch_timeout_ms` on a layout slot to change how long HyprSets waits for its window and grouped tabs. The default is still 8 seconds.

### Fixed
- Continue with the remaining slots, tabs and workspaces when a window does not appear in time. The run lists the missing windows at the end and exits with an error.
- Keep a symlinked config as a symlink and update the file it points to.
- Reload the config instead of overwriting it when it changed on disk while the home screen was open.

## [0.5.1] - 2026-12-21
### Added
- Set each layout slot to default, tiled or floating. Press `f` or click **Placement** in the editor, or use the `mode`, `width`, `height`, `x` and `y` fields in the config.
- Position floating windows relative to the destination monitor, or leave the position blank to center them. Placement applies to new and reused windows.
- Show window placement in the layout preview and the launch dry run. Invalid placement settings are reported by `hyprsets validate` and stop a launch before any windows change.

### Changed
- Capture records floating windows with their size and monitor-relative position instead of skipping them, including on workspaces with only floating windows. Captured tiled windows are saved with `mode = "tiled"`.
- Floating windows launch after tiled windows and do not take up a split. Slots without a `mode` still follow Hyprland's window rules.

## [0.5.0] - 2026-12-13
### Added
- Search the current tab with `/`, preview the saved layout with `p`, and open keyboard help with `?`.
- Press `r` for a read-only launch plan or `V` to validate the saved configuration.
- Press `E` to configure window reuse, focus restoration and monitor targets.
- Follow launch progress by workspace, command, layout slot and grouped tab.

### Changed
- The home screen adapts its columns and shortcuts to the terminal size. Wide terminals show the selected layout beside the list.
- Skip redraws for mouse movement that leaves the selection and hover state unchanged. Release builds use size optimization and thin link-time optimization.

## [0.4.3] - 2026-12-13
### Added
- Keep the five most recent configuration backups beside the config file. Dragging a split saves once on release.

### Fixed
- Check all entries of the selected workset before closing any windows, including commands in grouped tabs.
- Wait for the windows selected for cleanup by address and process ID, so unrelated windows can open or close during launch.
- Include named workspaces in `capture --all-workspaces` even when their IDs are zero or negative. Special workspaces remain excluded.

## [0.4.2] - 2026-12-12
### Added
- Run `hyprsets validate` to check the saved configuration and local commands offline.
- Run `hyprsets run <id> --dry-run` to preview cleanup, reuse, moves, and launches without changing the desktop.

### Fixed
- Home and editor shortcuts wrap at button boundaries and mouse targets follow the visible labels.
- Special workspaces with missing numeric IDs are matched by name so cleanup cannot confuse two different special workspaces.

## [0.4.0] - 2026-12-12
### Added
- Press `s` on the home screen or run `hyprsets capture <id>` to save a live layout, including split ratios, tab groups, and monitor assignments. Use `--all-workspaces` to capture all nonempty normal workspaces or `--dry-run` to preview the TOML.
- Run `hyprsets list` to see workspace targets, monitors, slot counts, and tabs. Use `--json` for scripts.
- Assign workspaces to monitors and group several applications in one tiled slot. Press `[` or `]` in the editor to switch between workspaces.
- Use `--reuse` to move matching windows into a workset and `--silent` to restore focus after launch.
- Choose `k` to keep existing windows, `y` to close them, or `n` to cancel. The CLI accepts `--keep` and `--clean`.

### Changed
- HyprSets now uses `hyprctl` directly for JSON queries and Lua dispatches. It requires Hyprland 0.55+ with `hyprctl eval` support. Building from source requires Rust 1.88+.
- The default pause between layout slots dropped from 1 second to 150 ms. Set `wait_after_ms` for slower applications. Sequential commands still run 1 second apart.
- Non-interactive launches keep existing windows unless you pass `--clean`.
- The desktop launcher uses `xdg-terminal-exec` with the Omarchy floating terminal app ID.

### Fixed
- The cleanup prompt counts windows across all target workspaces and excludes windows reserved for reuse. Only confirmed windows can be closed.
- HyprSets checks launch identity before moving new windows between workspaces. For apps that open windows through an existing process, it accepts a unique class match on the target workspace. Update `match_class` if an application changes its window class.
- Editing a sequential workset preserves its commands and launch order. Layout and workspace target edits apply to the selected workspace.
- Tiled launches respect the configured split direction and ratio.
- The TUI follows terminal colors so selections remain readable on light and dark backgrounds.
- Configuration and UI state saves are atomic. HyprSets validates environment variable names and exports values for the entire compound command.

## [0.3.3] - 2025-12-19
### Fixed
- Preserve workset order within a tab when editing or reassigning worksets.

## [0.3.2] - 2025-12-17
### Added
- Per-slot launch delay override via `wait_after_ms` (defaults to 1s), editable from the layout editor slot dialog.

## [0.3.1] - 2025-12-08
### Changed
- Home tab bar now uses ratatui tabs with proper padding, hover/click hitboxes (including a clickable "+ Add" action), and aligned table spacing.
### Fixed
- Workset launch now keeps the target workspace focused while windows spawn, preventing apps from opening on the wrong workspace when the user switches during launch.

## [0.3.0] - 2025-12-08
### Added
- Tabbed workset management: single-tab membership, tab menu (reorder/rename/delete), assign dialog (`a`), tab-aware new/edit dialogs (default to current tab), and cleanup of stale tab references when worksets are removed.
- Refactored UI and runtime modules (home actions/events/render/tabs + run workspace/layout/lock/util) and added unit tests for workspace targets, split ratios, and command building utilities.

### Fixed
- Layout launch now preserves the configured split tree order: no unnecessary split toggles and correct focus anchoring so slots spawn in the intended panes.

## [0.2.1] - 2025-12-04
### Changed
- Workset list now supports multi-digit numeric selection (including `0` for the 10th entry); Enter launches the currently selected workset.

## [0.2.0] - 2025-12-03
### Added
- Configurable workspace targets per workset (including `special` scratchpads), plus a workspace column on the home list to show destinations.
- Launch lock and workspace focus handling so only one run proceeds at a time and the target workspace stays active while commands/layouts spawn.
- Added `hyprsets version` subcommand.
- UI improvements: workset ID editing, wrap-around navigation, and remembering the last selection after edits.
- Release automation pulls GitHub release descriptions from `CHANGELOG.md`.

### Changed
- Workset changes now auto-save during actions; exit-time bulk saves were removed.
- Reduced UI noise by removing ratio tweak toasts and waiting for workspace cleanup to settle before launching.

### Fixed
- Launching to scratchpad workspaces now works reliably, and cleanup targets the intended workspace.
- Cursor visibility in the new-workset dialog and launch lock file handling were corrected.

## [0.1.0] - 2025-12-03
### Added
- Initial release of HyprSets with a TUI home screen to run, duplicate, reorder, or delete worksets with keyboard and mouse.
- Layout editor that mirrors Hyprland-style splits, supports ratio tweaks, and edits slot commands in place.
- Launch workflows that traverse layouts or run sequential commands, with optional workspace targeting including special workspaces.
- Prompt to close existing windows on the active workspace before launching to keep layouts tidy.
- Config stored in TOML under `~/.config/hyprsets/hyprsets.toml`, created automatically with a sample.
