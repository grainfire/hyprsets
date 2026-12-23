use std::{
    collections::{HashMap, HashSet},
    path::Path,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};

use crate::{
    config::{LayoutNode, WindowMode, WindowSlot},
    hyprctl::{self, Client},
};

use super::{
    DEFAULT_SETTLE_DELAY, HYPR_SPLIT_MAX, HYPR_SPLIT_MIN, SLOT_LAUNCH_DELAY, WINDOW_APPEAR_TIMEOUT,
    WINDOW_POLL_INTERVAL,
    actions_workspace::{
        EffectiveWorkspace, RunOptions, WorkspaceContext, WorkspaceTarget, ensure_workspace_focus,
    },
    build_exec_command,
    plan::{LaunchPlan, SlotKey},
};

const GENERIC_TERMINALS: &[&str] = &[
    "foot",
    "alacritty",
    "kitty",
    "ghostty",
    "com.mitchellh.ghostty",
    "wezterm",
    "xdg-terminal-exec",
    "omarchy-launch-terminal",
];

fn transient_slot(command: &str) -> WindowSlot {
    WindowSlot {
        placement: Default::default(),
        slot_id: 0,
        command: command.to_string(),
        cwd: None,
        env: HashMap::new(),
        wait_after_ms: None,
        launch_timeout_ms: None,
        group: Vec::new(),
        match_class: None,
    }
}

pub(super) fn tokenize_command(cmd: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in cmd.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && !in_single {
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if ch.is_whitespace() && !in_single && !in_double {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

pub(super) fn is_env_assignment(token: &str) -> bool {
    let Some((key, _)) = token.split_once('=') else {
        return false;
    };
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn extract_launched_command(cmd: &str) -> Option<(String, Vec<String>)> {
    let tokens = tokenize_command(cmd);
    let mut idx = 0usize;

    while idx < tokens.len() {
        let tok = tokens[idx].as_str();
        if tok == "env" {
            idx += 1;
            continue;
        }
        if is_env_assignment(tok) {
            idx += 1;
            continue;
        }
        let base = Path::new(tok)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(tok);
        if base == "uwsm-app" {
            idx += 1;
            while idx < tokens.len() {
                let arg = tokens[idx].as_str();
                if arg == "--" {
                    idx += 1;
                    break;
                }
                if arg.starts_with('-') {
                    idx += 1;
                    // Skip flag value for flags like -s/-t if not using =
                    if matches!(arg, "-s" | "-t" | "-d" | "-a") && idx < tokens.len() {
                        idx += 1;
                    }
                    continue;
                }
                break;
            }
            continue;
        }
        let exe = base.to_string();
        let rest = tokens[idx + 1..].to_vec();
        return Some((exe, rest));
    }
    None
}

fn extract_webapp_host_and_path(args: &[String]) -> Option<(String, Option<String>)> {
    let url = args.iter().find(|a| !a.starts_with('-'))?;
    let stripped = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))
        .unwrap_or(url.trim());
    let without_query = stripped.split(['?', '#']).next().unwrap_or(stripped);
    let (host_port, rest_path) = match without_query.split_once('/') {
        Some((h, p)) => (h, p.trim_matches('/')),
        None => (without_query, ""),
    };
    let host = host_port
        .split(':')
        .next()
        .unwrap_or(host_port)
        .trim()
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let first_seg = rest_path
        .split('/')
        .find(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    Some((host, first_seg))
}

pub(crate) fn find_reusable_client<'a>(
    slot: &WindowSlot,
    clients: &'a [Client],
    claimed: &HashSet<String>,
) -> Option<&'a Client> {
    if let Some(pattern) = slot
        .match_class
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        return clients.iter().find(|c| {
            !claimed.contains(&c.address)
                && (c.class.eq_ignore_ascii_case(pattern)
                    || c.initial_class.eq_ignore_ascii_case(pattern))
        });
    }

    let (exe, args) = extract_launched_command(&slot.command)?;
    let exe_lower = exe.to_ascii_lowercase();

    if GENERIC_TERMINALS.iter().any(|t| *t == exe_lower) {
        return None;
    }

    if exe_lower == "omarchy-launch-webapp" {
        let (host, path_seg) = extract_webapp_host_and_path(&args)?;
        if let Some(seg) = &path_seg
            && let Some(exact) = clients.iter().find(|c| {
                if claimed.contains(&c.address) {
                    return false;
                }
                let cls = c.class.to_ascii_lowercase();
                let init = c.initial_class.to_ascii_lowercase();
                (cls.contains(&host) && cls.contains(seg.as_str()))
                    || (init.contains(&host) && init.contains(seg.as_str()))
            })
        {
            return Some(exact);
        }
        return clients.iter().find(|c| {
            if claimed.contains(&c.address) {
                return false;
            }
            let cls = c.class.to_ascii_lowercase();
            let init = c.initial_class.to_ascii_lowercase();
            cls.contains(&host) || init.contains(&host)
        });
    }

    let stripped = exe_lower.strip_suffix("-bin").unwrap_or(&exe_lower);
    clients.iter().find(|c| {
        if claimed.contains(&c.address) {
            return false;
        }
        c.class.eq_ignore_ascii_case(&exe_lower)
            || c.initial_class.eq_ignore_ascii_case(&exe_lower)
            || c.class.eq_ignore_ascii_case(stripped)
            || c.initial_class.eq_ignore_ascii_case(stripped)
    })
}

/// Visit each window's command in launch order, with its tab number (0 for the slot itself).
pub(super) fn visit_commands(
    entry: &EffectiveWorkspace,
    visit: &mut impl FnMut(&WindowSlot, usize),
) {
    if let Some(layout) = &entry.layout {
        let (tiles, floats) = layout.partition_windows();
        for node in tiles.iter().chain(&floats) {
            visit_slots(node, false, visit);
        }
    } else {
        for (i, cmd) in entry.commands.iter().enumerate() {
            let mut slot = transient_slot(cmd);
            slot.slot_id = i as u32;
            visit(&slot, 0);
        }
    }
}

// Match run_layout_inner: launch the leftmost anchor, then the right
// subtree, then the rest of the left subtree. Reuse depends on this order.
fn visit_slots(node: &LayoutNode, skip_anchor: bool, visit: &mut impl FnMut(&WindowSlot, usize)) {
    if !skip_anchor {
        let mut anchor = node;
        while let LayoutNode::Split(split) = anchor {
            anchor = &split.left;
        }
        if let LayoutNode::Leaf(slot) = anchor {
            visit(slot, 0);
            for (i, cmd) in slot.group.iter().enumerate() {
                let mut tab = transient_slot(cmd);
                tab.slot_id = slot.slot_id;
                tab.cwd = slot.cwd.clone();
                visit(&tab, i + 1);
            }
        }
    }
    if let LayoutNode::Split(split) = node {
        visit_slots(&split.right, false, visit);
        visit_slots(&split.left, true, visit);
    }
}

pub(crate) fn relative_direction_toward(from: &Client, to: &Client) -> &'static str {
    let from_cx = from.at[0] as f64 + from.size[0] as f64 / 2.0;
    let from_cy = from.at[1] as f64 + from.size[1] as f64 / 2.0;
    let to_cx = to.at[0] as f64 + to.size[0] as f64 / 2.0;
    let to_cy = to.at[1] as f64 + to.size[1] as f64 / 2.0;
    let dx = to_cx - from_cx;
    let dy = to_cy - from_cy;
    if dx.abs() >= dy.abs() {
        if dx >= 0.0 { "r" } else { "l" }
    } else if dy >= 0.0 {
        "d"
    } else {
        "u"
    }
}

fn exec_on_target(
    exec: &str,
    workspace_target: &WorkspaceTarget,
    silent: bool,
    rule: Option<(&'static str, String)>,
) -> Result<()> {
    let spec = workspace_target.hypr_rule_spec();
    let workspace = if silent {
        Some(("workspace", format!("{spec} silent")))
    } else {
        // A visible special workspace already has focus.
        (!workspace_target.is_special()).then_some(("workspace", spec))
    };
    let rules: Vec<_> = workspace.into_iter().chain(rule).collect();
    hyprctl::exec_cmd(exec, &rules)
}

// Single-instance applications can open windows in an older process.
// Only accept a unique class match on the destination in that case.
fn matches_launch_class(slot: &WindowSlot, client: &Client) -> bool {
    if find_reusable_client(slot, std::slice::from_ref(client), &HashSet::new()).is_some() {
        return true;
    }
    if slot
        .match_class
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return false;
    }
    let Some((exe, args)) = extract_launched_command(&slot.command) else {
        return false;
    };
    let exe = exe.to_ascii_lowercase();
    [&client.class, &client.initial_class].iter().any(|class| {
        let class = class.to_ascii_lowercase();
        if class.is_empty() {
            return false;
        }
        if let Some(id) = args.iter().find_map(|a| a.strip_prefix("--app-id=")) {
            return class.eq_ignore_ascii_case(id);
        }
        match exe.as_str() {
            "omarchy-launch-terminal" | "xdg-terminal-exec" => {
                crate::capture::is_terminal_class(&class)
            }
            "omarchy-launch-browser" => {
                crate::capture::BROWSERS.contains(&class.as_str())
                    || matches!(class.as_str(), "firefox" | "brave" | "zen")
            }
            _ => class == exe || class.rsplit('.').next() == Some(exe.as_str()),
        }
    })
}

fn select_new_client<'a>(
    slot: &WindowSlot,
    workspace: &WorkspaceContext,
    known: &HashSet<String>,
    clients: &'a [Client],
    mut tagged: impl FnMut(i32) -> bool,
) -> Option<&'a Client> {
    let mut fallback = None;
    let mut ambiguous = false;
    for c in clients
        .iter()
        .filter(|c| !c.address.is_empty() && !known.contains(&c.address))
    {
        let explicit = slot
            .match_class
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if explicit && !matches_launch_class(slot, c) {
            continue;
        }
        if tagged(c.pid) {
            return Some(c);
        }
        if workspace.matches(&c.workspace) && (explicit || matches_launch_class(slot, c)) {
            ambiguous |= fallback.is_some();
            fallback = Some(c);
        }
    }
    if ambiguous { None } else { fallback }
}

/// Launch a window and wait for it. Returns `None` if it does not appear in time.
fn launch_slot(
    exec: &str,
    slot: &WindowSlot,
    key: SlotKey,
    state: &LayoutRunState<'_>,
) -> Result<Option<String>> {
    let workspace = state.workspace;
    let workspace_target = state.workspace_target;
    let opts = state.opts;
    let is_tab = key.2 > 0;
    let known = hyprctl::clients()?.into_iter().map(|c| c.address).collect();
    let marker = format!("HYPRSETS_LAUNCH_ID={:032x}", rand::random::<u128>());
    exec_on_target(
        &format!("export {marker} && {exec}"),
        workspace_target,
        opts.silent,
        // Keep slots out of a neighbour's tab group. Only tabs belong there.
        (!is_tab).then(|| ("group", "barred".into())),
    )?;
    // Read each new process at most once during this bounded launch wait.
    let mut tagged = HashMap::new();
    let timeout = slot
        .launch_timeout_ms
        .map_or(WINDOW_APPEAR_TIMEOUT, Duration::from_millis);
    let deadline = Instant::now() + timeout;
    let mut first_log = true;
    let label = workspace.label();

    loop {
        let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
        if let Some(new_client) = select_new_client(slot, workspace, &known, &clients, |pid| {
            pid > 0
                && *tagged.entry(pid).or_insert_with(|| {
                    std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|env| {
                        env.split(|b| *b == 0).any(|item| item == marker.as_bytes())
                    })
                })
        }) {
            hyprctl::assign_slot_tag(new_client, state.plan.tag(key));
            let addr = new_client.address.clone();
            // Launch rules do not reach windows opened by an app that was already running.
            if !is_tab
                && new_client.grouped.len() > 1
                && let Err(err) = hyprctl::move_window_out_of_group(&addr)
            {
                eprintln!(
                    "warning: failed to move window {addr} out of its neighbour's group: {err}"
                );
            }
            if !workspace.matches(&new_client.workspace) {
                if opts.verbose {
                    println!(
                        " window {} ({}) spawned on workspace '{}', moving to {}",
                        addr, new_client.class, new_client.workspace.name, label
                    );
                }
                hyprctl::move_window_to_workspace(
                    &addr,
                    &workspace_target.hypr_rule_spec(),
                    state.focus,
                )
                .with_context(|| {
                    format!(
                        "failed to move window {addr} to {}",
                        workspace_target.hypr_rule_spec()
                    )
                })?;
                if state.focus {
                    let _ = hyprctl::focus_window(&addr);
                }
            }
            return Ok(Some(addr));
        }

        if Instant::now() >= deadline {
            eprintln!(
                "warning: {label}: no matching window for '{}' after {timeout:?} (check match_class or raise launch_timeout_ms)",
                slot.command
            );
            return Ok(None);
        }

        if opts.verbose && first_log {
            println!(" waiting for new window on {}...", label);
            first_log = false;
        }
        thread::sleep(WINDOW_POLL_INTERVAL);
    }
}

pub(crate) fn run_commands(
    plan: &LaunchPlan,
    index: usize,
    opts: RunOptions,
    workspace: &WorkspaceContext,
) -> Result<()> {
    let entry = &plan.entries[index];
    let workspace_target = &plan.targets[index];
    let cmds = &entry.commands;
    if cmds.is_empty() {
        println!("no commands to run");
        return Ok(());
    }

    for (idx, cmd) in cmds.iter().enumerate() {
        print!("[Command {}/{}] ", idx + 1, cmds.len());
        let key = (index, idx as u32, 0);
        if let Some(reused) = plan.reusable(key)? {
            let addr = &reused.address;
            println!(" reuse: {cmd} -> {} ({addr})", reused.class);
            hyprctl::assign_slot_tag(&reused, plan.tag(key));
            if !workspace.matches(&reused.workspace) {
                hyprctl::move_window_to_workspace(
                    addr,
                    &workspace_target.hypr_rule_spec(),
                    !opts.silent,
                )
                .with_context(|| format!("failed to move reused window {addr}"))?;
            }
            if !opts.silent {
                let _ = hyprctl::focus_window(addr);
            }
            continue;
        }

        if !opts.silent {
            ensure_workspace_focus(workspace_target, opts.verbose)?;
        }

        if opts.verbose {
            println!(" exec[{idx}]: {cmd}");
        } else {
            println!(" exec: {cmd}");
        }
        let exec = build_exec_command(cmd, entry.cwd.as_deref(), [&entry.env])
            .with_context(|| format!("invalid exec configuration for command: {cmd}"))?;
        // This does not wait for the window, so let a launch rule tag it.
        exec_on_target(
            &exec,
            workspace_target,
            opts.silent,
            Some(("tag", format!("+{}", plan.tag(key)))),
        )
        .with_context(|| format!("failed to exec command: {cmd}"))?;
        if idx + 1 < cmds.len() {
            println!(
                " waiting {} before next command...",
                format_delay(SLOT_LAUNCH_DELAY)
            );
            thread::sleep(SLOT_LAUNCH_DELAY);
        }
    }
    Ok(())
}

struct LayoutRunState<'a> {
    plan: &'a LaunchPlan,
    index: usize,
    entry: &'a EffectiveWorkspace,
    opts: RunOptions,
    focus: bool,
    workspace: &'a WorkspaceContext,
    workspace_target: &'a WorkspaceTarget,
    launched: usize,
    total_slots: usize,
    // Visited slots and their windows. `None` marks a window that never appeared.
    launched_slots: HashMap<u32, Option<String>>,
    missing: Vec<String>,
}

/// Launch every slot and describe the windows that did not appear in time.
pub(crate) fn run_layout(
    node: &LayoutNode,
    plan: &LaunchPlan,
    index: usize,
    opts: RunOptions,
    workspace: &WorkspaceContext,
) -> Result<Vec<String>> {
    let mut state = LayoutRunState {
        plan,
        index,
        entry: &plan.entries[index],
        opts,
        focus: !opts.silent || node.needs_focus(),
        workspace,
        workspace_target: &plan.targets[index],
        launched: 0,
        total_slots: count_slots(node),
        launched_slots: HashMap::new(),
        missing: Vec::new(),
    };

    let mut pending_ratio = None;
    let (tiles, floats) = node.partition_windows();
    for root in tiles.iter().chain(&floats) {
        run_layout_inner(root, &mut state, &mut pending_ratio)?;
    }
    Ok(state.missing)
}

fn run_layout_inner(
    node: &LayoutNode,
    state: &mut LayoutRunState<'_>,
    pending_ratio: &mut Option<f32>,
) -> Result<Option<String>> {
    match node {
        LayoutNode::Leaf(slot) => {
            if let Some(addr) = state.launched_slots.get(&slot.slot_id) {
                return Ok(addr.clone());
            }
            if state.focus {
                ensure_workspace_focus(state.workspace_target, state.opts.verbose)?;
            }

            print!("[Slot {}/{}] ", state.launched + 1, state.total_slots);
            let anchor = acquire_slot_window(slot, state, pending_ratio)?;
            state.launched_slots.insert(slot.slot_id, anchor.clone());
            let Some(anchor) = anchor else {
                let mut label = format!("slot #{}: {}", slot.slot_id, slot.command);
                if !slot.group.is_empty() {
                    label.push_str(&format!(
                        " ({} grouped tab(s) not launched)",
                        slot.group.len()
                    ));
                }
                state.missing.push(label);
                return Ok(None);
            };
            if !slot.group.is_empty() {
                attach_group_tabs(slot, &anchor, state)?;
            }
            // Build native groups before floating their shared frame.
            if slot.placement.mode == WindowMode::Floating {
                hyprctl::apply_placement(&anchor, slot.placement)?;
            }

            let remaining = state.total_slots.saturating_sub(state.launched);
            if remaining > 0 {
                let launch_delay = slot_launch_delay(slot);
                println!(
                    " waiting {} ({}) before next slot... (remaining: {})",
                    format_delay(launch_delay),
                    if slot.wait_after_ms.is_some() {
                        "custom wait_after_ms"
                    } else {
                        "default"
                    },
                    remaining
                );
                thread::sleep(launch_delay);
            }
            Ok(Some(anchor))
        }
        LayoutNode::Split(split) => {
            let hypr_ratio = to_hypr_split_ratio(split.ratio);
            if state.opts.verbose {
                let dir = match split.direction {
                    crate::config::SplitDirection::Horizontal => "horizontal",
                    crate::config::SplitDirection::Vertical => "vertical",
                };
                println!(
                    " split {dir} ratio {:.2} (hyprctl {:.3})",
                    split.ratio, hypr_ratio
                );
            }
            let (left_anchor, left_was_split) = match &*split.left {
                LayoutNode::Split(_) => {
                    let anchor = run_left_anchor(&split.left, state, pending_ratio)?;
                    (anchor, true)
                }
                _ => {
                    let anchor = run_layout_inner(&split.left, state, pending_ratio)?;
                    (anchor, false)
                }
            };
            let Some(left_anchor) = left_anchor else {
                // Nothing to split, so the right side takes this node's whole area.
                return run_layout_inner(&split.right, state, pending_ratio);
            };
            focus_window(
                left_anchor.clone(),
                state.workspace,
                state.opts.verbose,
                state.workspace_target,
            )?;
            if state.opts.verbose {
                println!(
                    " preselecting split direction: {}",
                    hyprctl::format_layout_preselect(split.direction)
                );
            }
            if let Err(err) = hyprctl::layout_preselect(split.direction) {
                eprintln!(" split preselect skipped: {err}");
            }
            let mut right_pending = Some(hypr_ratio);
            run_layout_inner(&split.right, state, &mut right_pending)?;

            if left_was_split {
                focus_window(
                    left_anchor.clone(),
                    state.workspace,
                    state.opts.verbose,
                    state.workspace_target,
                )?;
                run_layout_inner(&split.left, state, pending_ratio)?;
            }
            Ok(Some(left_anchor))
        }
    }
}

fn acquire_slot_window(
    slot: &WindowSlot,
    state: &mut LayoutRunState<'_>,
    pending_ratio: &mut Option<f32>,
) -> Result<Option<String>> {
    let key = (state.index, slot.slot_id, 0);
    if let Some(reused) = state.plan.reusable(key)? {
        let addr = reused.address.clone();
        println!(
            " slot #{} reuse: {} -> {} ({addr})",
            slot.slot_id, slot.command, reused.class
        );
        hyprctl::assign_slot_tag(&reused, state.plan.tag(key));
        state.launched += 1;

        if !state.workspace.matches(&reused.workspace) {
            hyprctl::move_window_to_workspace(
                &addr,
                &state.workspace_target.hypr_rule_spec(),
                state.focus,
            )
            .with_context(|| {
                format!(
                    "failed to move reused window {addr} for slot #{}",
                    slot.slot_id
                )
            })?;
        }
        if state.focus {
            focus_window(
                addr.clone(),
                state.workspace,
                state.opts.verbose,
                state.workspace_target,
            )?;
        }
        if slot.placement.mode == WindowMode::Tiled {
            hyprctl::apply_placement(&addr, slot.placement)?;
        }
        if let Some(ratio) = pending_ratio.take() {
            apply_split_ratio(ratio, state.opts.verbose);
        }
        return Ok(Some(addr));
    }

    println!(" slot #{} exec: {}", slot.slot_id, slot.command);

    let cwd = slot.cwd.as_deref().or(state.entry.cwd.as_deref());
    let exec = build_exec_command(&slot.command, cwd, [&state.entry.env, &slot.env])
        .with_context(|| format!("invalid exec configuration for slot #{}", slot.slot_id))?;
    let addr = launch_slot(&exec, slot, key, state)
        .with_context(|| format!("failed to launch slot #{}", slot.slot_id))?;
    state.launched += 1;
    let Some(addr) = addr else {
        return Ok(None);
    };

    if slot.placement.mode == WindowMode::Tiled {
        hyprctl::apply_placement(&addr, slot.placement)?;
    }
    if let Some(ratio) = pending_ratio.take() {
        let _ = focus_window(
            addr.clone(),
            state.workspace,
            state.opts.verbose,
            state.workspace_target,
        );
        apply_split_ratio(ratio, state.opts.verbose);
    }

    Ok(Some(addr))
}

fn attach_group_tabs(
    slot: &WindowSlot,
    anchor_addr: &str,
    state: &mut LayoutRunState<'_>,
) -> Result<()> {
    focus_window(
        anchor_addr.to_string(),
        state.workspace,
        state.opts.verbose,
        state.workspace_target,
    )?;

    let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
    let already_grouped = clients
        .iter()
        .find(|c| c.address == anchor_addr)
        .map(|c| !c.grouped.is_empty())
        .unwrap_or(false);
    if !already_grouped {
        if state.opts.verbose {
            println!(
                " wrapping slot #{} anchor {anchor_addr} in a tab group",
                slot.slot_id
            );
        }
        hyprctl::toggle_group()
            .with_context(|| format!("failed to toggle group on slot #{}", slot.slot_id))?;
    }

    for (tab_idx, tab_cmd) in slot.group.iter().enumerate() {
        print!("[Group tab {}/{}] ", tab_idx + 1, slot.group.len());
        let mut tab_slot = transient_slot(tab_cmd);
        tab_slot.launch_timeout_ms = slot.launch_timeout_ms;
        let key = (state.index, slot.slot_id, tab_idx + 1);
        if let Some(reused) = state.plan.reusable(key)? {
            let tab_addr = &reused.address;
            println!(
                " slot #{} group[{}] reuse: {} -> {} ({tab_addr})",
                slot.slot_id, tab_idx, tab_cmd, reused.class
            );
            hyprctl::assign_slot_tag(&reused, state.plan.tag(key));
            if !state.workspace.matches(&reused.workspace) {
                hyprctl::move_window_to_workspace(
                    tab_addr,
                    &state.workspace_target.hypr_rule_spec(),
                    true,
                )
                .with_context(|| {
                    format!(
                        "failed to move reused group window {tab_addr} for slot #{}",
                        slot.slot_id
                    )
                })?;
            }
            ensure_tab_grouped(
                tab_addr,
                anchor_addr,
                state.workspace,
                state.workspace_target,
                state.opts.verbose,
            )?;
            continue;
        }

        focus_window(
            anchor_addr.to_string(),
            state.workspace,
            state.opts.verbose,
            state.workspace_target,
        )?;

        println!(
            " slot #{} group[{}] exec: {}",
            slot.slot_id, tab_idx, tab_cmd
        );
        let cwd = slot.cwd.as_deref().or(state.entry.cwd.as_deref());
        let exec =
            build_exec_command(tab_cmd, cwd, [&state.entry.env, &slot.env]).with_context(|| {
                format!(
                    "invalid exec configuration for slot #{} group[{tab_idx}]",
                    slot.slot_id
                )
            })?;
        let tab_addr = launch_slot(&exec, &tab_slot, key, state)
            .with_context(|| format!("failed to launch slot #{} group[{tab_idx}]", slot.slot_id))?;
        let Some(tab_addr) = tab_addr else {
            state.missing.push(format!(
                "slot #{} group tab {}: {tab_cmd}",
                slot.slot_id,
                tab_idx + 1
            ));
            continue;
        };

        ensure_tab_grouped(
            &tab_addr,
            anchor_addr,
            state.workspace,
            state.workspace_target,
            state.opts.verbose,
        )?;
    }

    Ok(())
}

fn ensure_tab_grouped(
    tab_addr: &str,
    anchor_addr: &str,
    workspace: &WorkspaceContext,
    workspace_target: &WorkspaceTarget,
    verbose: bool,
) -> Result<()> {
    let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
    let Some(anchor_client) = clients.iter().find(|c| c.address == anchor_addr) else {
        return Ok(());
    };
    if anchor_client.grouped.iter().any(|addr| addr == tab_addr) {
        return Ok(());
    }
    let Some(tab_client) = clients.iter().find(|c| c.address == tab_addr) else {
        return Ok(());
    };
    let dir = relative_direction_toward(tab_client, anchor_client);
    if verbose {
        println!(
            " moving tab window {tab_addr} into anchor {anchor_addr} group (direction: {dir})"
        );
    }
    focus_window(tab_addr.to_string(), workspace, verbose, workspace_target)?;
    if let Err(err) = hyprctl::move_window_into_group(dir) {
        eprintln!("warning: failed to move window {tab_addr} into group ({dir}): {err}");
    }
    Ok(())
}

fn slot_launch_delay(slot: &WindowSlot) -> Duration {
    slot.wait_after_ms
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_SETTLE_DELAY)
}

fn format_delay(delay: Duration) -> String {
    if delay.as_secs() > 0 {
        format!("{:.2}s", delay.as_secs_f32())
    } else {
        format!("{}ms", delay.as_millis())
    }
}

fn to_hypr_split_ratio(user_ratio: f32) -> f32 {
    let safe = user_ratio.max(0.01);
    let converted = 2.0 * safe / (safe + 1.0);
    converted.clamp(HYPR_SPLIT_MIN, HYPR_SPLIT_MAX)
}

fn apply_split_ratio(hypr_ratio: f32, verbose: bool) {
    if verbose {
        println!(
            " applying split ratio: {}",
            hyprctl::format_layout_splitratio_exact(hypr_ratio)
        );
    }
    if let Err(err) = hyprctl::layout_splitratio_exact(hypr_ratio) {
        eprintln!(" split ratio change skipped (splitratio {hypr_ratio:.3} exact): {err}");
    }
}

fn count_slots(node: &LayoutNode) -> usize {
    match node {
        LayoutNode::Leaf(_) => 1,
        LayoutNode::Split(split) => count_slots(&split.left) + count_slots(&split.right),
    }
}

fn focus_window(
    addr: String,
    workspace: &WorkspaceContext,
    verbose: bool,
    workspace_target: &WorkspaceTarget,
) -> Result<()> {
    if verbose {
        println!(" focusing window at address {addr}");
    }
    hyprctl::focus_window(&addr)
        .with_context(|| format!("failed to focus window at address {addr}"))?;
    // keep workspace focus stable even if focuswindow was ignored
    ensure_workspace_focus(workspace_target, verbose)?;
    let active = hyprctl::active_client()
        .context("failed to get active window after focusing")?
        .filter(|c| workspace.matches(&c.workspace))
        .map(|c| c.address);
    if active != Some(addr.clone()) && verbose {
        println!(" focus verification skipped/failed (expected {addr:?}, got {active:?})");
    }
    Ok(())
}

// Launch the leftmost window of a subtree, moving right past any that never appear.
fn run_left_anchor(
    node: &LayoutNode,
    state: &mut LayoutRunState<'_>,
    pending_ratio: &mut Option<f32>,
) -> Result<Option<String>> {
    match node {
        LayoutNode::Leaf(_) => run_layout_inner(node, state, pending_ratio),
        LayoutNode::Split(split) => match run_left_anchor(&split.left, state, pending_ratio)? {
            Some(anchor) => Ok(Some(anchor)),
            None => run_left_anchor(&split.right, state, pending_ratio),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SplitDirection;
    use std::time::Duration;

    fn sample_slot(slot_id: u32, command: &str) -> WindowSlot {
        WindowSlot {
            placement: Default::default(),
            slot_id,
            command: command.into(),
            cwd: None,
            env: Default::default(),
            wait_after_ms: None,
            launch_timeout_ms: None,
            group: Vec::new(),
            match_class: None,
        }
    }

    fn sample_client(address: &str, class: &str, initial_class: &str) -> Client {
        Client {
            address: address.into(),
            class: class.into(),
            initial_class: initial_class.into(),
            ..Default::default()
        }
    }

    #[test]
    fn hypr_split_ratio_clamps_bounds() {
        assert!((to_hypr_split_ratio(1.0) - 1.0).abs() < 1e-6);
        assert_eq!(to_hypr_split_ratio(0.0), HYPR_SPLIT_MIN);
        assert_eq!(to_hypr_split_ratio(100.0), HYPR_SPLIT_MAX);
    }

    #[test]
    fn count_slots_calculates_total() {
        let layout = LayoutNode::Split(crate::config::SplitNode {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            left: Box::new(LayoutNode::Leaf(sample_slot(1, "a"))),
            right: Box::new(LayoutNode::Split(crate::config::SplitNode {
                direction: SplitDirection::Vertical,
                ratio: 0.5,
                left: Box::new(LayoutNode::Leaf(sample_slot(2, "b"))),
                right: Box::new(LayoutNode::Leaf(sample_slot(3, "c"))),
            })),
        });
        assert_eq!(count_slots(&layout), 3);
    }

    #[test]
    fn slot_launch_delay_prefers_override() {
        let mut slot = sample_slot(1, "cmd");
        assert_eq!(slot_launch_delay(&slot), DEFAULT_SETTLE_DELAY);

        slot.wait_after_ms = Some(2_500);
        assert_eq!(slot_launch_delay(&slot), Duration::from_millis(2_500));
    }

    #[test]
    fn format_delay_outputs_human_friendly_units() {
        assert_eq!(format_delay(Duration::from_millis(150)), "150ms");
        assert_eq!(format_delay(Duration::from_millis(1_500)), "1.50s");
        assert_eq!(format_delay(Duration::from_millis(999)), "999ms");
        assert_eq!(format_delay(Duration::from_millis(1_000)), "1.00s");
        assert_eq!(format_delay(Duration::from_millis(1_001)), "1.00s");
    }

    #[test]
    fn find_reusable_client_matches_explicit_match_class_and_skips_claimed() {
        let clients = vec![
            sample_client("0x1", "kitty", "kitty"),
            sample_client("0x2", "kitty", "kitty"),
            sample_client("0x3", "org.gnome.Nautilus", "nautilus"),
        ];
        let mut slot = sample_slot(1, "kitty");
        slot.match_class = Some("KITTY".into());

        let mut claimed = HashSet::new();
        let first = find_reusable_client(&slot, &clients, &claimed).expect("should match 0x1");
        assert_eq!(first.address, "0x1");

        claimed.insert("0x1".into());
        let second = find_reusable_client(&slot, &clients, &claimed).expect("should match 0x2");
        assert_eq!(second.address, "0x2");

        claimed.insert("0x2".into());
        assert!(find_reusable_client(&slot, &clients, &claimed).is_none());

        let mut init_slot = sample_slot(2, "nautilus");
        init_slot.match_class = Some("nautilus".into());
        let matched = find_reusable_client(&init_slot, &clients, &HashSet::new())
            .expect("should match initial_class");
        assert_eq!(matched.address, "0x3");
    }

    #[test]
    fn find_reusable_client_excludes_generic_terminals_without_match_class() {
        let clients = vec![
            sample_client("0x1", "foot", "foot"),
            sample_client("0x2", "Alacritty", "Alacritty"),
            sample_client("0x3", "kitty", "kitty"),
            sample_client("0x4", "com.mitchellh.ghostty", "com.mitchellh.ghostty"),
            sample_client("0x5", "wezterm", "wezterm"),
        ];
        let claimed = HashSet::new();

        for cmd in [
            "foot",
            "alacritty",
            "kitty -e htop",
            "ghostty",
            "com.mitchellh.ghostty",
            "wezterm start",
            "xdg-terminal-exec",
            "omarchy-launch-terminal",
            "uwsm-app -- xdg-terminal-exec",
            "env TERM=xterm uwsm-app -- kitty",
        ] {
            let slot = sample_slot(1, cmd);
            assert!(
                find_reusable_client(&slot, &clients, &claimed).is_none(),
                "generic terminal command {cmd:?} must not auto-reuse without match_class"
            );
        }
    }

    #[test]
    fn find_reusable_client_matches_webapp_url_and_executable_basename() {
        let clients = vec![
            sample_client(
                "0xa",
                "chrome-github.com__org_repo-Default",
                "chrome-github.com__org_repo-Default",
            ),
            sample_client("0xb", "Code", "code"),
            sample_client("0xc", "firefox", "firefox"),
        ];
        let claimed = HashSet::new();

        let webapp_slot = sample_slot(1, r#"omarchy-launch-webapp "https://github.com/org/repo""#);
        assert_eq!(
            find_reusable_client(&webapp_slot, &clients, &claimed)
                .expect("should match webapp")
                .address,
            "0xa"
        );

        let code_slot = sample_slot(2, r#"env FOO=1 uwsm-app -- /usr/bin/code-bin -n ~/ws"#);
        assert_eq!(
            find_reusable_client(&code_slot, &clients, &claimed)
                .expect("should strip -bin and match code")
                .address,
            "0xb"
        );

        let ff_slot = sample_slot(3, "firefox --new-window https://example.com");
        assert_eq!(
            find_reusable_client(&ff_slot, &clients, &claimed)
                .expect("should match firefox")
                .address,
            "0xc"
        );
    }

    #[test]
    fn relative_direction_toward_computes_cardinal_direction() {
        let anchor = Client {
            at: [0, 0],
            size: [1000, 1000],
            ..Default::default()
        };
        let right_of_anchor = Client {
            at: [1000, 0],
            size: [1000, 1000],
            ..Default::default()
        };
        let below_anchor = Client {
            at: [0, 1000],
            size: [1000, 1000],
            ..Default::default()
        };
        assert_eq!(relative_direction_toward(&right_of_anchor, &anchor), "l");
        assert_eq!(relative_direction_toward(&anchor, &right_of_anchor), "r");
        assert_eq!(relative_direction_toward(&below_anchor, &anchor), "u");
        assert_eq!(relative_direction_toward(&anchor, &below_anchor), "d");
    }

    fn plan(slot: WindowSlot, clients: &[Client]) -> LaunchPlan {
        let entry = EffectiveWorkspace {
            id: "dev".into(),
            name: "Dev".into(),
            workspace: Some("2".into()),
            monitor: None,
            commands: vec![],
            cwd: None,
            env: HashMap::new(),
            layout: Some(LayoutNode::Leaf(slot)),
        };
        let target = WorkspaceTarget::from_raw("2");
        LaunchPlan::build(vec![entry], vec![target], clients.to_vec(), true).unwrap()
    }

    #[test]
    fn plan_matches_slots_and_grouped_tabs_by_class() {
        let mut slot = sample_slot(1, "code -n ~/ws");
        slot.group = vec!["firefox".into()];
        let clients = [
            sample_client("0x1", "Code", "code"),
            sample_client("0x2", "firefox", "firefox"),
            sample_client("0x3", "kitty", "kitty"),
        ];
        let plan = plan(slot, &clients);
        assert_eq!(plan.matched((0, 1, 0)).unwrap().address, "0x1");
        assert_eq!(plan.matched((0, 1, 1)).unwrap().address, "0x2");
    }

    #[test]
    fn plan_prefers_tagged_windows_then_unowned_ones() {
        let slot = sample_slot(1, "firefox");
        let tag = plan(slot.clone(), &[]).tag((0, 1, 0)).to_string();
        // Windows stay tagged across upgrades, so this value must never change.
        assert_eq!(tag, "hyprsets:844d23421635dbce");
        let matched = |clients: &[Client]| {
            let plan = plan(slot.clone(), clients);
            plan.matched((0, 1, 0)).map(|c| c.address.clone())
        };
        let mut clients = vec![
            sample_client("other-slot", "firefox", ""),
            sample_client("unowned", "firefox", ""),
            sample_client("ours", "renamed", ""),
            sample_client("ours-here", "renamed", ""),
        ];
        clients[0].tags = vec!["hyprsets:ffff*".into()];
        clients[2].tags = vec![format!("{tag}*")];
        clients[3].tags = vec!["mine".into(), tag.clone()];
        clients[3].workspace.id = 2;
        for expected in ["ours-here", "ours", "unowned", "other-slot"] {
            assert_eq!(matched(&clients).as_deref(), Some(expected));
            clients.retain(|c| c.address != expected);
        }

        let mut edited = slot.clone();
        edited.cwd = Some("/tmp".into());
        assert_ne!(plan(edited, &[]).tag((0, 1, 0)), tag);
    }

    #[test]
    fn unrelated_windows_are_never_pulled_from_other_workspaces() {
        let slot = sample_slot(1, "code");
        let mut clients = vec![
            sample_client("old", "Code", ""),
            sample_client("foreign", "Code", ""),
            sample_client("other", "chat", ""),
            sample_client("ours", "Code", ""),
        ];
        let ws = WorkspaceTarget::from_raw("1").context();
        let known = HashSet::from(["old".into()]);
        clients[0].workspace.id = 1;
        clients[1].workspace.id = 3;
        clients[3].workspace.id = 4;
        clients[3].pid = 99;
        assert!(select_new_client(&slot, &ws, &known, &clients, |_| false).is_none());
        assert_eq!(
            select_new_client(&slot, &ws, &known, &clients, |pid| pid == 99)
                .unwrap()
                .address,
            "ours"
        );
    }

    #[test]
    fn single_instance_fallback_requires_unique_matching_class() {
        let ws = WorkspaceTarget::from_raw("1").context();
        let mut slot = sample_slot(1, "xdg-terminal-exec");
        let mut clients = vec![
            sample_client("a", "chat", ""),
            sample_client("b", "com.mitchellh.ghostty", ""),
        ];
        for c in &mut clients {
            c.workspace.id = 1;
        }
        let known = HashSet::new();
        assert_eq!(
            select_new_client(&slot, &ws, &known, &clients, |_| false)
                .unwrap()
                .address,
            "b"
        );
        clients.push(sample_client("c", "kitty", ""));
        clients[2].workspace.id = 1;
        assert!(select_new_client(&slot, &ws, &known, &clients, |_| false).is_none());
        slot.match_class = Some("KITTY".into());
        assert_eq!(
            select_new_client(&slot, &ws, &known, &clients, |_| true)
                .unwrap()
                .address,
            "c"
        );
    }
}
