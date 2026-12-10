use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::{
    config::SplitDirection,
    run::{WorkspaceTarget, WorkspaceTargetKind},
};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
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
    pub title: String,
    pub pid: i32,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Monitor {
    pub id: i32,
    pub name: String,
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

pub fn active_monitor() -> Result<Monitor> {
    let raw = run_hyprctl(&["monitors", "-j"])?;
    parse_active_monitor(&raw)
}

pub fn parse_clients(raw: &str) -> Result<Vec<Client>> {
    serde_json::from_str(raw).context("failed to parse hyprctl clients -j output")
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
    let monitors: Vec<Monitor> =
        serde_json::from_str(raw).context("failed to parse hyprctl monitors -j output")?;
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

pub fn format_exec_cmd(cmd: &str) -> String {
    format!("hl.dsp.exec_cmd({})", lua_string(cmd))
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

pub fn exec_cmd(cmd: &str) -> Result<()> {
    eval_dispatch(&format_exec_cmd(cmd))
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
            "workspace": {
                "address": "2",
                "id": 2,
                "type": "normal",
                "name": "2"
            },
            "class": "kitty",
            "title": "Terminal",
            "pid": 4808,
            "tags": ["omarchy-titlebar*"],
            "stableId": "1800000a"
        }]"#;
        let list = parse_clients(payload).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].address, "0x55eefb6debb0");
        assert_eq!(list[0].workspace.id, 2);
        assert_eq!(list[0].class, "kitty");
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
            format_eval_dispatch(&format_exec_cmd("kitty -e sh -c \"echo hi\"")),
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
    }

    #[test]
    #[ignore = "requires a live Hyprland session (read-only smoke check)"]
    fn live_hyprctl_readers_parse_cleanly() {
        let client_list = clients().expect("live hyprctl clients -j should parse");
        let monitor = active_monitor().expect("live hyprctl monitors -j should parse");
        let active = active_client().expect("live hyprctl activewindow -j should parse");

        assert!(
            !monitor.name.is_empty(),
            "active monitor name should not be empty"
        );
        println!(
            "live read-only check ok: clients={}, active_monitor={} (focused={}, active_ws={}:{}, special_ws={}:{}), active_client={}",
            client_list.len(),
            monitor.name,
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
