use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    thread,
    time::Instant,
};

use anyhow::{Context, Result, bail};

use crate::{
    config::{LayoutNode, Workset},
    hyprctl::{self, Client, Monitor, WorkspaceBasic},
};

use super::{
    WINDOW_APPEAR_TIMEOUT, WINDOW_POLL_INTERVAL, WORKSPACE_SWITCH_TIMEOUT, acquire_launch_lock,
    actions_layout::{collect_reusable_addresses, run_commands, run_layout},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CleanPolicy {
    #[default]
    Prompt,
    Clean,
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RunOptions {
    pub verbose: bool,
    pub clean_policy: CleanPolicy,
    pub reuse: bool,
    pub silent: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct EffectiveWorkspace {
    pub id: String,
    pub name: String,
    pub workspace: Option<String>,
    pub monitor: Option<String>,
    pub commands: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: HashMap<String, String>,
    pub layout: Option<LayoutNode>,
}

#[derive(Clone, Debug)]
struct OriginalFocus {
    monitor_name: Option<String>,
    workspace: WorkspaceTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceCleanAction {
    Proceed,
    Cancelled,
}

#[derive(Clone, Debug)]
struct CloseCandidate {
    address: String,
    class: String,
    title: String,
}

#[derive(Clone, Debug)]
pub(crate) struct WorkspaceContext {
    pub workspace: WorkspaceBasic,
    pub is_special: bool,
}

#[derive(Clone, Debug)]
struct ActiveWorkspaceState {
    context: WorkspaceContext,
    candidates: Vec<CloseCandidate>,
    initial_clients: usize,
}

#[derive(Clone, Debug)]
pub struct WorkspaceCleanupStatus {
    pub workspace_name: String,
    pub closable_windows: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct WorkspaceTarget {
    kind: WorkspaceTargetKind,
}

#[derive(Clone, Debug)]
pub(crate) enum WorkspaceTargetKind {
    Id(i32),
    Name(String),
    Special(Option<String>),
}

impl WorkspaceContext {
    pub(crate) fn from_basic(workspace: WorkspaceBasic) -> Self {
        let is_special = workspace.id <= 0 || workspace.name.starts_with("special");
        Self {
            workspace,
            is_special,
        }
    }

    pub(crate) fn matches(&self, other: &WorkspaceBasic) -> bool {
        other.id == self.workspace.id
            || (!self.workspace.name.is_empty() && other.name == self.workspace.name)
    }

    pub(crate) fn label(&self) -> String {
        let prefix = if self.is_special {
            "special workspace"
        } else {
            "workspace"
        };
        if self.workspace.name.is_empty() {
            format!("{prefix} {}", self.workspace.id)
        } else {
            format!(
                "{prefix} {} (id {})",
                self.workspace.name, self.workspace.id
            )
        }
    }
}

impl WorkspaceTarget {
    pub(crate) fn from_raw(raw: &str) -> Self {
        let trimmed = raw.trim();
        if let Some(name) = trimmed.strip_prefix("special:") {
            return Self {
                kind: WorkspaceTargetKind::Special(Some(name.to_string())),
            };
        }
        if trimmed.eq_ignore_ascii_case("special") {
            return Self {
                kind: WorkspaceTargetKind::Special(None),
            };
        }
        if let Some(name) = trimmed.strip_prefix("name:") {
            return Self {
                kind: WorkspaceTargetKind::Name(name.to_string()),
            };
        }
        if let Ok(id) = trimmed.parse::<i32>() {
            return Self {
                kind: WorkspaceTargetKind::Id(id),
            };
        }

        Self {
            kind: WorkspaceTargetKind::Name(trimmed.to_string()),
        }
    }

    pub(crate) fn from_context(ctx: &WorkspaceContext) -> Self {
        if ctx.is_special {
            let name = ctx
                .workspace
                .name
                .strip_prefix("special:")
                .map(str::to_string)
                .filter(|v| !v.is_empty());
            return Self {
                kind: WorkspaceTargetKind::Special(name),
            };
        }

        if ctx.workspace.id > 0 && ctx.workspace.id != i32::MAX {
            return Self {
                kind: WorkspaceTargetKind::Id(ctx.workspace.id),
            };
        }

        if !ctx.workspace.name.is_empty() {
            return Self {
                kind: WorkspaceTargetKind::Name(ctx.workspace.name.clone()),
            };
        }

        Self {
            kind: WorkspaceTargetKind::Id(ctx.workspace.id),
        }
    }

    fn label(&self) -> String {
        match &self.kind {
            WorkspaceTargetKind::Id(id) => format!("workspace {id}"),
            WorkspaceTargetKind::Name(name) => format!("workspace '{name}'"),
            WorkspaceTargetKind::Special(None) => "special workspace".into(),
            WorkspaceTargetKind::Special(Some(name)) => {
                format!("special workspace '{name}'")
            }
        }
    }

    pub(crate) fn kind(&self) -> &WorkspaceTargetKind {
        &self.kind
    }

    pub(crate) fn is_special(&self) -> bool {
        matches!(self.kind, WorkspaceTargetKind::Special(_))
    }

    pub(crate) fn hypr_rule_spec(&self) -> String {
        match &self.kind {
            WorkspaceTargetKind::Id(id) => id.to_string(),
            WorkspaceTargetKind::Name(name) => format!("name:{name}"),
            WorkspaceTargetKind::Special(None) => "special".to_string(),
            WorkspaceTargetKind::Special(Some(name)) => format!("special:{name}"),
        }
    }

    pub(crate) fn context(&self) -> WorkspaceContext {
        let basic = match &self.kind {
            WorkspaceTargetKind::Id(id) => WorkspaceBasic {
                id: *id,
                name: id.to_string(),
            },
            WorkspaceTargetKind::Name(name) => WorkspaceBasic {
                id: i32::MAX,
                name: name.clone(),
            },
            WorkspaceTargetKind::Special(None) => WorkspaceBasic {
                id: 0,
                name: "special".into(),
            },
            WorkspaceTargetKind::Special(Some(name)) => WorkspaceBasic {
                id: 0,
                name: format!("special:{name}"),
            },
        };
        WorkspaceContext::from_basic(basic)
    }

    fn matches(&self, ctx: &WorkspaceContext) -> bool {
        let target_ctx = self.context();
        ctx.matches(&target_ctx.workspace)
    }
}

pub(crate) fn resolve_monitor_name(spec: &str, monitors: &[Monitor]) -> Option<String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(m) = monitors
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(trimmed))
    {
        return Some(m.name.clone());
    }
    let needle = trimmed.to_ascii_lowercase();
    monitors
        .iter()
        .find(|m| m.description.to_ascii_lowercase().contains(&needle))
        .map(|m| m.name.clone())
}

pub(crate) fn effective_workspaces(ws: &Workset) -> Vec<EffectiveWorkspace> {
    if ws.workspaces.is_empty() {
        return vec![EffectiveWorkspace {
            id: ws.id.clone(),
            name: ws.name.clone(),
            workspace: ws.workspace.clone(),
            monitor: ws.monitor.clone(),
            commands: ws.commands.clone(),
            cwd: ws.cwd.clone(),
            env: ws.env.clone(),
            layout: ws.layout.clone(),
        }];
    }

    ws.workspaces
        .iter()
        .map(|entry| {
            let mut merged_env = ws.env.clone();
            merged_env.extend(entry.env.iter().map(|(k, v)| (k.clone(), v.clone())));
            EffectiveWorkspace {
                id: ws.id.clone(),
                name: ws.name.clone(),
                workspace: entry.workspace.clone(),
                monitor: entry.monitor.clone().or_else(|| ws.monitor.clone()),
                commands: entry.commands.clone(),
                cwd: entry.cwd.clone().or_else(|| ws.cwd.clone()),
                env: merged_env,
                layout: entry.layout.clone(),
            }
        })
        .collect()
}

fn workspace_override_from_option(raw: Option<&str>) -> Option<WorkspaceTarget> {
    raw.map(str::trim)
        .filter(|v| !v.is_empty())
        .map(WorkspaceTarget::from_raw)
}

fn workspace_override(ws: &Workset) -> Option<WorkspaceTarget> {
    workspace_override_from_option(ws.workspace.as_deref())
}

fn capture_original_focus() -> Option<OriginalFocus> {
    let monitor_name = hyprctl::active_monitor().ok().map(|m| m.name);
    let (ctx, _) = resolve_active_workspace(false).ok()?;
    Some(OriginalFocus {
        monitor_name,
        workspace: WorkspaceTarget::from_context(&ctx),
    })
}

fn restore_original_focus(orig: &OriginalFocus, verbose: bool) {
    if let Some(mon) = &orig.monitor_name {
        if verbose {
            println!(" restoring original monitor: {mon}");
        }
        if let Err(err) = hyprctl::focus_monitor(mon) {
            eprintln!("warning: failed to restore original monitor '{mon}': {err}");
        }
    }
    if verbose {
        println!(" restoring original workspace: {}", orig.workspace.label());
    }
    if let Err(err) = hyprctl::focus_workspace(&orig.workspace) {
        eprintln!(
            "warning: failed to restore original {}: {err}",
            orig.workspace.label()
        );
    }
}

fn apply_monitor_target(spec: &str, target: &WorkspaceTarget, verbose: bool) {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return;
    }
    match hyprctl::monitors() {
        Ok(monitors) => {
            if let Some(mon_name) = resolve_monitor_name(trimmed, &monitors) {
                if verbose {
                    println!(" moving {} to monitor '{mon_name}'", target.label());
                }
                if let Err(err) =
                    hyprctl::move_workspace_to_monitor(&target.hypr_rule_spec(), &mon_name)
                {
                    eprintln!(
                        "warning: failed to move {} to monitor '{mon_name}': {err}",
                        target.label()
                    );
                }
            } else {
                eprintln!(
                    "warning: monitor '{trimmed}' not found (disconnected?); continuing on current monitor"
                );
            }
        }
        Err(err) => {
            eprintln!("warning: failed to query monitors for target '{trimmed}': {err}");
        }
    }
}

fn resolve_active_workspace(verbose: bool) -> Result<(WorkspaceContext, Vec<Client>)> {
    let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
    let active_client = hyprctl::active_client().context("failed to get active window")?;
    if let Some(focused) = active_client {
        let ctx = WorkspaceContext::from_basic(focused.workspace);
        if verbose {
            println!(
                " active workspace determined from active window: {}",
                ctx.label()
            );
        }
        return Ok((ctx, clients));
    }

    let monitor =
        hyprctl::active_monitor().context("failed to get active monitor from Hyprland")?;
    let special_ctx = WorkspaceContext::from_basic(monitor.special_workspace.clone());
    let special_active =
        special_ctx.workspace.id != 0 || !special_ctx.workspace.name.trim().is_empty();
    if special_active {
        if verbose {
            println!(
                " active special workspace on focused monitor: {}",
                special_ctx.label()
            );
        }
        return Ok((special_ctx, clients));
    }

    let ctx = WorkspaceContext::from_basic(monitor.active_workspace.clone());
    if verbose {
        println!(" active workspace: {}", ctx.label());
    }
    Ok((ctx, clients))
}

fn ensure_target_active(target: &WorkspaceTarget, verbose: bool) -> Result<WorkspaceContext> {
    let (current_ctx, _) = resolve_active_workspace(false)?;
    if target.matches(&current_ctx) {
        if verbose {
            println!(" workspace override already active: {}", target.label());
        }
        return Ok(current_ctx);
    }

    if verbose {
        println!(" switching to {} before launch...", target.label());
    }
    hyprctl::focus_workspace(target)
        .with_context(|| format!("failed to switch to {}", target.label()))?;

    wait_for_target_workspace(target, verbose)
}

pub(crate) fn ensure_workspace_focus(target: &WorkspaceTarget, verbose: bool) -> Result<()> {
    let (current_ctx, _) = resolve_active_workspace(false)?;
    if target.matches(&current_ctx) {
        return Ok(());
    }
    ensure_target_active(target, verbose).map(|_| ())
}

fn resolve_entry_workspace(
    entry: &EffectiveWorkspace,
    opts: RunOptions,
    did_switch_focus: &mut bool,
) -> Result<(WorkspaceTarget, WorkspaceContext)> {
    if let Some(target) = workspace_override_from_option(entry.workspace.as_deref()) {
        let needs_focus = !opts.silent || entry.layout.is_some() || target.is_special();
        if needs_focus {
            let ctx = ensure_target_active(&target, opts.verbose)?;
            *did_switch_focus = true;
            return Ok((target, ctx));
        }
        let ctx = target.context();
        return Ok((target, ctx));
    }

    let (ctx, _) = resolve_active_workspace(opts.verbose)?;
    let target = WorkspaceTarget::from_context(&ctx);
    Ok((target, ctx))
}

fn wait_for_target_workspace(target: &WorkspaceTarget, verbose: bool) -> Result<WorkspaceContext> {
    let expected = target.context();
    let deadline = Instant::now() + WORKSPACE_SWITCH_TIMEOUT;
    loop {
        let (ctx, _) = resolve_active_workspace(false)?;
        if ctx.matches(&expected.workspace) {
            if verbose {
                println!(" active workspace is now {}", target.label());
            }
            return Ok(ctx);
        }
        if Instant::now() >= deadline {
            bail!(
                "timed out after {:?} waiting for {}",
                WORKSPACE_SWITCH_TIMEOUT,
                target.label()
            );
        }
        thread::sleep(WINDOW_POLL_INTERVAL);
    }
}

pub fn run_workset(ws: &Workset, opts: RunOptions) -> Result<()> {
    let _launch_lock = acquire_launch_lock(opts.verbose)?;
    let effective_opts = RunOptions {
        verbose: opts.verbose,
        clean_policy: opts.clean_policy,
        reuse: opts.reuse || ws.reuse,
        silent: opts.silent || ws.silent,
    };

    let orig_focus = if effective_opts.silent {
        capture_original_focus()
    } else {
        None
    };

    let mut did_switch_focus = false;
    let entries = effective_workspaces(ws);
    let mut global_claimed: HashSet<String> = HashSet::new();

    let run_result = (|| -> Result<()> {
        for entry in &entries {
            let (workspace_target, workspace_ctx) =
                resolve_entry_workspace(entry, effective_opts, &mut did_switch_focus)?;

            if let Some(mon_spec) = entry.monitor.as_deref() {
                apply_monitor_target(mon_spec, &workspace_target, effective_opts.verbose);
            }

            let preserve_addrs = if effective_opts.reuse {
                let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
                collect_reusable_addresses(entry, &clients, &global_claimed)
            } else {
                HashSet::new()
            };

            match clean_workspace(
                &workspace_ctx,
                effective_opts.verbose,
                effective_opts.clean_policy,
                &preserve_addrs,
            )
            .context("failed to clean target workspace before launch")?
            {
                WorkspaceCleanAction::Proceed => {}
                WorkspaceCleanAction::Cancelled => {
                    println!("Launch cancelled: existing windows were kept open.");
                    return Ok(());
                }
            }

            if let Some(layout) = &entry.layout {
                println!("launching workset '{}' with layout...", entry.name);
                run_layout(
                    layout,
                    entry,
                    effective_opts,
                    &workspace_ctx,
                    &workspace_target,
                    &mut global_claimed,
                )
                .with_context(|| format!("failed to launch layout (id: {})", entry.id))?;
            } else {
                println!(
                    "launching workset '{}' (commands sequential)...",
                    entry.name
                );
                run_commands(
                    entry,
                    effective_opts,
                    &workspace_ctx,
                    &workspace_target,
                    &mut global_claimed,
                )
                .with_context(|| format!("failed to run commands (id: {})", entry.id))?;
                if effective_opts.silent
                    && let Some(mon_spec) = entry.monitor.as_deref()
                {
                    apply_monitor_target(mon_spec, &workspace_target, effective_opts.verbose);
                }
            }
        }
        Ok(())
    })();

    if effective_opts.silent
        && did_switch_focus
        && let Some(orig) = &orig_focus
    {
        restore_original_focus(orig, effective_opts.verbose);
    }

    run_result
}

pub fn workspace_cleanup_status(target: Option<&Workset>) -> Result<WorkspaceCleanupStatus> {
    let empty_preserve = HashSet::new();
    let state = if let Some(ws) = target {
        if let Some(target_workspace) = workspace_override(ws) {
            let context = target_workspace.context();
            let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
            collect_workspace_state_with_clients(context, clients, false, &empty_preserve)?
        } else {
            collect_active_workspace_state(false, &empty_preserve)?
        }
    } else {
        collect_active_workspace_state(false, &empty_preserve)?
    };

    Ok(WorkspaceCleanupStatus {
        workspace_name: state.context.workspace.name.clone(),
        closable_windows: state.candidates.len(),
    })
}

fn clean_workspace(
    target_context: &WorkspaceContext,
    verbose: bool,
    clean_policy: CleanPolicy,
    preserve_addrs: &HashSet<String>,
) -> Result<WorkspaceCleanAction> {
    let state = collect_workspace_state(target_context.clone(), verbose, preserve_addrs)?;
    let label = state.context.label();

    if state.candidates.is_empty() {
        if verbose {
            println!("closing skipped: {} had no windows", label);
        }
        return Ok(WorkspaceCleanAction::Proceed);
    }

    match clean_policy {
        CleanPolicy::Keep => {
            if verbose {
                println!(
                    "closing skipped (--keep): keeping {} window(s) on {}",
                    state.candidates.len(),
                    label
                );
            }
            return Ok(WorkspaceCleanAction::Proceed);
        }
        CleanPolicy::Clean => {}
        CleanPolicy::Prompt => {
            if !io::stdin().is_terminal() {
                println!(
                    "non-interactive stdin detected; keeping existing windows — pass --clean to close them"
                );
                return Ok(WorkspaceCleanAction::Proceed);
            }
            println!(
                "{} has {} window(s). Close all before launching the workset? [y/N]",
                label,
                state.candidates.len()
            );
            print!("> ");
            io::stdout().flush().context("failed to flush stdout")?;

            let mut input = String::new();
            io::stdin()
                .read_line(&mut input)
                .context("failed to read confirmation input")?;
            let proceed = matches!(input.trim().to_ascii_lowercase().as_str(), "y" | "yes");
            if !proceed {
                return Ok(WorkspaceCleanAction::Cancelled);
            }
        }
    }

    let expected_remaining = state.initial_clients.saturating_sub(state.candidates.len());
    let mut closed = 0usize;
    for c in state.candidates {
        if verbose {
            println!(
                " closing: {} ({})",
                c.class,
                if c.title.is_empty() {
                    "(no title)"
                } else {
                    c.title.as_str()
                }
            );
        }
        hyprctl::close_window(&c.address)
            .with_context(|| format!("failed to close window {}", c.address))?;
        closed += 1;
    }
    if closed > 0 {
        wait_for_clients_at_most(&state.context, expected_remaining, verbose)
            .with_context(|| format!("failed to wait for windows to close on {}", label))?;
    }
    println!("closed {closed} window(s) on {} before launch", label);
    Ok(WorkspaceCleanAction::Proceed)
}

fn collect_workspace_state(
    context: WorkspaceContext,
    verbose: bool,
    preserve_addrs: &HashSet<String>,
) -> Result<ActiveWorkspaceState> {
    let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
    collect_workspace_state_with_clients(context, clients, verbose, preserve_addrs)
}

fn collect_active_workspace_state(
    verbose: bool,
    preserve_addrs: &HashSet<String>,
) -> Result<ActiveWorkspaceState> {
    let (context, clients) =
        resolve_active_workspace(verbose).context("failed to resolve active workspace context")?;
    collect_workspace_state_with_clients(context, clients, verbose, preserve_addrs)
}

fn collect_workspace_state_with_clients(
    context: WorkspaceContext,
    clients: Vec<Client>,
    verbose: bool,
    preserve_addrs: &HashSet<String>,
) -> Result<ActiveWorkspaceState> {
    let self_pid = std::process::id() as i32;
    let ancestors = collect_ancestor_pids()?;

    let mut candidates = Vec::new();
    let matching_clients = clients
        .iter()
        .filter(|c| context.matches(&c.workspace))
        .count();
    for c in clients
        .iter()
        .filter(|c| context.matches(&c.workspace) && c.pid != self_pid)
    {
        if ancestors.contains(&c.pid) {
            if verbose {
                println!(" skipping self/parent window: {} ({})", c.class, c.pid);
            }
            continue;
        }
        if preserve_addrs.contains(&c.address) {
            if verbose {
                println!(" preserving reusable window: {} ({})", c.class, c.address);
            }
            continue;
        }
        candidates.push(CloseCandidate {
            address: c.address.clone(),
            class: c.class.clone(),
            title: c.title.clone(),
        });
    }

    Ok(ActiveWorkspaceState {
        context,
        candidates,
        initial_clients: matching_clients,
    })
}

fn wait_for_clients_at_most(workspace: &WorkspaceContext, max: usize, verbose: bool) -> Result<()> {
    let deadline = Instant::now() + WINDOW_APPEAR_TIMEOUT;
    let mut first_log = true;
    let label = workspace.label();
    loop {
        let clients = hyprctl::clients().context("failed to list Hyprland clients")?;
        let count = clients
            .iter()
            .filter(|c| workspace.matches(&c.workspace))
            .count();
        if count <= max {
            if verbose {
                println!(" {}: clients drained ({}/{})", label, count, max);
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!(
                "{}: timed out after {:?} waiting for clients to close ({}/{})",
                label,
                WINDOW_APPEAR_TIMEOUT,
                count,
                max
            );
        }
        if verbose && first_log {
            println!(
                " waiting for windows to close... {}: {}/{}",
                label, count, max
            );
            first_log = false;
        }
        thread::sleep(WINDOW_POLL_INTERVAL);
    }
}

/// Collect ancestor PIDs (including self) so we don't close our own window while cleaning.
pub(crate) fn collect_ancestor_pids() -> Result<HashSet<i32>> {
    let mut pids = HashSet::new();
    let mut current = std::process::id() as i32;
    let mut hops = 0;

    loop {
        if !pids.insert(current) {
            break;
        }
        let status_path = format!("/proc/{current}/status");
        let Ok(status) = fs::read_to_string(&status_path) else {
            break;
        };

        let mut parent: Option<i32> = None;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("PPid:") {
                parent = rest.split_whitespace().next().and_then(|v| v.parse().ok());
                break;
            }
        }

        let Some(ppid) = parent else {
            break;
        };

        if ppid <= 1 {
            break;
        }

        current = ppid;
        hops += 1;
        if hops > 32 {
            break;
        }
    }

    Ok(pids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn ctx(id: i32, name: &str) -> WorkspaceContext {
        WorkspaceContext::from_basic(WorkspaceBasic {
            id,
            name: name.to_string(),
        })
    }

    #[test]
    fn workspace_target_from_raw_parses_variants() {
        let t1 = WorkspaceTarget::from_raw("special:foo");
        assert!(matches!(t1.kind, WorkspaceTargetKind::Special(Some(_))));
        let ctx_special = t1.context();
        assert!(ctx_special.is_special);
        assert!(t1.matches(&ctx_special));

        let t2 = WorkspaceTarget::from_raw("name:work");
        assert!(matches!(t2.kind, WorkspaceTargetKind::Name(_)));
        let ctx_named = ctx(1, "work");
        assert!(t2.matches(&ctx_named));

        let t3 = WorkspaceTarget::from_raw("3");
        assert!(matches!(t3.kind, WorkspaceTargetKind::Id(3)));
        let ctx_numeric = ctx(3, "");
        assert!(t3.matches(&ctx_numeric));
    }

    #[test]
    fn workspace_override_reads_workset_field() {
        let ws = Workset {
            id: "id".into(),
            name: "name".into(),
            desc: "".into(),
            workspace: Some("special:test".into()),
            monitor: None,
            commands: vec![],
            cwd: None,
            env: HashMap::new(),
            layout: None,
            workspaces: Vec::new(),
            reuse: false,
            silent: false,
        };
        let target = workspace_override(&ws).expect("should parse override");
        assert!(matches!(target.kind, WorkspaceTargetKind::Special(Some(ref n)) if n == "test"));
    }

    #[test]
    fn workspace_context_label_includes_id_or_name() {
        let unnamed = ctx(4, "");
        assert!(unnamed.label().contains("4"));
        let named = ctx(2, "dev");
        assert!(named.label().contains("dev"));
        assert!(named.label().contains("2"));
    }

    #[test]
    fn workspace_context_matches_by_id_or_name() {
        let base = ctx(1, "alpha");
        assert!(base.matches(&WorkspaceBasic {
            id: 1,
            name: "".into(),
        }));
        assert!(base.matches(&WorkspaceBasic {
            id: 9,
            name: "alpha".into(),
        }));
        assert!(!base.matches(&WorkspaceBasic {
            id: 2,
            name: "beta".into(),
        }));
    }

    #[test]
    fn workspace_target_hypr_rule_spec_covers_all_variants() {
        assert_eq!(WorkspaceTarget::from_raw("5").hypr_rule_spec(), "5");
        assert_eq!(
            WorkspaceTarget::from_raw("name:dev").hypr_rule_spec(),
            "name:dev"
        );
        assert_eq!(
            WorkspaceTarget::from_raw("special").hypr_rule_spec(),
            "special"
        );
        assert_eq!(
            WorkspaceTarget::from_raw("special:notes").hypr_rule_spec(),
            "special:notes"
        );
    }

    #[test]
    fn resolve_monitor_name_matches_name_and_description() {
        let monitors = vec![
            Monitor {
                id: 0,
                name: "eDP-1".into(),
                description: "EDO EDO14.55".into(),
                focused: false,
                ..Default::default()
            },
            Monitor {
                id: 1,
                name: "DP-1".into(),
                description: "Dell Inc. DELL U2723QE".into(),
                focused: true,
                ..Default::default()
            },
        ];

        assert_eq!(
            resolve_monitor_name("DP-1", &monitors).as_deref(),
            Some("DP-1")
        );
        assert_eq!(
            resolve_monitor_name("edp-1", &monitors).as_deref(),
            Some("eDP-1")
        );
        assert_eq!(
            resolve_monitor_name("u2723qe", &monitors).as_deref(),
            Some("DP-1")
        );
        assert_eq!(
            resolve_monitor_name("  EDO14.55  ", &monitors).as_deref(),
            Some("eDP-1")
        );
        assert_eq!(resolve_monitor_name("HDMI-A-1", &monitors), None);
        assert_eq!(resolve_monitor_name("   ", &monitors), None);
    }

    #[test]
    fn effective_workspaces_merges_env_cwd_and_monitor() {
        let mut ws_env = HashMap::new();
        ws_env.insert("BASE".into(), "1".into());
        ws_env.insert("SHARED".into(), "from_ws".into());

        let mut entry_env = HashMap::new();
        entry_env.insert("SHARED".into(), "from_entry".into());
        entry_env.insert("ONLY_ENTRY".into(), "2".into());

        let ws = Workset {
            id: "multi".into(),
            name: "Multi".into(),
            desc: "".into(),
            workspace: None,
            monitor: Some("DP-1".into()),
            commands: vec![],
            cwd: Some(PathBuf::from("/ws")),
            env: ws_env,
            layout: None,
            workspaces: vec![
                crate::config::WorkspaceEntry {
                    workspace: Some("1".into()),
                    monitor: None,
                    commands: vec!["firefox".into()],
                    cwd: None,
                    env: entry_env,
                    layout: None,
                },
                crate::config::WorkspaceEntry {
                    workspace: Some("2".into()),
                    monitor: Some("eDP-1".into()),
                    commands: vec!["code".into()],
                    cwd: Some(PathBuf::from("/entry")),
                    env: HashMap::new(),
                    layout: None,
                },
            ],
            reuse: false,
            silent: false,
        };

        let entries = effective_workspaces(&ws);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].monitor.as_deref(), Some("DP-1"));
        assert_eq!(entries[0].cwd, Some(PathBuf::from("/ws")));
        assert_eq!(entries[0].env.get("BASE").map(String::as_str), Some("1"));
        assert_eq!(
            entries[0].env.get("SHARED").map(String::as_str),
            Some("from_entry")
        );
        assert_eq!(
            entries[0].env.get("ONLY_ENTRY").map(String::as_str),
            Some("2")
        );
        assert_eq!(entries[1].monitor.as_deref(), Some("eDP-1"));
        assert_eq!(entries[1].cwd, Some(PathBuf::from("/entry")));
    }
}
