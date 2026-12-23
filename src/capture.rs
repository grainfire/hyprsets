use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::{
    config::{
        AppConfig, LayoutNode, Placement, SplitDirection, SplitNode, WindowMode, WindowSlot,
        Workset, WorkspaceEntry,
    },
    hyprctl::{self, Client, Monitor, WorkspaceBasic},
    run::{WorkspaceContext, WorkspaceTarget, collect_ancestor_pids, shell_escape},
};

const GAP_TOLERANCE: i32 = 40;

pub(crate) const BROWSERS: &[&str] = &[
    "chromium",
    "google-chrome",
    "brave-browser",
    "microsoft-edge",
    "vivaldi-stable",
    "helium",
];

const TERMINALS: &[&str] = &[
    "foot",
    "org.codeberg.dnkl.foot",
    "alacritty",
    "kitty",
    "com.mitchellh.ghostty",
    "ghostty",
    "wezterm",
];

#[derive(Debug, Clone)]
pub struct CaptureOptions {
    pub id: String,
    pub name: Option<String>,
    pub desc: Option<String>,
    pub workspace: Option<String>,
    pub tab: Option<String>,
    pub force: bool,
    pub all_workspaces: bool,
    pub include_self: bool,
    pub dry_run: bool,
    pub verbose: bool,
}

#[derive(Debug, Clone)]
pub struct CaptureResult {
    pub workset: Workset,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedCommand {
    pub command: String,
    pub cwd: Option<PathBuf>,
    pub match_class: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapturedTile {
    floating: bool,
    monitor: i32,
    pub at: [i32; 2],
    pub size: [i32; 2],
    pub command: String,
    pub cwd: Option<PathBuf>,
    pub match_class: Option<String>,
    pub group: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct DesktopIndex {
    pub by_class: HashMap<String, String>,
    pub webapp_urls: HashMap<String, String>,
}

#[derive(Serialize)]
struct WorksetPreview<'a> {
    workset: &'a [Workset],
}

impl DesktopIndex {
    pub fn load() -> Self {
        let mut index = Self::default();
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));

        // Scan in reverse priority so higher-priority user dirs override system dirs.
        let dirs = [
            PathBuf::from("/usr/share/applications"),
            PathBuf::from("/var/lib/flatpak/exports/share/applications"),
            home.join(".local/share/flatpak/exports/share/applications"),
            home.join(".local/share/applications"),
        ];

        for dir in dirs {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut paths: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|ext| ext.to_str()) == Some("desktop"))
                .collect();
            paths.sort();

            for path in paths {
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Ok(content) = fs::read_to_string(&path) else {
                    continue;
                };
                index.insert_desktop_entry(stem, &content);
            }
        }

        index
    }

    pub fn insert_desktop_entry(&mut self, stem: &str, content: &str) {
        let mut in_main = false;
        let mut exec_line: Option<&str> = None;
        let mut wmclass: Option<&str> = None;

        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_main = line == "[Desktop Entry]";
                continue;
            }
            if !in_main {
                continue;
            }
            if exec_line.is_none()
                && let Some(val) = line.strip_prefix("Exec=")
            {
                exec_line = Some(val.trim());
            } else if let Some(val) = line.strip_prefix("StartupWMClass=") {
                wmclass = Some(val.trim());
            }
        }

        let Some(raw_exec) = exec_line else {
            return;
        };
        let cleaned = strip_desktop_field_codes(raw_exec);
        if cleaned.is_empty() {
            return;
        }

        self.by_class
            .insert(stem.to_ascii_lowercase(), cleaned.clone());
        if let Some(cls) = wmclass
            && !cls.is_empty()
        {
            self.by_class
                .insert(cls.to_ascii_lowercase(), cleaned.clone());
        }

        if cleaned.starts_with("omarchy-launch-webapp") {
            let tokens = split_shell_tokens(&cleaned);
            if let Some(url) = tokens.iter().skip(1).find(|t| !t.starts_with('-')) {
                self.webapp_urls
                    .insert(chromium_app_name(url), url.to_string());
            }
        }
    }
}

pub fn current_workspace_hint() -> Option<String> {
    resolve_capture_target(None)
        .ok()
        .map(|(target, _)| target.hypr_rule_spec())
}

pub fn capture_workset(opts: &CaptureOptions) -> Result<CaptureResult> {
    if opts.id.trim().is_empty() {
        bail!("workset id must not be empty");
    }

    let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
    let monitors = hyprctl::monitors().context("failed to list Hyprland monitors")?;

    let ancestors = if opts.include_self {
        HashSet::new()
    } else {
        collect_ancestor_pids().unwrap_or_default()
    };

    let desktop = DesktopIndex::load();

    capture_workset_from_snapshot(opts, &clients, &monitors, &ancestors, &desktop)
}

fn capture_workset_from_snapshot(
    opts: &CaptureOptions,
    clients: &[Client],
    monitors: &[Monitor],
    ancestors: &HashSet<i32>,
    desktop: &DesktopIndex,
) -> Result<CaptureResult> {
    if opts.id.trim().is_empty() {
        bail!("workset id must not be empty");
    }

    let monitor_by_id: HashMap<i32, &Monitor> = monitors.iter().map(|m| (m.id, m)).collect();
    let mut notes = Vec::new();

    let workset = if opts.all_workspaces {
        capture_all_workspaces(
            opts,
            clients,
            &monitor_by_id,
            ancestors,
            desktop,
            &mut notes,
        )?
    } else {
        capture_single_workspace(
            opts,
            clients,
            &monitor_by_id,
            ancestors,
            desktop,
            &mut notes,
        )?
    };

    Ok(CaptureResult { workset, notes })
}

pub fn run_capture(opts: &CaptureOptions, config_path: &Path) -> Result<()> {
    let result = capture_workset(opts)?;
    for note in &result.notes {
        eprintln!("{note}");
    }

    if opts.dry_run {
        let preview = WorksetPreview {
            workset: std::slice::from_ref(&result.workset),
        };
        let rendered =
            toml::to_string_pretty(&preview).context("failed to serialize captured workset")?;
        print!("{rendered}");
        return Ok(());
    }

    save_captured_workset(config_path, result.workset, opts)?;
    Ok(())
}

fn capture_single_workspace(
    opts: &CaptureOptions,
    clients: &[Client],
    monitor_by_id: &HashMap<i32, &Monitor>,
    ancestors: &HashSet<i32>,
    desktop: &DesktopIndex,
    notes: &mut Vec<String>,
) -> Result<Workset> {
    let (ws_target, ws_ctx) = resolve_capture_target(opts.workspace.as_deref())?;
    let ws_rule = ws_target.hypr_rule_spec();

    let matching: Vec<Client> = clients
        .iter()
        .filter(|c| ws_ctx.matches(&c.workspace))
        .filter(|c| filter_capturable_client(c, ancestors, opts.include_self, notes))
        .cloned()
        .collect();

    if matching.is_empty() {
        bail!("no capturable windows found on workspace {ws_rule}");
    }

    let primary_monitor_name = matching
        .first()
        .and_then(|c| monitor_by_id.get(&c.monitor))
        .map(|m| m.name.clone());

    let tiles = collapse_grouped_clients(&matching, |client| {
        resolve_client_command(client, desktop, opts.verbose, notes)
    });

    if tiles.is_empty() {
        bail!("no capturable windows could be resolved on workspace {ws_rule}");
    }

    let layout = captured_layout(tiles, monitor_by_id, notes);
    let commands = collect_layout_commands(&layout);

    Ok(Workset {
        id: opts.id.clone(),
        name: opts.name.clone().unwrap_or_else(|| opts.id.clone()),
        desc: opts
            .desc
            .clone()
            .unwrap_or_else(|| format!("Captured from workspace {ws_rule}")),
        workspace: Some(ws_rule),
        monitor: primary_monitor_name,
        commands,
        cwd: None,
        env: HashMap::new(),
        layout: Some(layout),
        workspaces: Vec::new(),
        reuse: false,
        silent: false,
    })
}

fn capture_all_workspaces(
    opts: &CaptureOptions,
    clients: &[Client],
    monitor_by_id: &HashMap<i32, &Monitor>,
    ancestors: &HashSet<i32>,
    desktop: &DesktopIndex,
    notes: &mut Vec<String>,
) -> Result<Workset> {
    // Group normal workspaces by (workspace.id, workspace.name).
    let mut grouped: BTreeMap<(i32, String), Vec<Client>> = BTreeMap::new();
    for client in clients {
        if !is_normal_workspace(&client.workspace) {
            continue;
        }
        if !filter_capturable_client(client, ancestors, opts.include_self, notes) {
            continue;
        }
        grouped
            .entry((client.workspace.id, client.workspace.name.clone()))
            .or_default()
            .push(client.clone());
    }

    let mut ordered_groups: Vec<(i32, WorkspaceBasic, Vec<Client>)> = grouped
        .into_iter()
        .map(|((ws_id, ws_name), ws_clients)| {
            let mon_id = ws_clients.first().map(|c| c.monitor).unwrap_or(i32::MAX);
            (
                mon_id,
                WorkspaceBasic {
                    id: ws_id,
                    name: ws_name,
                },
                ws_clients,
            )
        })
        .collect();

    ordered_groups.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.id.cmp(&b.1.id))
            .then_with(|| a.1.name.cmp(&b.1.name))
    });

    let mut entries = Vec::new();
    for (mon_id, ws_basic, ws_clients) in ordered_groups {
        let tiles = collapse_grouped_clients(&ws_clients, |client| {
            resolve_client_command(client, desktop, opts.verbose, notes)
        });
        if tiles.is_empty() {
            continue;
        }
        let layout = captured_layout(tiles, monitor_by_id, notes);
        let commands = collect_layout_commands(&layout);
        let ws_target = WorkspaceTarget::from_context(&WorkspaceContext::from_basic(ws_basic));
        let ws_rule = ws_target.hypr_rule_spec();
        let monitor = monitor_by_id.get(&mon_id).map(|m| m.name.clone());

        entries.push(WorkspaceEntry {
            workspace: Some(ws_rule),
            monitor,
            commands,
            cwd: None,
            env: HashMap::new(),
            layout: Some(layout),
        });
    }

    if entries.is_empty() {
        bail!("no capturable windows found on any normal workspace");
    }

    Ok(Workset {
        id: opts.id.clone(),
        name: opts.name.clone().unwrap_or_else(|| opts.id.clone()),
        desc: opts
            .desc
            .clone()
            .unwrap_or_else(|| format!("Captured from {} workspace(s)", entries.len())),
        workspace: None,
        monitor: None,
        commands: Vec::new(),
        cwd: None,
        env: HashMap::new(),
        layout: None,
        workspaces: entries,
        reuse: false,
        silent: false,
    })
}

fn save_captured_workset(
    config_path: &Path,
    workset: Workset,
    opts: &CaptureOptions,
) -> Result<()> {
    let mut cfg = AppConfig::load_or_init(config_path)
        .with_context(|| format!("failed to load config at {}", config_path.display()))?;

    cfg.warn_unknown_keys();

    if let Some(tab_id) = opts.tab.as_deref()
        && !cfg.tabs.iter().any(|t| t.id == tab_id)
    {
        bail!("tab not found: {tab_id}");
    }

    if let Some(existing) = cfg.worksets.iter_mut().find(|w| w.id == workset.id) {
        if !opts.force {
            bail!(
                "workset '{}' already exists (pass --force to overwrite)",
                workset.id
            );
        }
        *existing = workset;
    } else {
        cfg.worksets.push(workset);
    }

    if let Some(tab_id) = opts.tab.as_deref() {
        for tab in &mut cfg.tabs {
            if tab.id != tab_id {
                tab.worksets.retain(|id| id != &opts.id);
            } else if !tab.worksets.contains(&opts.id) {
                tab.worksets.push(opts.id.clone());
            }
        }
        cfg.version = cfg.version.max(2);
    }

    cfg.save(config_path)?;
    println!(
        "captured workset '{}' to {}",
        opts.id,
        config_path.display()
    );
    Ok(())
}

fn resolve_capture_target(
    workspace_arg: Option<&str>,
) -> Result<(WorkspaceTarget, WorkspaceContext)> {
    if let Some(raw) = workspace_arg {
        let target = WorkspaceTarget::from_raw(raw);
        let ctx = target.context();
        return Ok((target, ctx));
    }

    if let Some(active) = hyprctl::active_client().context("failed to query active window")? {
        let ctx = WorkspaceContext::from_basic(active.workspace);
        let target = WorkspaceTarget::from_context(&ctx);
        return Ok((target, ctx));
    }

    let monitor = hyprctl::active_monitor().context("failed to query active monitor")?;
    let special_active =
        monitor.special_workspace.id != 0 || !monitor.special_workspace.name.trim().is_empty();
    let ws_basic = if special_active {
        monitor.special_workspace
    } else {
        monitor.active_workspace
    };
    let ctx = WorkspaceContext::from_basic(ws_basic);
    let target = WorkspaceTarget::from_context(&ctx);
    Ok((target, ctx))
}

fn is_normal_workspace(ws: &WorkspaceBasic) -> bool {
    let name = ws.name.trim();
    (ws.id > 0 || !name.is_empty()) && name != "special" && !name.starts_with("special:")
}

fn filter_capturable_client(
    client: &Client,
    ancestors: &HashSet<i32>,
    include_self: bool,
    notes: &mut Vec<String>,
) -> bool {
    if client.class.trim().is_empty() {
        return false;
    }
    if !include_self && ancestors.contains(&client.pid) {
        notes.push(format!(
            "note: skipping self/parent window '{}' (pid {})",
            client.class, client.pid
        ));
        return false;
    }
    true
}

pub(crate) fn collapse_grouped_clients<F>(clients: &[Client], mut resolve: F) -> Vec<CapturedTile>
where
    F: FnMut(&Client) -> Option<ResolvedCommand>,
{
    let by_addr: HashMap<&str, &Client> = clients.iter().map(|c| (c.address.as_str(), c)).collect();
    let mut visited: HashSet<&str> = HashSet::new();
    let mut tiles = Vec::new();

    for client in clients {
        if visited.contains(client.address.as_str()) {
            continue;
        }

        // Collect unique group members present in this workspace, preserving Hyprland tab order.
        let mut group_members: Vec<&Client> = Vec::new();
        if !client.grouped.is_empty() {
            let mut seen_in_group: HashSet<&str> = HashSet::new();
            for addr in &client.grouped {
                if seen_in_group.insert(addr.as_str())
                    && let Some(&member) = by_addr.get(addr.as_str())
                {
                    group_members.push(member);
                }
            }
            if seen_in_group.insert(client.address.as_str()) {
                group_members.push(client);
            }
        }

        if group_members.len() > 1 {
            for member in &group_members {
                visited.insert(member.address.as_str());
            }

            let geom_source = group_members
                .iter()
                .copied()
                .find(|m| m.size[0] > 0 && m.size[1] > 0)
                .unwrap_or(group_members[0]);

            let mut resolved_members = Vec::new();
            for member in &group_members {
                if let Some(res) = resolve(member) {
                    resolved_members.push(res);
                }
            }

            if resolved_members.is_empty() {
                continue;
            }

            let primary = resolved_members.remove(0);
            let group_cmds: Vec<String> = resolved_members
                .into_iter()
                .map(|m| {
                    if let Some(dir) = &m.cwd
                        && m.cwd != primary.cwd
                    {
                        format!(
                            "cd {} && {}",
                            shell_escape(&dir.to_string_lossy()),
                            m.command
                        )
                    } else {
                        m.command
                    }
                })
                .collect();

            tiles.push(CapturedTile {
                floating: geom_source.floating,
                monitor: geom_source.monitor,
                at: geom_source.at,
                size: geom_source.size,
                command: primary.command,
                cwd: primary.cwd,
                match_class: primary.match_class,
                group: group_cmds,
            });
        } else {
            visited.insert(client.address.as_str());
            if let Some(res) = resolve(client) {
                tiles.push(CapturedTile {
                    floating: client.floating,
                    monitor: client.monitor,
                    at: client.at,
                    size: client.size,
                    command: res.command,
                    cwd: res.cwd,
                    match_class: res.match_class,
                    group: Vec::new(),
                });
            }
        }
    }

    tiles
}

fn captured_layout(
    tiles: Vec<CapturedTile>,
    monitors: &HashMap<i32, &Monitor>,
    notes: &mut Vec<String>,
) -> LayoutNode {
    let (floating, tiled): (Vec<_>, Vec<_>) = tiles.into_iter().partition(|t| t.floating);
    let mut next_id = 1;
    let mut roots = Vec::new();
    if !tiled.is_empty() {
        roots.push(infer_layout_tree(&tiled));
        next_id += tiled.len() as u32;
    }
    for tile in &floating {
        let pos = monitors
            .get(&tile.monitor)
            .and_then(|m| Some((tile.at[0].checked_sub(m.x)?, tile.at[1].checked_sub(m.y)?)));
        if pos.is_none() {
            notes.push(format!(
                "note: slot #{} has no usable monitor origin, using center",
                next_id
            ));
        }
        let placement = Placement {
            mode: WindowMode::Floating,
            width: (tile.size[0] > 0).then_some(tile.size[0]),
            height: (tile.size[1] > 0).then_some(tile.size[1]),
            x: pos.map(|p| p.0),
            y: pos.map(|p| p.1),
        };
        roots.push(captured_leaf(tile, &mut next_id, placement));
    }
    // Balanced editor containers keep overlapping floats out of split inference.
    fn combine(mut roots: Vec<LayoutNode>) -> LayoutNode {
        if roots.len() == 1 {
            return roots.pop().unwrap();
        }
        let right = roots.split_off(roots.len().div_ceil(2));
        LayoutNode::Split(SplitNode {
            direction: SplitDirection::Horizontal,
            ratio: 1.0,
            left: Box::new(combine(roots)),
            right: Box::new(combine(right)),
        })
    }
    combine(roots)
}

pub(crate) fn infer_layout_tree(tiles: &[CapturedTile]) -> LayoutNode {
    assert!(
        !tiles.is_empty(),
        "infer_layout_tree requires at least one tile"
    );
    let mut next_id = 1u32;
    infer_layout_inner(tiles, &mut next_id)
}

fn captured_leaf(tile: &CapturedTile, next_id: &mut u32, placement: Placement) -> LayoutNode {
    let slot_id = *next_id;
    *next_id += 1;
    LayoutNode::Leaf(WindowSlot {
        placement,
        slot_id,
        command: tile.command.clone(),
        cwd: tile.cwd.clone(),
        env: HashMap::new(),
        wait_after_ms: None,
        launch_timeout_ms: None,
        group: tile.group.clone(),
        match_class: tile.match_class.clone(),
    })
}

fn infer_layout_inner(tiles: &[CapturedTile], next_id: &mut u32) -> LayoutNode {
    if let [tile] = tiles {
        return captured_leaf(
            tile,
            next_id,
            Placement {
                mode: WindowMode::Tiled,
                ..Default::default()
            },
        );
    }

    // 1. Try vertical cuts (SplitDirection::Horizontal: left vs right).
    if let Some((left, right, ratio)) = find_guillotine_cut(tiles, true) {
        let left_node = infer_layout_inner(&left, next_id);
        let right_node = infer_layout_inner(&right, next_id);
        return LayoutNode::Split(SplitNode {
            direction: SplitDirection::Horizontal,
            ratio,
            left: Box::new(left_node),
            right: Box::new(right_node),
        });
    }

    // 2. Try horizontal cuts (SplitDirection::Vertical: top vs bottom).
    if let Some((top, bottom, ratio)) = find_guillotine_cut(tiles, false) {
        let top_node = infer_layout_inner(&top, next_id);
        let bottom_node = infer_layout_inner(&bottom, next_id);
        return LayoutNode::Split(SplitNode {
            direction: SplitDirection::Vertical,
            ratio,
            left: Box::new(top_node),
            right: Box::new(bottom_node),
        });
    }

    // 3. Fallback for irregular/overlapping tile geometry: deterministic midpoint split.
    let mut sorted = tiles.to_vec();
    sorted.sort_by_key(|t| (t.at[0], t.at[1]));
    let mid = sorted.len() / 2;
    let left_node = infer_layout_inner(&sorted[..mid], next_id);
    let right_node = infer_layout_inner(&sorted[mid..], next_id);
    LayoutNode::Split(SplitNode {
        direction: SplitDirection::Horizontal,
        ratio: 1.0,
        left: Box::new(left_node),
        right: Box::new(right_node),
    })
}

fn find_guillotine_cut(
    tiles: &[CapturedTile],
    vertical_cut: bool,
) -> Option<(Vec<CapturedTile>, Vec<CapturedTile>, f32)> {
    let axis = if vertical_cut { 0 } else { 1 };
    let mut candidates: Vec<i32> = tiles.iter().map(|t| t.at[axis] + t.size[axis]).collect();
    candidates.sort_unstable();
    candidates.dedup();

    for cut in candidates {
        let mut first_half = Vec::new();
        let mut second_half = Vec::new();
        let mut valid = true;

        for tile in tiles {
            let start = tile.at[axis];
            let end = tile.at[axis] + tile.size[axis];
            let fits_first = end <= cut + GAP_TOLERANCE;
            let fits_second = start >= cut - GAP_TOLERANCE;

            match (fits_first, fits_second) {
                (true, false) => first_half.push(tile.clone()),
                (false, true) => second_half.push(tile.clone()),
                (true, true) => {
                    if start + tile.size[axis] / 2 <= cut {
                        first_half.push(tile.clone());
                    } else {
                        second_half.push(tile.clone());
                    }
                }
                (false, false) => {
                    valid = false;
                    break;
                }
            }
        }

        if valid && !first_half.is_empty() && !second_half.is_empty() {
            let min_first = first_half.iter().map(|t| t.at[axis]).min().unwrap();
            let max_first = first_half
                .iter()
                .map(|t| t.at[axis] + t.size[axis])
                .max()
                .unwrap();
            let min_second = second_half.iter().map(|t| t.at[axis]).min().unwrap();
            let max_second = second_half
                .iter()
                .map(|t| t.at[axis] + t.size[axis])
                .max()
                .unwrap();

            let first_span = (max_first - min_first).max(1);
            let second_span = (max_second - min_second).max(1);
            let raw_ratio = (first_span as f32 / second_span as f32).clamp(0.1, 10.0);
            let ratio = (raw_ratio * 1000.0).round() / 1000.0;
            return Some((first_half, second_half, ratio));
        }
    }

    None
}

pub(crate) fn collect_layout_commands(node: &LayoutNode) -> Vec<String> {
    let mut cmds = Vec::new();
    collect_layout_commands_inner(node, &mut cmds);
    cmds
}

fn collect_layout_commands_inner(node: &LayoutNode, out: &mut Vec<String>) {
    match node {
        LayoutNode::Leaf(slot) => out.push(slot.command.clone()),
        LayoutNode::Split(split) => {
            collect_layout_commands_inner(&split.left, out);
            collect_layout_commands_inner(&split.right, out);
        }
    }
}

fn resolve_client_command(
    client: &Client,
    desktop: &DesktopIndex,
    verbose: bool,
    notes: &mut Vec<String>,
) -> Option<ResolvedCommand> {
    let cmdline = read_proc_cmdline(client.pid);
    let appimage = read_proc_environ_var(client.pid, "APPIMAGE");
    let lcls = client.class.to_ascii_lowercase();
    let is_plain_term = is_terminal_class(&lcls) && is_plain_terminal_cmdline(&cmdline);
    let terminal_cwd = if is_plain_term {
        resolve_terminal_cwd(client.pid)
    } else {
        None
    };
    let proc_cwd = if !is_plain_term {
        resolve_process_or_child_cwd(client.pid)
    } else {
        None
    };

    let res = resolve_client_command_with_proc(
        client,
        desktop,
        &cmdline,
        appimage.as_deref(),
        terminal_cwd,
        proc_cwd,
    );
    if res.is_none() && verbose {
        notes.push(format!(
            "note: could not resolve launch command for '{}' (pid {})",
            client.class, client.pid
        ));
    }
    res
}

pub(crate) fn resolve_client_command_with_proc(
    client: &Client,
    desktop: &DesktopIndex,
    cmdline: &[String],
    appimage: Option<&str>,
    terminal_cwd: Option<PathBuf>,
    proc_cwd: Option<PathBuf>,
) -> Option<ResolvedCommand> {
    let cls = client.class.as_str();
    let lcls = cls.to_ascii_lowercase();

    // 1. Chromium/Brave/Edge/Vivaldi webapp class
    if let Some((app, raw_profile)) = parse_webapp_class(cls) {
        let url = desktop
            .webapp_urls
            .get(app)
            .cloned()
            .unwrap_or_else(|| reconstruct_webapp_url(app));
        let command = if raw_profile == "Default" {
            format!("omarchy-launch-webapp {}", shell_escape(&url))
        } else {
            let profile = raw_profile.replace('_', " ");
            format!(
                "omarchy-launch-webapp {} --profile-directory={}",
                shell_escape(&url),
                shell_escape(&profile)
            )
        };
        return Some(ResolvedCommand {
            command,
            cwd: None,
            match_class: Some(client.class.clone()),
        });
    }

    // 2. Regular browsers
    if BROWSERS.contains(&lcls.as_str()) {
        return Some(ResolvedCommand {
            command: "omarchy-launch-browser".to_string(),
            cwd: None,
            match_class: Some(client.class.clone()),
        });
    }

    // 3. Plain terminals (without -e, --server, or --app-id*)
    if is_terminal_class(&lcls) && is_plain_terminal_cmdline(cmdline) {
        return Some(ResolvedCommand {
            command: "xdg-terminal-exec".to_string(),
            cwd: terminal_cwd,
            match_class: None,
        });
    }

    // 4. DesktopIndex lookup by lowercase class, then lowercase initial_class
    if let Some(exec) = desktop.by_class.get(&lcls).or_else(|| {
        let init = client.initial_class.to_ascii_lowercase();
        if init.is_empty() {
            None
        } else {
            desktop.by_class.get(&init)
        }
    }) {
        return Some(ResolvedCommand {
            command: exec.clone(),
            cwd: None,
            match_class: Some(client.class.clone()),
        });
    }

    // 5. Fallback /proc/<pid>/cmdline
    if cmdline.is_empty() {
        return None;
    }

    let mut args = cmdline.to_vec();
    if let Some(appimg) = appimage
        && !appimg.is_empty()
    {
        args[0] = appimg.to_string();
    } else if args[0].starts_with("/tmp/") {
        return None;
    }

    let match_class = if is_terminal_class(&lcls) {
        None
    } else {
        Some(client.class.clone())
    };

    Some(ResolvedCommand {
        command: join_shell_args(&args),
        cwd: proc_cwd,
        match_class,
    })
}

pub(crate) fn is_terminal_class(lcls: &str) -> bool {
    TERMINALS.contains(&lcls)
}

pub(crate) fn is_plain_terminal_cmdline(cmdline: &[String]) -> bool {
    !cmdline.is_empty()
        && !cmdline
            .iter()
            .any(|arg| arg == "-e" || arg == "--server" || arg.starts_with("--app-id"))
}

pub(crate) fn parse_webapp_class(class: &str) -> Option<(&str, &str)> {
    let rest = class
        .strip_prefix("chrome-")
        .or_else(|| class.strip_prefix("brave-"))
        .or_else(|| class.strip_prefix("msedge-"))
        .or_else(|| class.strip_prefix("vivaldi-"))?;

    let (app, profile) = rest.rsplit_once('-')?;
    if app.is_empty() {
        return None;
    }

    let valid_profile = profile == "Default"
        || profile == "Guest_Profile"
        || profile
            .strip_prefix("Profile_")
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));

    if valid_profile {
        Some((app, profile))
    } else {
        None
    }
}

fn reconstruct_webapp_url(app: &str) -> String {
    let (host, rest) = app.split_once('_').unwrap_or((app, ""));
    let path = rest.replace('_', "/");
    let path = if path.is_empty() {
        "/".to_string()
    } else {
        path
    };
    format!("https://{host}{path}")
}

pub(crate) fn chromium_app_name(url: &str) -> String {
    let Some(idx) = url.find("://") else {
        return url.to_string();
    };
    let scheme = &url[..idx];
    if scheme.is_empty() || !scheme.bytes().all(|b| b.is_ascii_lowercase()) {
        return url.to_string();
    }
    let after = &url[idx + 3..];
    let without_qf = after.split(['?', '#']).next().unwrap_or(after);
    let (host, path) = match without_qf.find('/') {
        Some(slash) => (&without_qf[..slash], &without_qf[slash..]),
        None => (without_qf, "/"),
    };
    let path = if path.is_empty() { "/" } else { path };
    format!("{host}_{path}").replace('/', "_")
}

pub(crate) fn strip_desktop_field_codes(exec: &str) -> String {
    let bytes = exec.as_bytes();
    let mut out = String::with_capacity(exec.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'%' {
                out.push('%');
                i += 2;
                continue;
            }
            if matches!(
                next,
                b'f' | b'F'
                    | b'u'
                    | b'U'
                    | b'd'
                    | b'D'
                    | b'n'
                    | b'N'
                    | b'i'
                    | b'c'
                    | b'k'
                    | b'v'
                    | b'm'
            ) {
                // Trim preceding spaces so removing a field code doesn't leave double spaces.
                while out.ends_with(' ') || out.ends_with('\t') {
                    out.pop();
                }
                i += 2;
                continue;
            }
        }
        let ch = exec[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out.trim().to_string()
}

fn split_shell_tokens(cmd: &str) -> Vec<String> {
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

pub(crate) fn join_shell_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_shell_arg(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_shell_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-'
                )
        })
    {
        arg.to_string()
    } else {
        shell_escape(arg)
    }
}

fn read_proc_cmdline(pid: i32) -> Vec<String> {
    if pid <= 0 {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return Vec::new();
    };
    bytes
        .split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect()
}

fn read_proc_environ_var(pid: i32, key: &str) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    let bytes = fs::read(format!("/proc/{pid}/environ")).ok()?;
    let prefix = format!("{key}=");
    for item in bytes.split(|&b| b == 0) {
        if let Some(rest) = item.strip_prefix(prefix.as_bytes()) {
            return Some(String::from_utf8_lossy(rest).into_owned());
        }
    }
    None
}

fn read_proc_cwd(pid: i32) -> Option<PathBuf> {
    if pid <= 0 {
        return None;
    }
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

fn read_proc_children(pid: i32) -> Vec<i32> {
    if pid <= 0 {
        return Vec::new();
    }
    let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    let mut children = Vec::new();
    for entry in tasks.flatten() {
        let children_path = entry.path().join("children");
        if let Ok(content) = fs::read_to_string(children_path) {
            for tok in content.split_whitespace() {
                if let Ok(child_pid) = tok.parse::<i32>() {
                    children.push(child_pid);
                }
            }
        }
    }
    children
}

fn resolve_terminal_cwd(pid: i32) -> Option<PathBuf> {
    for child in read_proc_children(pid).into_iter().rev() {
        if let Some(cwd) = read_proc_cwd(child)
            && cwd.is_dir()
        {
            return Some(cwd);
        }
    }

    if let Ok(output) = Command::new("omarchy-cmd-terminal-cwd")
        .arg(pid.to_string())
        .output()
        && output.status.success()
    {
        let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !raw.is_empty() {
            let path = PathBuf::from(raw);
            if path.is_dir() {
                return Some(path);
            }
        }
    }

    read_proc_cwd(pid).filter(|p| p.is_dir())
}

fn resolve_process_or_child_cwd(pid: i32) -> Option<PathBuf> {
    for child in read_proc_children(pid).into_iter().rev() {
        if let Some(cwd) = read_proc_cwd(child)
            && cwd.is_dir()
        {
            return Some(cwd);
        }
    }
    read_proc_cwd(pid).filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(at: [i32; 2], size: [i32; 2], cmd: &str) -> CapturedTile {
        CapturedTile {
            floating: false,
            monitor: 0,
            at,
            size,
            command: cmd.to_string(),
            cwd: None,
            match_class: None,
            group: Vec::new(),
        }
    }

    fn hypr_split_ratio(ratio: f32) -> f32 {
        (2.0 * ratio / (ratio + 1.0)).clamp(0.1, 1.9)
    }

    #[test]
    fn infer_layout_single_tile() {
        let tree = infer_layout_tree(&[tile([0, 0], [1920, 1080], "code")]);
        match tree {
            LayoutNode::Leaf(slot) => {
                assert_eq!(slot.slot_id, 1);
                assert_eq!(slot.command, "code");
            }
            _ => panic!("expected leaf"),
        }
    }

    #[test]
    fn infer_layout_two_column_60_40_split() {
        let tiles = vec![
            tile([0, 0], [1152, 1080], "left"),
            tile([1152, 0], [768, 1080], "right"),
        ];
        let tree = infer_layout_tree(&tiles);
        match tree {
            LayoutNode::Split(split) => {
                assert!(matches!(split.direction, SplitDirection::Horizontal));
                assert!((split.ratio - 1.5).abs() < 0.01, "ratio={}", split.ratio);
                let hypr_r = hypr_split_ratio(split.ratio);
                assert!((hypr_r - 1.2).abs() < 0.01, "hypr_ratio={hypr_r}");
                assert_eq!(
                    collect_layout_commands(&LayoutNode::Split(split)),
                    vec!["left", "right"]
                );
            }
            _ => panic!("expected horizontal split"),
        }
    }

    #[test]
    fn infer_layout_three_columns() {
        let tiles = vec![
            tile([0, 0], [640, 1080], "c1"),
            tile([640, 0], [640, 1080], "c2"),
            tile([1280, 0], [640, 1080], "c3"),
        ];
        let tree = infer_layout_tree(&tiles);
        assert_eq!(collect_layout_commands(&tree), vec!["c1", "c2", "c3"]);
        match tree {
            LayoutNode::Split(outer) => {
                assert!(matches!(outer.direction, SplitDirection::Horizontal));
                assert!((outer.ratio - 0.5).abs() < 0.01, "outer={}", outer.ratio);
                match *outer.right {
                    LayoutNode::Split(inner) => {
                        assert!(matches!(inner.direction, SplitDirection::Horizontal));
                        assert!((inner.ratio - 1.0).abs() < 0.01, "inner={}", inner.ratio);
                    }
                    _ => panic!("expected right child to be horizontal split"),
                }
            }
            _ => panic!("expected outer horizontal split"),
        }
    }

    #[test]
    fn infer_layout_vertical_split() {
        let tiles = vec![
            tile([0, 0], [1920, 540], "top"),
            tile([0, 540], [1920, 540], "bottom"),
        ];
        let tree = infer_layout_tree(&tiles);
        match tree {
            LayoutNode::Split(split) => {
                assert!(matches!(split.direction, SplitDirection::Vertical));
                assert!((split.ratio - 1.0).abs() < 0.01);
                assert_eq!(
                    collect_layout_commands(&LayoutNode::Split(split)),
                    vec!["top", "bottom"]
                );
            }
            _ => panic!("expected vertical split"),
        }
    }

    #[test]
    fn infer_layout_l_shape_left_col_right_stack() {
        let tiles = vec![
            tile([0, 0], [960, 1080], "left"),
            tile([960, 0], [960, 540], "top_right"),
            tile([960, 540], [960, 540], "bottom_right"),
        ];
        let tree = infer_layout_tree(&tiles);
        match tree {
            LayoutNode::Split(outer) => {
                assert!(matches!(outer.direction, SplitDirection::Horizontal));
                assert!(
                    matches!(*outer.left, LayoutNode::Leaf(ref s) if s.command == "left" && s.slot_id == 1)
                );
                match *outer.right {
                    LayoutNode::Split(inner) => {
                        assert!(matches!(inner.direction, SplitDirection::Vertical));
                        assert!(
                            matches!(*inner.left, LayoutNode::Leaf(ref s) if s.command == "top_right" && s.slot_id == 2)
                        );
                        assert!(
                            matches!(*inner.right, LayoutNode::Leaf(ref s) if s.command == "bottom_right" && s.slot_id == 3)
                        );
                    }
                    _ => panic!("expected right stack to be vertical split"),
                }
            }
            _ => panic!("expected outer horizontal split"),
        }
    }

    #[test]
    fn infer_layout_nested_left_stack_and_right_column() {
        let tiles = vec![
            tile([0, 0], [960, 540], "top_left"),
            tile([0, 540], [960, 540], "bottom_left"),
            tile([960, 0], [960, 1080], "right"),
        ];
        let tree = infer_layout_tree(&tiles);
        match tree {
            LayoutNode::Split(outer) => {
                assert!(matches!(outer.direction, SplitDirection::Horizontal));
                match *outer.left {
                    LayoutNode::Split(inner) => {
                        assert!(matches!(inner.direction, SplitDirection::Vertical));
                        assert!(
                            matches!(*inner.left, LayoutNode::Leaf(ref s) if s.command == "top_left" && s.slot_id == 1)
                        );
                        assert!(
                            matches!(*inner.right, LayoutNode::Leaf(ref s) if s.command == "bottom_left" && s.slot_id == 2)
                        );
                    }
                    _ => panic!("expected left stack to be vertical split"),
                }
                assert!(
                    matches!(*outer.right, LayoutNode::Leaf(ref s) if s.command == "right" && s.slot_id == 3)
                );
            }
            _ => panic!("expected outer horizontal split"),
        }
    }

    #[test]
    fn infer_layout_tolerates_hyprland_inner_gaps_24px_and_32px() {
        // 24px horizontal gap + 32px vertical gap on the right stack
        let tiles = vec![
            tile([16, 16], [1120, 1048], "left"),
            tile([1160, 16], [744, 508], "right_top"),
            tile([1160, 556], [744, 508], "right_bottom"),
        ];
        let tree = infer_layout_tree(&tiles);
        match tree {
            LayoutNode::Split(outer) => {
                assert!(matches!(outer.direction, SplitDirection::Horizontal));
                assert!(
                    (outer.ratio - (1120.0 / 744.0)).abs() < 0.02,
                    "ratio={}",
                    outer.ratio
                );
                match *outer.right {
                    LayoutNode::Split(inner) => {
                        assert!(matches!(inner.direction, SplitDirection::Vertical));
                        assert!((inner.ratio - 1.0).abs() < 0.02);
                    }
                    _ => panic!("expected vertical split on right"),
                }
            }
            _ => panic!("expected horizontal split"),
        }
    }

    #[test]
    fn infer_layout_overlapping_irregular_geometry_falls_back_without_panic() {
        let tiles = vec![
            tile([0, 0], [1000, 1000], "a"),
            tile([200, 200], [1000, 1000], "b"),
            tile([400, 400], [1000, 1000], "c"),
        ];
        let tree = infer_layout_tree(&tiles);
        assert_eq!(collect_layout_commands(&tree), vec!["a", "b", "c"]);
    }

    #[test]
    fn collapse_grouped_clients_preserves_geometry_and_tab_order() {
        let c1 = Client {
            address: "0x1".into(),
            class: "Code".into(),
            at: [10, 20],
            size: [900, 1000],
            grouped: vec!["0x2".into(), "0x1".into(), "0x3".into()],
            ..Default::default()
        };
        let c2 = Client {
            address: "0x2".into(),
            class: "firefox".into(),
            at: [10, 20],
            size: [900, 1000],
            grouped: vec!["0x2".into(), "0x1".into(), "0x3".into()],
            ..Default::default()
        };
        let c3 = Client {
            address: "0x3".into(),
            class: "kitty".into(),
            at: [0, 0],
            size: [0, 0],
            grouped: vec!["0x2".into(), "0x1".into(), "0x3".into()],
            ..Default::default()
        };

        let tiles = collapse_grouped_clients(&[c1, c2, c3], |c| {
            Some(ResolvedCommand {
                command: format!("run-{}", c.class.to_ascii_lowercase()),
                cwd: None,
                match_class: Some(c.class.clone()),
            })
        });

        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].at, [10, 20]);
        assert_eq!(tiles[0].size, [900, 1000]);
        assert_eq!(tiles[0].command, "run-firefox");
        assert_eq!(tiles[0].group, vec!["run-code", "run-kitty"]);
    }

    #[test]
    fn desktop_index_parses_exec_strips_field_codes_and_maps_wmclass() {
        let mut idx = DesktopIndex::default();
        idx.insert_desktop_entry(
            "code",
            r#"
[Desktop Entry]
Name=Visual Studio Code
Exec=/usr/bin/code --unity-launch %F %u %U
StartupWMClass=Code
[Desktop Action new-empty-window]
Exec=/usr/bin/code --new-window %F
"#,
        );
        idx.insert_desktop_entry(
            "slack-webapp",
            r#"
[Desktop Entry]
Name=Slack
Exec=omarchy-launch-webapp "https://app.slack.com/client"
"#,
        );

        assert_eq!(
            idx.by_class.get("code").map(String::as_str),
            Some("/usr/bin/code --unity-launch")
        );
        assert_eq!(
            idx.webapp_urls
                .get("app.slack.com__client")
                .map(String::as_str),
            Some("https://app.slack.com/client")
        );
    }

    #[test]
    fn strip_desktop_field_codes_preserves_non_codes() {
        assert_eq!(
            strip_desktop_field_codes("firefox %u --new-window %F"),
            "firefox --new-window"
        );
        assert_eq!(
            strip_desktop_field_codes("app --percent=100%% %f"),
            "app --percent=100%"
        );
    }

    #[test]
    fn resolve_webapp_browser_terminal_and_fallback_commands() {
        let mut desktop = DesktopIndex::default();
        desktop.insert_desktop_entry(
            "slack",
            "[Desktop Entry]\nExec=omarchy-launch-webapp https://app.slack.com/client\n",
        );
        desktop.insert_desktop_entry(
            "obsidian",
            "[Desktop Entry]\nExec=obsidian %U\nStartupWMClass=obsidian\n",
        );

        // 1. Webapp Default profile (with desktop URL match)
        let slack_client = Client {
            class: "chrome-app.slack.com__client-Default".into(),
            ..Default::default()
        };
        let res = resolve_client_command_with_proc(&slack_client, &desktop, &[], None, None, None)
            .unwrap();
        assert_eq!(
            res.command,
            "omarchy-launch-webapp 'https://app.slack.com/client'"
        );
        assert_eq!(
            res.match_class.as_deref(),
            Some("chrome-app.slack.com__client-Default")
        );

        // 1b. Webapp non-default profile (reconstructed URL)
        let brave_client = Client {
            class: "brave-mail.google.com__mail-Profile_2".into(),
            ..Default::default()
        };
        let res = resolve_client_command_with_proc(&brave_client, &desktop, &[], None, None, None)
            .unwrap();
        assert_eq!(
            res.command,
            "omarchy-launch-webapp 'https://mail.google.com/mail' --profile-directory='Profile 2'"
        );

        // 2. Regular browser
        let browser = Client {
            class: "chromium".into(),
            ..Default::default()
        };
        let res =
            resolve_client_command_with_proc(&browser, &desktop, &[], None, None, None).unwrap();
        assert_eq!(res.command, "omarchy-launch-browser");
        assert_eq!(res.match_class.as_deref(), Some("chromium"));

        // 3. Plain terminal vs -e terminal
        let plain_term = Client {
            class: "com.mitchellh.ghostty".into(),
            ..Default::default()
        };
        let res = resolve_client_command_with_proc(
            &plain_term,
            &desktop,
            &["ghostty".into()],
            None,
            Some(PathBuf::from("/home/user/proj")),
            None,
        )
        .unwrap();
        assert_eq!(res.command, "xdg-terminal-exec");
        assert_eq!(res.cwd, Some(PathBuf::from("/home/user/proj")));
        assert_eq!(res.match_class, None);

        let wrapped_term = Client {
            class: "foot".into(),
            ..Default::default()
        };
        let res = resolve_client_command_with_proc(
            &wrapped_term,
            &desktop,
            &[
                "foot".into(),
                "-e".into(),
                "nvim".into(),
                "my file.rs".into(),
            ],
            None,
            None,
            Some(PathBuf::from("/home/user/proj")),
        )
        .unwrap();
        assert_eq!(res.command, "foot -e nvim 'my file.rs'");
        assert_eq!(res.cwd, Some(PathBuf::from("/home/user/proj")));
        assert_eq!(res.match_class, None);

        // 4. DesktopIndex lookup
        let obs = Client {
            class: "obsidian".into(),
            ..Default::default()
        };
        let res = resolve_client_command_with_proc(&obs, &desktop, &[], None, None, None).unwrap();
        assert_eq!(res.command, "obsidian");
        assert_eq!(res.match_class.as_deref(), Some("obsidian"));
    }

    #[test]
    fn join_shell_args_quotes_special_arguments() {
        let args = vec![
            "my-app".to_string(),
            "--flag=1".to_string(),
            "hello world".to_string(),
            "O'Reilly".to_string(),
            "".to_string(),
        ];
        assert_eq!(
            join_shell_args(&args),
            "my-app --flag=1 'hello world' 'O'\"'\"'Reilly' ''"
        );
    }

    #[test]
    fn capture_workset_collects_notes_quietly_without_printing() {
        let mut desktop = DesktopIndex::default();
        desktop.insert_desktop_entry(
            "code",
            "[Desktop Entry]\nExec=/usr/bin/code\nStartupWMClass=Code\n",
        );

        desktop.insert_desktop_entry(
            "pavucontrol",
            "[Desktop Entry]\nExec=/usr/bin/pavucontrol\nStartupWMClass=pavucontrol\n",
        );
        let ws3 = WorkspaceBasic {
            id: 3,
            name: "3".into(),
        };
        let clients = vec![
            Client {
                address: "0x1".into(),
                workspace: ws3.clone(),
                class: "Code".into(),
                title: "VSCode".into(),
                pid: 1001,
                at: [0, 0],
                size: [960, 1080],
                monitor: 0,
                ..Default::default()
            },
            Client {
                address: "0x2".into(),
                workspace: ws3.clone(),
                class: "pavucontrol".into(),
                title: "Volume Control".into(),
                pid: 1002,
                floating: true,
                at: [100, 100],
                size: [500, 400],
                monitor: 0,
                ..Default::default()
            },
            Client {
                address: "0x3".into(),
                workspace: ws3.clone(),
                class: "foot".into(),
                title: "hyprsets".into(),
                pid: 1003,
                at: [960, 0],
                size: [960, 1080],
                monitor: 0,
                ..Default::default()
            },
            Client {
                address: "0x4".into(),
                workspace: ws3,
                class: "unknown-app".into(),
                title: "Unresolved".into(),
                pid: 0,
                at: [960, 0],
                size: [960, 1080],
                monitor: 0,
                ..Default::default()
            },
        ];
        let monitors = vec![Monitor {
            id: 0,
            name: "DP-1".into(),
            x: -1920,
            y: 60,
            ..Default::default()
        }];
        let mut ancestors = HashSet::new();
        ancestors.insert(1003);

        let opts = CaptureOptions {
            id: "ws-snap".into(),
            name: Some("Snapshot".into()),
            desc: None,
            workspace: Some("3".into()),
            tab: None,
            force: false,
            all_workspaces: false,
            include_self: false,
            dry_run: false,
            verbose: true,
        };

        let result =
            capture_workset_from_snapshot(&opts, &clients, &monitors, &ancestors, &desktop)
                .expect("snapshot capture should succeed");

        assert_eq!(result.workset.id, "ws-snap");
        assert_eq!(result.workset.name, "Snapshot");
        assert_eq!(result.workset.workspace.as_deref(), Some("3"));
        assert_eq!(result.workset.monitor.as_deref(), Some("DP-1"));
        assert_eq!(
            result.workset.commands,
            vec!["/usr/bin/code", "/usr/bin/pavucontrol"]
        );
        let (tiles, floats) = result.workset.layout.unwrap().partition_windows();
        assert!(matches!(tiles, Some(LayoutNode::Leaf(_))));
        let LayoutNode::Leaf(slot) = &floats[0] else {
            panic!()
        };
        assert_eq!(
            slot.placement,
            Placement {
                mode: WindowMode::Floating,
                width: Some(500),
                height: Some(400),
                x: Some(2020),
                y: Some(40)
            }
        );
        assert_eq!(result.notes.len(), 2);
        assert!(result.notes[0].contains("skipping self/parent window 'foot' (pid 1003)"));
        assert!(result.notes[1].contains("could not resolve launch command for 'unknown-app'"));
        let mut opts = opts;
        opts.all_workspaces = true;
        let only =
            capture_workset_from_snapshot(&opts, &clients[1..2], &monitors, &ancestors, &desktop)
                .unwrap();
        let root = only.workset.workspaces[0].layout.as_ref().unwrap();
        assert!(root.partition_windows().0.is_none());
        assert_eq!(root.partition_windows().1.len(), 1);
    }

    #[test]
    fn overlapping_float_preserves_tiled_splits_and_ids() {
        let mut tiles = vec![
            tile([0, 0], [800, 900], "left"),
            tile([800, 0], [400, 900], "right"),
        ];
        let expected = toml::to_string(&infer_layout_tree(&tiles)).unwrap();
        let mut overlay = tile([250, 30], [900, 700], "overlay");
        overlay.floating = true;
        tiles.insert(0, overlay);
        let root = captured_layout(tiles, &HashMap::new(), &mut Vec::new());
        let (tree, floats) = root.partition_windows();
        assert_eq!(toml::to_string(&tree.unwrap()).unwrap(), expected);
        assert!(
            matches!(&floats[0],LayoutNode::Leaf(slot) if slot.slot_id==3 && slot.placement.x.is_none())
        );
    }
}
