mod capture;
mod config;
mod hyprctl;
mod run;
mod state;
mod ui;

use anyhow::{Context, Result, anyhow};
use capture::{CaptureOptions, run_capture};
use clap::{ArgAction, Parser, Subcommand, ValueHint};
use config::{AppConfig, LayoutNode, Workset, default_config_path};
use run::{CleanPolicy, RunOptions, run_workset as run_workset_launch};
use serde::Serialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process,
};
use ui::editor::{EditorExit, run_editor};
use ui::home::{HomeExit, run_home};

#[derive(Debug, Parser)]
#[command(
    name = "hyprsets",
    version,
    about = "HyprSets — Launch and edit Hyprland worksets",
    long_about = "No subcommand: open TUI list. run <id>: launch without TUI. edit <id>: jump into editor.",
    after_help = "Config is saved at ~/.config/hyprsets/hyprsets.toml (or the path provided via --config)."
)]
struct Cli {
    /// Path to config TOML. Defaults to ~/.config/hyprsets/hyprsets.toml
    #[arg(short, long, value_name = "PATH", global = true, value_hint = ValueHint::FilePath, help = "Path to config (default: ~/.config/hyprsets/hyprsets.toml)")]
    config: Option<PathBuf>,

    /// Increase log verbosity (-v, -vv)
    #[arg(short, long, action = ArgAction::Count, global = true)]
    verbose: u8,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run a workset directly without TUI
    Run {
        id: String,
        /// Close existing windows on the target workspace without prompting
        #[arg(long, conflicts_with = "keep")]
        clean: bool,
        /// Keep existing windows on the target workspace without prompting
        #[arg(long, conflicts_with = "clean")]
        keep: bool,
        /// Reuse matching already-open windows instead of launching duplicates
        #[arg(long)]
        reuse: bool,
        /// Launch without switching focus away from the current workspace
        #[arg(long)]
        silent: bool,
        /// Preview launches, reuse and cleanup without changing any windows
        #[arg(long)]
        dry_run: bool,
    },
    /// Open editor for a workset id
    Edit { id: String },
    /// Capture the current (or specified) Hyprland workspace layout as a workset
    Capture {
        /// Unique workset ID to save under
        id: String,
        /// Display name (defaults to id)
        #[arg(long)]
        name: Option<String>,
        /// Workset description
        #[arg(long)]
        desc: Option<String>,
        /// Target workspace to capture (numeric ID, name:<ws>, special, or special:<name>)
        #[arg(long, conflicts_with = "all_workspaces")]
        workspace: Option<String>,
        /// Assign captured workset to an existing tab ID
        #[arg(long)]
        tab: Option<String>,
        /// Overwrite an existing workset with the same ID
        #[arg(long)]
        force: bool,
        /// Capture all non-empty normal workspaces into a multi-workspace workset
        #[arg(long, conflicts_with = "workspace")]
        all_workspaces: bool,
        /// Include the terminal window running hyprsets itself
        #[arg(long)]
        include_self: bool,
        /// Print generated TOML to stdout without modifying the config file
        #[arg(long)]
        dry_run: bool,
    },
    /// Check the config and local commands without starting apps or contacting Hyprland
    Validate,
    /// List configured worksets
    List {
        /// Output worksets as a JSON array
        #[arg(long)]
        json: bool,
    },
    /// Show the hyprsets version and exit
    Version,
}

fn main() {
    if let Err(err) = try_main() {
        eprintln!("error: {err}");
        for cause in err.chain().skip(1) {
            eprintln!("  caused by: {cause}");
        }
        process::exit(1);
    }
}

/// Print panics on a usable terminal instead of the TUI's raw alternate screen.
fn restore_terminal_on_panic() {
    let print_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if crossterm::terminal::is_raw_mode_enabled().unwrap_or(false) {
            let _ = crossterm::terminal::disable_raw_mode();
            let _ = crossterm::execute!(
                std::io::stdout(),
                crossterm::terminal::LeaveAlternateScreen,
                crossterm::event::DisableMouseCapture,
                crossterm::cursor::Show
            );
        }
        print_panic(info);
    }));
}

fn try_main() -> Result<()> {
    restore_terminal_on_panic();
    let cli = Cli::parse();

    if matches!(cli.command.as_ref(), Some(Command::Version)) {
        print_version();
        return Ok(());
    }

    let config_path = cli.config.unwrap_or_else(default_config_path);

    if let Some(Command::Capture {
        id,
        name,
        desc,
        workspace,
        tab,
        force,
        all_workspaces,
        include_self,
        dry_run,
    }) = cli.command
    {
        let opts = CaptureOptions {
            id,
            name,
            desc,
            workspace,
            tab,
            force,
            all_workspaces,
            include_self,
            dry_run,
            verbose: cli.verbose > 0,
        };
        return run_capture(&opts, &config_path);
    }

    if matches!(cli.command, Some(Command::Validate)) {
        let cfg = AppConfig::read_only(&config_path)?;
        run::validate(&cfg)?;
        println!(
            "Valid configuration — {} workset(s) in {}",
            cfg.worksets.len(),
            config_path.display()
        );
        return Ok(());
    }
    let app_cfg = if matches!(cli.command, Some(Command::Run { dry_run: true, .. })) {
        AppConfig::read_only(&config_path)
    } else {
        AppConfig::load_or_init(&config_path)
    }
    .with_context(|| format!("failed to load config at {}", config_path.display()))?;

    if let Some(Command::List { json }) = cli.command {
        return list_worksets(&app_cfg, json);
    }

    let result = match cli.command {
        Some(Command::Run {
            id,
            clean,
            keep,
            reuse,
            silent,
            dry_run,
        }) => {
            let opts = RunOptions {
                verbose: cli.verbose > 0,
                clean_policy: clean_policy_from_flags(clean, keep),
                reuse,
                silent,
            };
            app_cfg.warn_unknown_keys();
            if dry_run {
                return run::preview(find_workset(&app_cfg, &id)?, opts);
            }
            run_workset(&app_cfg, &id, opts)
        }
        Some(Command::Edit { id }) => edit_workset(config_path.as_path(), &id),
        Some(
            Command::Validate | Command::Capture { .. } | Command::List { .. } | Command::Version,
        ) => {
            unreachable!("handled earlier")
        }
        None => run_interactive(app_cfg, config_path.as_path(), cli.verbose > 0),
    };

    match &result {
        Ok(_) => println!("hyprsets: exiting (normal)"),
        Err(err) => eprintln!("hyprsets: exiting with error: {err}"),
    }

    result
}

fn run_interactive(mut app_cfg: AppConfig, config_path: &Path, verbose: bool) -> Result<()> {
    let mut last_selected_id: Option<String> = None;
    let mut launch_error = None;
    loop {
        let initial_selection = last_selected_id.take();
        match run_home(
            app_cfg.clone(),
            config_path,
            initial_selection,
            launch_error.take(),
        )? {
            HomeExit::Quit => return Ok(()),
            HomeExit::Run {
                id,
                clean_policy,
                approved,
            } => {
                let cfg = AppConfig::load_or_init(config_path)?;
                let opts = RunOptions {
                    verbose,
                    clean_policy,
                    reuse: false,
                    silent: false,
                };
                // A launcher window closes when we exit, so show failures in the TUI.
                match find_workset(&cfg, &id)
                    .and_then(|ws| run_workset_launch(ws, opts, approved.as_ref()))
                {
                    Ok(()) => return Ok(()),
                    Err(err) => launch_error = Some(format!("{err:#}")),
                }
                last_selected_id = Some(id);
                app_cfg = cfg;
            }
            HomeExit::Edit(id) => {
                last_selected_id = Some(id.clone());
                edit_workset(config_path, &id)?;
                app_cfg = AppConfig::load_or_init(config_path)?;
            }
        }
    }
}

fn clean_policy_from_flags(clean: bool, keep: bool) -> CleanPolicy {
    if clean {
        CleanPolicy::Clean
    } else if keep {
        CleanPolicy::Keep
    } else {
        CleanPolicy::Prompt
    }
}

fn run_workset(cfg: &AppConfig, id: &str, opts: RunOptions) -> Result<()> {
    let ws = find_workset(cfg, id)?;
    run_workset_launch(ws, opts, None)
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct WorksetSummary {
    id: String,
    name: String,
    desc: String,
    workspace: Option<String>,
    monitor: Option<String>,
    workspaces_count: usize,
    slots_count: usize,
    reuse: bool,
    silent: bool,
    tabs: Vec<String>,
}

fn count_layout_leaves(node: &LayoutNode) -> usize {
    match node {
        LayoutNode::Leaf(_) => 1,
        LayoutNode::Split(split) => {
            count_layout_leaves(&split.left) + count_layout_leaves(&split.right)
        }
    }
}

fn count_workset_slots(ws: &Workset) -> usize {
    if ws.workspaces.is_empty() {
        if let Some(layout) = &ws.layout {
            count_layout_leaves(layout)
        } else {
            ws.commands.len()
        }
    } else {
        ws.workspaces
            .iter()
            .map(|entry| {
                if let Some(layout) = &entry.layout {
                    count_layout_leaves(layout)
                } else {
                    entry.commands.len()
                }
            })
            .sum()
    }
}

fn build_workset_summaries(cfg: &AppConfig) -> Vec<WorksetSummary> {
    let explicitly_assigned: HashSet<&str> = cfg
        .tabs
        .iter()
        .flat_map(|t| t.worksets.iter().map(String::as_str))
        .collect();

    cfg.worksets
        .iter()
        .map(|ws| {
            let is_assigned = explicitly_assigned.contains(ws.id.as_str());
            let tabs: Vec<String> = cfg
                .tabs
                .iter()
                .filter(|tab| {
                    tab.worksets.iter().any(|id| id == &ws.id)
                        || (!is_assigned && tab.include_unassigned)
                })
                .map(|tab| tab.id.clone())
                .collect();

            let workspaces_count = if ws.workspaces.is_empty() {
                1
            } else {
                ws.workspaces.len()
            };

            // A single entry is one workspace, however it is written.
            let (workspace, monitor) = match ws.workspaces.as_slice() {
                [entry] => (
                    &entry.workspace,
                    entry.monitor.as_ref().or(ws.monitor.as_ref()),
                ),
                _ => (&ws.workspace, ws.monitor.as_ref()),
            };
            let workspace = workspace
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            WorksetSummary {
                id: ws.id.clone(),
                name: ws.name.clone(),
                desc: ws.desc.clone(),
                workspace,
                monitor: monitor.cloned(),
                workspaces_count,
                slots_count: count_workset_slots(ws),
                reuse: ws.reuse,
                silent: ws.silent,
                tabs,
            }
        })
        .collect()
}

fn format_workset_list_human(cfg: &AppConfig) -> String {
    if cfg.worksets.is_empty() {
        return "No worksets configured.\n".to_string();
    }

    let tab_labels: std::collections::HashMap<&str, &str> = cfg
        .tabs
        .iter()
        .map(|t| (t.id.as_str(), t.label.as_str()))
        .collect();
    let summaries = build_workset_summaries(cfg);
    let mut out = String::new();

    for s in summaries {
        let ws_target = if s.workspaces_count > 1 {
            format!("{} workspaces", s.workspaces_count)
        } else if let Some(ws) = &s.workspace {
            format!("ws:{ws}")
        } else {
            "ws:current".to_string()
        };

        let mut meta = vec![ws_target];
        if let Some(mon) = &s.monitor {
            meta.push(format!("mon:{mon}"));
        }
        meta.push(format!(
            "{} {}",
            s.slots_count,
            if s.slots_count == 1 { "slot" } else { "slots" }
        ));
        if s.reuse {
            meta.push("reuse".to_string());
        }
        if s.silent {
            meta.push("silent".to_string());
        }
        if !s.tabs.is_empty() {
            let formatted_tabs: Vec<String> = s
                .tabs
                .iter()
                .map(|id| match tab_labels.get(id.as_str()) {
                    Some(label) if *label != id => format!("{label}({id})"),
                    _ => id.clone(),
                })
                .collect();
            meta.push(format!("tabs:{}", formatted_tabs.join(",")));
        }

        out.push_str(&format!("{}\t{}\t[{}]\n", s.id, s.name, meta.join(" | ")));
    }

    out
}

fn format_workset_list_json(cfg: &AppConfig) -> Result<String> {
    let summaries = build_workset_summaries(cfg);
    serde_json::to_string_pretty(&summaries).context("failed to serialize workset list as JSON")
}

fn list_worksets(cfg: &AppConfig, json: bool) -> Result<()> {
    if json {
        println!("{}", format_workset_list_json(cfg)?);
    } else {
        print!("{}", format_workset_list_human(cfg));
    }
    Ok(())
}

fn print_version() {
    println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
}

fn edit_workset(config_path: &Path, id: &str) -> Result<()> {
    let cfg = AppConfig::load_or_init(config_path)?;
    let ws = cfg
        .worksets
        .iter()
        .find(|w| w.id == id)
        .cloned()
        .ok_or_else(|| anyhow!("workset not found: {id}"))?;

    let EditorExit::Saved(updated) = run_editor(ws, config_path)?;
    println!("finished editing workset '{}'", updated.id);
    Ok(())
}

fn find_workset<'a>(cfg: &'a AppConfig, id: &str) -> Result<&'a Workset> {
    if let Some(ws) = cfg.worksets.iter().find(|w| w.id == id) {
        return Ok(ws);
    }

    let available = if cfg.worksets.is_empty() {
        "<none>".to_string()
    } else {
        cfg.worksets
            .iter()
            .map(|w| w.id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };

    Err(anyhow!("workset not found: {id}. available: {available}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_run_clean_policy_flags() {
        let cli_default = Cli::try_parse_from(["hyprsets", "run", "ws-1"]).unwrap();
        match cli_default.command {
            Some(Command::Run {
                id,
                clean,
                keep,
                reuse,
                silent,
                dry_run: false,
            }) => {
                assert_eq!(id, "ws-1");
                assert_eq!(clean_policy_from_flags(clean, keep), CleanPolicy::Prompt);
                assert!(!reuse);
                assert!(!silent);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli_clean = Cli::try_parse_from(["hyprsets", "run", "ws-1", "--clean"]).unwrap();
        match cli_clean.command {
            Some(Command::Run {
                id,
                clean,
                keep,
                reuse,
                silent,
                dry_run: false,
            }) => {
                assert_eq!(id, "ws-1");
                assert_eq!(clean_policy_from_flags(clean, keep), CleanPolicy::Clean);
                assert!(!reuse);
                assert!(!silent);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli_keep =
            Cli::try_parse_from(["hyprsets", "run", "ws-1", "--keep", "--reuse", "--silent"])
                .unwrap();
        match cli_keep.command {
            Some(Command::Run {
                id,
                clean,
                keep,
                reuse,
                silent,
                dry_run: false,
            }) => {
                assert_eq!(id, "ws-1");
                assert_eq!(clean_policy_from_flags(clean, keep), CleanPolicy::Keep);
                assert!(reuse);
                assert!(silent);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let conflict = Cli::try_parse_from(["hyprsets", "run", "ws-1", "--clean", "--keep"]);
        assert!(conflict.is_err(), "--clean and --keep must conflict");
    }

    #[test]
    fn cli_capture_flags_and_conflicts() {
        let parsed = Cli::try_parse_from([
            "hyprsets",
            "capture",
            "dev-snap",
            "--name",
            "Dev Snapshot",
            "--desc",
            "My dev layout",
            "--workspace",
            "name:dev",
            "--tab",
            "work",
            "--force",
            "--include-self",
            "--dry-run",
        ])
        .unwrap();

        match parsed.command {
            Some(Command::Capture {
                id,
                name,
                desc,
                workspace,
                tab,
                force,
                all_workspaces,
                include_self,
                dry_run,
            }) => {
                assert_eq!(id, "dev-snap");
                assert_eq!(name.as_deref(), Some("Dev Snapshot"));
                assert_eq!(desc.as_deref(), Some("My dev layout"));
                assert_eq!(workspace.as_deref(), Some("name:dev"));
                assert_eq!(tab.as_deref(), Some("work"));
                assert!(force);
                assert!(!all_workspaces);
                assert!(include_self);
                assert!(dry_run);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let all_ws =
            Cli::try_parse_from(["hyprsets", "capture", "full", "--all-workspaces"]).unwrap();
        assert!(matches!(
            all_ws.command,
            Some(Command::Capture {
                all_workspaces: true,
                workspace: None,
                ..
            })
        ));

        let conflict = Cli::try_parse_from([
            "hyprsets",
            "capture",
            "bad",
            "--workspace",
            "1",
            "--all-workspaces",
        ]);
        assert!(
            conflict.is_err(),
            "--workspace and --all-workspaces must conflict"
        );
    }

    #[test]
    fn cli_list_and_formatting_helpers() {
        let parsed_plain = Cli::try_parse_from(["hyprsets", "list"]).unwrap();
        assert!(matches!(
            parsed_plain.command,
            Some(Command::List { json: false })
        ));

        let parsed_json = Cli::try_parse_from(["hyprsets", "list", "--json"]).unwrap();
        assert!(matches!(
            parsed_json.command,
            Some(Command::List { json: true })
        ));

        let empty_cfg = AppConfig {
            unknown_keys: Vec::new(),
            version: 2,
            default_tab: None,
            show_all_tab: None,
            all_tab_position: None,
            tabs: Vec::new(),
            worksets: Vec::new(),
        };
        assert_eq!(
            format_workset_list_human(&empty_cfg),
            "No worksets configured.\n"
        );
        assert_eq!(format_workset_list_json(&empty_cfg).unwrap(), "[]");

        let cfg: AppConfig = toml::from_str(
            r#"
version = 2

[[tab]]
id = "work"
label = "Work"
worksets = ["dev"]

[[workset]]
id = "dev"
name = "Dev"
desc = "Coding setup"
workspace = "2"
monitor = "DP-1"
reuse = true
silent = true
commands = ["code", "firefox"]
"#,
        )
        .unwrap();

        let human = format_workset_list_human(&cfg);
        assert!(human.contains("dev\tDev"));
        assert!(human.contains("ws:2"));
        assert!(human.contains("mon:DP-1"));
        assert!(human.contains("2 slots"));
        assert!(human.contains("reuse"));
        assert!(human.contains("silent"));
        assert!(human.contains("tabs:Work(work)"));

        let json_str = format_workset_list_json(&cfg).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        let arr = parsed.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["id"], "dev");
        assert_eq!(arr[0]["workspace"], "2");
        assert_eq!(arr[0]["monitor"], "DP-1");
        assert_eq!(arr[0]["workspaces_count"], 1);
        assert_eq!(arr[0]["slots_count"], 2);
        assert_eq!(arr[0]["reuse"], true);
        assert_eq!(arr[0]["silent"], true);
        assert_eq!(arr[0]["tabs"], serde_json::json!(["work"]));
    }
}
