//! On-demand inspection. Never enter the launch lock, dispatch or config initialization paths.
use super::{
    CleanPolicy, RunOptions,
    actions_layout::{find_reusable_client, is_env_assignment, tokenize_command, visit_commands},
    actions_workspace::{
        EffectiveWorkspace, effective_workspaces, launch_targets, plan_cleanup,
        resolve_monitor_name, split_warning,
    },
    util::is_valid_env_key,
};
use crate::{
    config::{AppConfig, LayoutNode, Workset},
    hyprctl,
};
use anyhow::{Result, bail};
use std::{
    collections::{HashMap, HashSet},
    env,
    io::{self, IsTerminal},
    os::unix::fs::PermissionsExt,
    path::Path,
};

pub fn validate(cfg: &AppConfig) -> Result<()> {
    let mut errors = cfg.unknown_keys.clone();
    let mut ids = HashSet::new();
    if !matches!(cfg.version, 1 | 2) {
        errors.push(format!(
            "unsupported config version {} (expected 1 or 2)",
            cfg.version
        ));
    }
    for ws in &cfg.worksets {
        if !ids.insert(&ws.id) {
            errors.push(format!("duplicate workset id '{}'", ws.id));
        }
        errors.extend(workset_errors(ws, &effective_workspaces(ws)));
    }
    if let Some(id) = &cfg.default_tab
        && id != "all"
        && !cfg.tabs.iter().any(|t| t.id == *id)
    {
        errors.push(format!("unknown default tab '{id}'"));
    }
    let mut assigned = HashSet::new();
    for tab in &cfg.tabs {
        if tab.id == "all" {
            errors.push("tab id 'all' is reserved".into());
        }
        for id in &tab.worksets {
            if !ids.contains(id) {
                errors.push(format!("tab '{}': unknown workset '{id}'", tab.id));
            }
            if !assigned.insert(id) {
                errors.push(format!("tab '{}': duplicate assignment of '{id}'", tab.id));
            }
        }
    }
    if !errors.is_empty() {
        bail!(
            "{} configuration issue(s)\n  - {}",
            errors.len(),
            errors.join("\n  - ")
        );
    }
    Ok(())
}

pub(super) fn workset_errors(ws: &Workset, entries: &[EffectiveWorkspace]) -> Vec<String> {
    let mut errors = Vec::new();
    if ws.id.trim().is_empty() || ws.name.trim().is_empty() {
        errors.push(format!(
            "workset '{}': id and name must not be blank",
            ws.id
        ));
    }
    for (i, entry) in entries.iter().enumerate() {
        let at = format!("workset '{}' entry {}", ws.id, i + 1);
        if let Some(target) = entry.workspace.as_deref().map(str::trim)
            && (matches!(target, "name:" | "special:")
                || target.parse::<i32>().is_ok_and(|id| id <= 0))
        {
            errors.push(format!("{at}: invalid workspace '{target}'"));
        }
        check_context(&at, entry.cwd.as_deref(), &entry.env, &mut errors);
        if let Some(layout) = &entry.layout {
            check_layout(layout, entry, &at, &mut HashSet::new(), &mut errors);
        } else {
            if entry.commands.is_empty() {
                errors.push(format!("{at}: no layout or commands"));
            }
            for (n, cmd) in entry.commands.iter().enumerate() {
                check_command(
                    cmd,
                    &format!("{at} command {}", n + 1),
                    entry.cwd.as_deref(),
                    entry.env.get("PATH"),
                    &mut errors,
                );
            }
        }
    }
    errors
}

fn check_context(
    at: &str,
    cwd: Option<&Path>,
    env: &HashMap<String, String>,
    errors: &mut Vec<String>,
) {
    if let Some(dir) = cwd
        && !dir.is_dir()
    {
        errors.push(format!("{at}: cwd is not a directory: {}", dir.display()));
    }
    for key in env.keys() {
        if !is_valid_env_key(key) {
            errors.push(format!("{at}: invalid environment variable name '{key}'"));
        }
    }
}

fn check_layout(
    node: &LayoutNode,
    entry: &EffectiveWorkspace,
    at: &str,
    ids: &mut HashSet<u32>,
    errors: &mut Vec<String>,
) {
    match node {
        LayoutNode::Split(split) => {
            if !split.ratio.is_finite() || split.ratio <= 0.0 {
                errors.push(format!("{at}: split ratio must be positive and finite"));
            }
            check_layout(&split.left, entry, at, ids, errors);
            check_layout(&split.right, entry, at, ids, errors);
        }
        LayoutNode::Leaf(slot) => {
            let at = format!("{at} slot #{}", slot.slot_id);
            if let Err(err) = slot.placement.validate() {
                errors.push(format!("{at}: {err}"));
            }
            if slot.launch_timeout_ms == Some(0) {
                errors.push(format!("{at}: launch_timeout_ms must be positive"));
            }
            if !ids.insert(slot.slot_id) {
                errors.push(format!("{at}: duplicate slot id"));
            }
            if slot
                .match_class
                .as_deref()
                .is_some_and(|c| c.trim().is_empty())
            {
                errors.push(format!("{at}: blank match_class"));
            }
            check_context(&at, slot.cwd.as_deref(), &slot.env, errors);
            let cwd = slot.cwd.as_deref().or(entry.cwd.as_deref());
            let path = slot.env.get("PATH").or(entry.env.get("PATH"));
            check_command(&slot.command, &at, cwd, path, errors);
            for (i, cmd) in slot.group.iter().enumerate() {
                check_command(cmd, &format!("{at} group {}", i + 1), cwd, path, errors);
            }
        }
    }
}

// Inspect literal executable paths only. Never let the shell evaluate config text.
fn check_command(
    cmd: &str,
    at: &str,
    cwd: Option<&Path>,
    path: Option<&String>,
    errors: &mut Vec<String>,
) {
    let tokens = tokenize_command(cmd);
    let mut words = tokens.iter().map(String::as_str).peekable();
    let mut search = path
        .cloned()
        .or_else(|| env::var("PATH").ok())
        .unwrap_or_default();
    while let Some(&word) = words.peek() {
        if is_env_assignment(word) {
            if let Some(value) = word.strip_prefix("PATH=") {
                search = value.into();
            }
        } else if !matches!(word, "env" | "exec" | "command") || words.len() == 1 {
            break;
        }
        words.next();
    }
    let Some(exe) = words.next() else {
        errors.push(format!("{at}: missing command"));
        return;
    };
    if exe.contains(['$', '`', '~', '*', ';', '&', '|', '(', ')', '<', '>'])
        || exe.starts_with('-')
        || matches!(
            exe,
            "cd" | "echo"
                | "true"
                | "false"
                | "printf"
                | "export"
                | "source"
                | "."
                | ":"
                | "if"
                | "for"
                | "while"
                | "case"
                | "test"
                | "["
                | "{"
                | "!"
        )
    {
        return;
    }
    let cwd = cwd.unwrap_or(Path::new("."));
    let executable = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let found = if exe.contains('/') {
        executable(&cwd.join(exe))
    } else {
        env::split_paths(&search).any(|dir| executable(&cwd.join(dir).join(exe)))
    };
    if !found {
        errors.push(format!(
            "{at}: executable '{exe}' not found or not executable"
        ));
    }
}

#[derive(Default)]
pub struct Preview {
    pub lines: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn preview(ws: &Workset, opts: RunOptions) -> Result<()> {
    let report = preview_report(ws, opts)?;
    for warning in report.warnings {
        eprintln!("{warning}");
    }
    for line in report.lines {
        println!("{line}");
    }
    Ok(())
}

pub fn preview_report(ws: &Workset, opts: RunOptions) -> Result<Preview> {
    let mut report = Preview::default();
    let entries = effective_workspaces(ws);
    let reuse = opts.reuse || ws.reuse;
    let silent = opts.silent || ws.silent;
    let action = match opts.clean_policy {
        CleanPolicy::Clean => "close",
        CleanPolicy::Prompt if io::stdin().is_terminal() => "ask before closing",
        _ => "keep",
    };
    report.lines.push(format!(
        "Dry run — {} ({}) • cleanup: {action} • reuse: {reuse} • silent: {silent}",
        ws.name, ws.id
    ));
    for warning in workset_errors(ws, &entries) {
        report.warnings.push(format!("warning: {warning}"));
    }
    report
        .warnings
        .extend(split_warning(&entries).map(String::from));
    let snapshot = hyprctl::clients()
        .and_then(|clients| launch_targets(&entries).map(|targets| (clients, targets)));
    let (clients, targets, cleanup) = match snapshot {
        Ok((clients, targets)) => {
            let plan = plan_cleanup(&entries, &targets, reuse, &clients)?;
            (clients, targets, Some(plan))
        }
        Err(err) => {
            report.warnings.push(format!(
                "warning: live Hyprland state unavailable ({err}). Cleanup and reuse unknown."
            ));
            (vec![], vec![], None)
        }
    };
    if let Some(plan) = &cleanup {
        let summary = if action == "ask before closing" {
            format!("Windows requiring confirmation: {}", plan.count())
        } else {
            format!("Existing windows to {action}: {}", plan.count())
        };
        report.lines.push(summary);
    }
    let monitors = if cleanup.is_some() && entries.iter().any(|e| e.monitor.is_some()) {
        hyprctl::monitors().ok()
    } else {
        None
    };
    let mut claimed = HashSet::new();
    let mut shown = HashSet::new();
    for (i, entry) in entries.iter().enumerate() {
        let target = targets.get(i);
        let label = target.map(|t| t.hypr_rule_spec()).unwrap_or_else(|| {
            entry
                .workspace
                .clone()
                .filter(|w| !w.trim().is_empty())
                .unwrap_or_else(|| "active".into())
        });
        report.lines.push(format!("Workspace {label}"));
        if let Some(spec) = entry.monitor.as_deref().filter(|s| !s.trim().is_empty()) {
            match &monitors {
                Some(ms) => match resolve_monitor_name(spec, ms) {
                    Some(name) => report.lines.push(format!("  Target monitor {name}")),
                    None => report.lines.push(format!(
                        "  Warning: monitor '{spec}' unavailable, keeping current monitor"
                    )),
                },
                None => report
                    .lines
                    .push(format!("  Target monitor {spec} (unverified)")),
            }
        }
        if let (Some(plan), Some(t)) = (&cleanup, target) {
            let ctx = t.context();
            for client in &clients {
                if ctx.matches(&client.workspace)
                    && plan.contains(client)
                    && shown.insert(&client.address)
                {
                    report.lines.push(format!(
                        "  Would {action} {} ({})",
                        client.class, client.address
                    ));
                }
            }
        }
        let mut n = 0;
        visit_commands(entry, &mut |slot, group| {
            n += 1;
            let kind = if entry.layout.is_none() {
                format!("Command {n}")
            } else if let Some(idx) = group {
                format!("  Group tab {idx}")
            } else {
                format!("Slot #{}", slot.slot_id)
            };
            if slot.placement != Default::default() {
                report
                    .lines
                    .push(format!("  {kind} placement: {}", slot.placement));
            }
            let matched = find_reusable_client(slot, &clients, &claimed);
            if reuse && let Some(c) = matched {
                claimed.insert(c.address.clone());
                let movement = if target.is_some_and(|t| !t.context().matches(&c.workspace)) {
                    format!(" and move from workspace {}", c.workspace.name)
                } else {
                    String::new()
                };
                report.lines.push(format!(
                    "  {kind} — would reuse {} ({}){movement}",
                    c.class, c.address
                ));
            } else {
                let verb = if reuse && cleanup.is_none() {
                    "may launch"
                } else {
                    "would launch"
                };
                let class = slot
                    .match_class
                    .as_ref()
                    .map(|c| format!(" [match_class={c}]"))
                    .unwrap_or_default();
                report
                    .lines
                    .push(format!("  {kind} — {verb} {}{class}", slot.command));
                if let Some(cwd) = slot.cwd.as_ref().or(entry.cwd.as_ref()) {
                    report
                        .lines
                        .push(format!("    Working directory {}", cwd.display()));
                }
                if let Some(class) = &slot.match_class
                    && cleanup.is_some()
                    && matched.is_none()
                {
                    report.lines.push(format!(
                        "    No unclaimed window matches match_class '{class}'. Check the class if the app is open."
                    ));
                }
            }
        });
    }
    Ok(report)
}
