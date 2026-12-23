use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::{
    config::{Placement, SplitDirection, WindowMode},
    run::{WorkspaceTarget, WorkspaceTargetKind},
};

/// Start of the window tags that record which slot a window was launched for.
pub const TAG_PREFIX: &str = "hyprsets:";

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkspaceBasic {
    pub id: i32,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Client {
    pub address: String,
    pub workspace: WorkspaceBasic,
    pub class: String,
    pub initial_class: String,
    pub title: String,
    pub pid: i32,
    pub at: [i32; 2],
    pub size: [i32; 2],
    pub floating: bool,
    pub grouped: Vec<String>,
    pub monitor: i32,
    pub tags: Vec<String>,
}

impl Client {
    pub fn has_tag(&self, tag: &str) -> bool {
        // Hyprland marks tags set by launch rules with an asterisk.
        self.tags.iter().any(|t| t.trim_end_matches('*') == tag)
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub id: i32,
    pub name: String,
    pub description: String,
    pub focused: bool,
    pub active_workspace: WorkspaceBasic,
    pub special_workspace: WorkspaceBasic,
}

fn run_hyprctl(args: &[&str]) -> Result<String> {
    let output = Command::new("hyprctl")
        .args(args)
        .output()
        .with_context(|| format!("failed to execute hyprctl {}", args.join(" ")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        bail!(
            "hyprctl {} failed (status: {}): stdout={:?} stderr={:?}",
            args.join(" "),
            output.status,
            stdout.trim(),
            stderr.trim()
        );
    }
    Ok(stdout)
}

pub fn clients() -> Result<Vec<Client>> {
    let raw = run_hyprctl(&["clients", "-j"])?;
    parse_clients(&raw)
}

pub fn active_client() -> Result<Option<Client>> {
    let raw = run_hyprctl(&["activewindow", "-j"])?;
    parse_active_client(&raw)
}

pub fn monitors() -> Result<Vec<Monitor>> {
    let raw = run_hyprctl(&["monitors", "-j"])?;
    parse_monitors(&raw)
}

pub fn active_monitor() -> Result<Monitor> {
    let raw = run_hyprctl(&["monitors", "-j"])?;
    parse_active_monitor(&raw)
}

/// Whether a boolean option is off. Unknown options and errors count as on.
pub fn option_is_off(name: &str) -> bool {
    run_hyprctl(&["getoption", name])
        .is_ok_and(|out| matches!(out.lines().next(), Some("bool: false" | "int: 0")))
}

pub fn parse_clients(raw: &str) -> Result<Vec<Client>> {
    serde_json::from_str(raw).context("failed to parse hyprctl clients -j output")
}

pub fn parse_monitors(raw: &str) -> Result<Vec<Monitor>> {
    serde_json::from_str(raw).context("failed to parse hyprctl monitors -j output")
}

pub fn parse_active_client(raw: &str) -> Result<Option<Client>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return Ok(None);
    }
    let client: Client =
        serde_json::from_str(trimmed).context("failed to parse hyprctl activewindow -j output")?;
    if client.address.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(client))
}

pub fn parse_active_monitor(raw: &str) -> Result<Monitor> {
    let monitors = parse_monitors(raw)?;
    if let Some(focused) = monitors.iter().find(|m| m.focused) {
        return Ok(focused.clone());
    }
    monitors
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("hyprctl monitors -j returned no monitors"))
}

pub fn lua_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

pub fn format_eval_dispatch(expr: &str) -> String {
    format!("hl.dispatch({expr})")
}

/// Launch a command with window rules for the window it opens.
pub fn format_exec_cmd(cmd: &str, rules: &[(&str, String)]) -> String {
    let cmd = lua_string(cmd);
    if rules.is_empty() {
        return format!("hl.dsp.exec_cmd({cmd})");
    }
    let rules: Vec<_> = rules
        .iter()
        .map(|(name, value)| format!("{name} = {}", lua_string(value)))
        .collect();
    format!("hl.dsp.exec_cmd({cmd}, {{ {} }})", rules.join(", "))
}

pub fn format_tag_window(addr: &str, change: &str) -> String {
    let window = format!("address:{addr}");
    format!(
        "hl.dsp.window.tag({{ tag = {}, window = {} }})",
        lua_string(change),
        lua_string(&window)
    )
}

pub fn format_move_window_to_workspace(addr: &str, workspace_spec: &str, follow: bool) -> String {
    let window = format!("address:{addr}");
    format!(
        "hl.dsp.window.move({{ workspace = {}, follow = {}, window = {} }})",
        lua_string(workspace_spec),
        if follow { "true" } else { "false" },
        lua_string(&window)
    )
}

pub fn format_move_workspace_to_monitor(workspace_spec: &str, monitor: &str) -> String {
    format!(
        "hl.dsp.workspace.move({{ workspace = {}, monitor = {} }})",
        lua_string(workspace_spec),
        lua_string(monitor)
    )
}

pub fn format_toggle_group() -> String {
    "hl.dsp.group.toggle()".to_string()
}

pub fn format_move_window_into_group(dir: &str) -> String {
    format!("hl.dsp.window.move({{ into_group = {} }})", lua_string(dir))
}

pub fn format_focus_monitor(monitor: &str) -> String {
    format!("hl.dsp.focus({{ monitor = {} }})", lua_string(monitor))
}

pub fn format_focus_window(addr: &str) -> String {
    let window = format!("address:{addr}");
    format!("hl.dsp.focus({{ window = {} }})", lua_string(&window))
}

pub fn format_focus_workspace(target: &WorkspaceTarget) -> String {
    match target.kind() {
        WorkspaceTargetKind::Id(id) => {
            format!("hl.dsp.focus({{ workspace = \"{id}\" }})")
        }
        WorkspaceTargetKind::Name(name) => {
            let ws = format!("name:{name}");
            format!("hl.dsp.focus({{ workspace = {} }})", lua_string(&ws))
        }
        WorkspaceTargetKind::Special(None) => "hl.dsp.workspace.toggle_special()".to_string(),
        WorkspaceTargetKind::Special(Some(name)) => {
            format!("hl.dsp.workspace.toggle_special({})", lua_string(name))
        }
    }
}

pub fn format_close_window(addr: &str) -> String {
    let window = format!("address:{addr}");
    format!(
        "hl.dsp.window.close({{ window = {} }})",
        lua_string(&window)
    )
}

pub fn format_layout_splitratio_exact(ratio: f32) -> String {
    format!("hl.dsp.layout(\"splitratio {ratio:.3} exact\")")
}

pub fn format_layout_preselect(direction: SplitDirection) -> String {
    match direction {
        SplitDirection::Horizontal => "hl.dsp.layout(\"preselect r\")".to_string(),
        SplitDirection::Vertical => "hl.dsp.layout(\"preselect d\")".to_string(),
    }
}

pub fn apply_placement(addr: &str, p: Placement) -> Result<()> {
    p.validate()?;
    let action = match p.mode {
        WindowMode::Default => return Ok(()),
        WindowMode::Tiled => "off",
        WindowMode::Floating => "on",
    };
    let window = lua_string(&format!("address:{addr}"));
    eval_dispatch(&format!(
        "hl.dsp.window.float({{ action = \"{action}\", window = {window} }})"
    ))?;
    if p.mode == WindowMode::Tiled {
        return Ok(());
    }
    // Query after moving and floating so partial sizes and monitor offsets use the destination.
    let current = clients()?
        .into_iter()
        .find(|c| c.address == addr)
        .context("floating window disappeared")?;
    if p.width.is_some() || p.height.is_some() {
        let w = p.width.unwrap_or(current.size[0]);
        let h = p.height.unwrap_or(current.size[1]);
        if w <= 0 || h <= 0 {
            bail!("unavailable floating size for {addr}");
        }
        eval_dispatch(&format!(
            "hl.dsp.window.resize({{ x = {w}, y = {h}, relative = false, window = {window} }})"
        ))?;
    }
    if let (Some(x), Some(y)) = (p.x, p.y) {
        let m = monitors()?
            .into_iter()
            .find(|m| m.id == current.monitor)
            .context("destination monitor unavailable")?;
        let x = m.x.checked_add(x).context("floating x overflow")?;
        let y = m.y.checked_add(y).context("floating y overflow")?;
        eval_dispatch(&format!(
            "hl.dsp.window.move({{ x = {x}, y = {y}, relative = false, window = {window} }})"
        ))
    } else {
        eval_dispatch(&format!("hl.dsp.window.center({{ window = {window} }})"))
    }
}

pub fn eval_dispatch(expr: &str) -> Result<()> {
    let lua = format_eval_dispatch(expr);
    let output = Command::new("hyprctl")
        .args(["eval", &lua])
        .output()
        .with_context(|| format!("failed to execute hyprctl eval for {expr}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() || stdout.trim() != "ok" {
        bail!(
            "hyprctl eval failed for {lua} (status: {}): stdout={:?} stderr={:?}",
            output.status,
            stdout.trim(),
            stderr.trim()
        );
    }
    Ok(())
}

pub fn exec_cmd(cmd: &str, rules: &[(&str, String)]) -> Result<()> {
    eval_dispatch(&format_exec_cmd(cmd, rules))
}

pub fn move_window_out_of_group(addr: &str) -> Result<()> {
    let window = lua_string(&format!("address:{addr}"));
    eval_dispatch(&format!(
        "hl.dsp.window.move({{ out_of_group = true, window = {window} }})"
    ))
}

/// Record the slot a window belongs to, replacing any earlier one.
pub fn assign_slot_tag(client: &Client, tag: &str) {
    let stale = client
        .tags
        .iter()
        .filter(|t| t.starts_with(TAG_PREFIX) && t.trim_end_matches('*') != tag)
        .map(|t| format!("-{t}"));
    let new = (!client.has_tag(tag)).then(|| format!("+{tag}"));
    for change in stale.chain(new) {
        if let Err(err) = eval_dispatch(&format_tag_window(&client.address, &change)) {
            eprintln!(
                "warning: could not tag {} window, so reuse may not recognise it: {err}",
                client.class
            );
            return;
        }
    }
}

pub fn move_window_to_workspace(addr: &str, workspace_spec: &str, follow: bool) -> Result<()> {
    eval_dispatch(&format_move_window_to_workspace(
        addr,
        workspace_spec,
        follow,
    ))
}

pub fn move_workspace_to_monitor(workspace_spec: &str, monitor: &str) -> Result<()> {
    eval_dispatch(&format_move_workspace_to_monitor(workspace_spec, monitor))
}

pub fn toggle_group() -> Result<()> {
    eval_dispatch(&format_toggle_group())
}

pub fn move_window_into_group(dir: &str) -> Result<()> {
    eval_dispatch(&format_move_window_into_group(dir))
}

pub fn focus_monitor(monitor: &str) -> Result<()> {
    eval_dispatch(&format_focus_monitor(monitor))
}

pub fn focus_window(addr: &str) -> Result<()> {
    eval_dispatch(&format_focus_window(addr))
}

pub fn focus_workspace(target: &WorkspaceTarget) -> Result<()> {
    eval_dispatch(&format_focus_workspace(target))
}

pub fn close_window(addr: &str) -> Result<()> {
    eval_dispatch(&format_close_window(addr))
}

pub fn layout_splitratio_exact(ratio: f32) -> Result<()> {
    eval_dispatch(&format_layout_splitratio_exact(ratio))
}

pub fn layout_preselect(direction: SplitDirection) -> Result<()> {
    eval_dispatch(&format_layout_preselect(direction))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_string_escapes_special_characters() {
        assert_eq!(lua_string("simple"), "\"simple\"");
        assert_eq!(
            lua_string("a\\b\"c\nd\re\0f"),
            "\"a\\\\b\\\"c\\nd\\re\\0f\""
        );
    }

    #[test]
    fn parse_active_client_handles_empty_object_and_extra_fields() {
        assert_eq!(parse_active_client("{}").unwrap(), None);
        assert_eq!(parse_active_client("  ").unwrap(), None);

        let payload = r#"{
            "address": "0x55eefb7eaa20",
            "mapped": true,
            "hidden": false,
            "visible": true,
            "acceptsInput": true,
            "workspace": {
                "address": "11",
                "id": 11,
                "type": "normal",
                "name": "11"
            },
            "class": "orca",
            "title": "Orca",
            "pid": 4801,
            "pinFullscreened": false,
            "fullscreenHandler": "default",
            "allowedOverFullscreen": true,
            "stableId": "1800000c"
        }"#;
        let client = parse_active_client(payload)
            .unwrap()
            .expect("should parse active client");
        assert_eq!(client.address, "0x55eefb7eaa20");
        assert_eq!(client.workspace.id, 11);
        assert_eq!(client.workspace.name, "11");
        assert_eq!(client.class, "orca");
        assert_eq!(client.title, "Orca");
        assert_eq!(client.pid, 4801);
    }

    #[test]
    fn parse_clients_handles_hyprland_057_payload() {
        let payload = r#"[{
            "address": "0x55eefb6debb0",
            "mapped": true,
            "visible": true,
            "at": [512, 1482],
            "size": [1536, 986],
            "workspace": {
                "address": "2",
                "id": 2,
                "type": "normal",
                "name": "2"
            },
            "floating": true,
            "monitor": 1,
            "class": "kitty",
            "initialClass": "kitty-init",
            "title": "Terminal",
            "pid": 4808,
            "grouped": ["0x55eefb6debb0", "0x55eefb6deb00"],
            "tags": ["omarchy-titlebar*"],
            "stableId": "1800000a"
        }]"#;
        let list = parse_clients(payload).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].address, "0x55eefb6debb0");
        assert_eq!(list[0].workspace.id, 2);
        assert_eq!(list[0].class, "kitty");
        assert_eq!(list[0].initial_class, "kitty-init");
        assert_eq!(list[0].at, [512, 1482]);
        assert_eq!(list[0].size, [1536, 986]);
        assert!(list[0].floating);
        assert_eq!(list[0].monitor, 1);
        assert_eq!(list[0].grouped, vec!["0x55eefb6debb0", "0x55eefb6deb00"]);
    }

    #[test]
    fn parse_monitors_reads_description_and_fields() {
        let payload = r#"[
            {
                "id": 0,
                "name": "eDP-1",
                "description": "EDO EDO14.55",
                "focused": false,
                "activeWorkspace": { "address": "3", "id": 3, "type": "normal", "name": "3" },
                "specialWorkspace": { "address": "", "type": "", "name": "" }
            },
            {
                "id": 1,
                "name": "DP-1",
                "description": "Dell Inc. DELL U2723QE",
                "focused": true,
                "activeWorkspace": { "address": "11", "id": 11, "type": "normal", "name": "11" },
                "specialWorkspace": { "address": "", "type": "", "name": "" }
            }
        ]"#;
        let list = parse_monitors(payload).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "eDP-1");
        assert_eq!(list[0].description, "EDO EDO14.55");
        assert_eq!(list[1].name, "DP-1");
        assert_eq!(list[1].description, "Dell Inc. DELL U2723QE");
        assert!(list[1].focused);
    }

    #[test]
    fn parse_active_monitor_picks_focused_and_handles_missing_special_id() {
        let payload = r#"[
            {
                "id": 0,
                "name": "eDP-1",
                "focused": false,
                "activeWorkspace": { "address": "3", "id": 3, "type": "normal", "name": "3" },
                "specialWorkspace": { "address": "", "type": "", "name": "" },
                "solitary": "0"
            },
            {
                "id": 1,
                "name": "DP-1",
                "focused": true,
                "activeWorkspace": { "address": "11", "id": 11, "type": "normal", "name": "11" },
                "specialWorkspace": { "address": "", "type": "", "name": "" }
            }
        ]"#;
        let mon = parse_active_monitor(payload).unwrap();
        assert_eq!(mon.id, 1);
        assert_eq!(mon.name, "DP-1");
        assert!(mon.focused);
        assert_eq!(mon.active_workspace.id, 11);
        assert_eq!(mon.special_workspace.id, 0);
        assert_eq!(mon.special_workspace.name, "");
    }

    #[test]
    fn parse_active_monitor_falls_back_to_first_when_none_focused() {
        let payload = r#"[
            {
                "id": 0,
                "name": "eDP-1",
                "focused": false,
                "activeWorkspace": { "id": 1, "name": "1" },
                "specialWorkspace": { "name": "" }
            }
        ]"#;
        let mon = parse_active_monitor(payload).unwrap();
        assert_eq!(mon.id, 0);
        assert_eq!(mon.name, "eDP-1");
    }

    #[test]
    fn format_dispatch_helpers_match_hyprland_057_lua_api() {
        assert_eq!(
            format_eval_dispatch(&format_exec_cmd("kitty -e sh -c \"echo hi\"", &[])),
            r#"hl.dispatch(hl.dsp.exec_cmd("kitty -e sh -c \"echo hi\""))"#
        );
        assert_eq!(
            format_focus_window("0x55eefb7eaa20"),
            r#"hl.dsp.focus({ window = "address:0x55eefb7eaa20" })"#
        );
        assert_eq!(
            format_close_window("0x55eefb7eaa20"),
            r#"hl.dsp.window.close({ window = "address:0x55eefb7eaa20" })"#
        );
        assert_eq!(
            format_focus_workspace(&WorkspaceTarget::from_raw("5")),
            r#"hl.dsp.focus({ workspace = "5" })"#
        );
        assert_eq!(
            format_focus_workspace(&WorkspaceTarget::from_raw("name:dev")),
            r#"hl.dsp.focus({ workspace = "name:dev" })"#
        );
        assert_eq!(
            format_focus_workspace(&WorkspaceTarget::from_raw("special")),
            "hl.dsp.workspace.toggle_special()"
        );
        assert_eq!(
            format_focus_workspace(&WorkspaceTarget::from_raw("special:notes")),
            r#"hl.dsp.workspace.toggle_special("notes")"#
        );
        assert_eq!(
            format_layout_splitratio_exact(1.2),
            r#"hl.dsp.layout("splitratio 1.200 exact")"#
        );
        assert_eq!(
            format_layout_preselect(SplitDirection::Horizontal),
            r#"hl.dsp.layout("preselect r")"#
        );
        assert_eq!(
            format_layout_preselect(SplitDirection::Vertical),
            r#"hl.dsp.layout("preselect d")"#
        );
        assert_eq!(
            format_exec_cmd("kitty", &[("workspace", "3".into())]),
            r#"hl.dsp.exec_cmd("kitty", { workspace = "3" })"#
        );
        assert_eq!(
            format_exec_cmd(
                "kitty",
                &[
                    ("workspace", "name:dev silent".into()),
                    ("tag", "+hyprsets:1".into())
                ]
            ),
            r#"hl.dsp.exec_cmd("kitty", { workspace = "name:dev silent", tag = "+hyprsets:1" })"#
        );
        assert_eq!(
            format_move_window_to_workspace("0x55eefb7eaa20", "4", true),
            r#"hl.dsp.window.move({ workspace = "4", follow = true, window = "address:0x55eefb7eaa20" })"#
        );
        assert_eq!(
            format_move_window_to_workspace("0x55eefb7eaa20", "name:ops", false),
            r#"hl.dsp.window.move({ workspace = "name:ops", follow = false, window = "address:0x55eefb7eaa20" })"#
        );
        assert_eq!(
            format_move_workspace_to_monitor("2", "DP-1"),
            r#"hl.dsp.workspace.move({ workspace = "2", monitor = "DP-1" })"#
        );
        assert_eq!(format_toggle_group(), "hl.dsp.group.toggle()");
        assert_eq!(
            format_move_window_into_group("l"),
            r#"hl.dsp.window.move({ into_group = "l" })"#
        );
        assert_eq!(
            format_focus_monitor("eDP-1"),
            r#"hl.dsp.focus({ monitor = "eDP-1" })"#
        );
    }

    #[test]
    #[ignore = "requires a live Hyprland session (read-only smoke check)"]
    fn live_hyprctl_readers_parse_cleanly() {
        let client_list = clients().expect("live hyprctl clients -j should parse");
        let monitor_list = monitors().expect("live hyprctl monitors -j should parse");
        let monitor = active_monitor().expect("live hyprctl monitors -j should parse");
        let active = active_client().expect("live hyprctl activewindow -j should parse");

        assert!(
            !monitor_list.is_empty(),
            "monitors list should not be empty"
        );
        assert!(
            !monitor.name.is_empty(),
            "active monitor name should not be empty"
        );
        assert!(
            monitor_list.iter().any(|m| !m.description.is_empty()),
            "at least one monitor should report a description"
        );
        if let Some(first_client) = client_list.first() {
            assert!(
                first_client.size[0] >= 0 && first_client.size[1] >= 0,
                "client geometry should parse cleanly"
            );
            let _ = (
                &first_client.at,
                first_client.floating,
                &first_client.grouped,
                &first_client.initial_class,
                first_client.monitor,
            );
        }
        println!(
            "live read-only check ok: clients={}, monitors={}, active_monitor={} (desc={:?}, focused={}, active_ws={}:{}, special_ws={}:{}), active_client={}",
            client_list.len(),
            monitor_list.len(),
            monitor.name,
            monitor.description,
            monitor.focused,
            monitor.active_workspace.id,
            monitor.active_workspace.name,
            monitor.special_workspace.id,
            monitor.special_workspace.name,
            active
                .as_ref()
                .map(|c| format!("{} ({})", c.class, c.address))
                .unwrap_or_else(|| "<none>".to_string())
        );
    }
}
