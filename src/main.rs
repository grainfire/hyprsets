mod config;
mod hyprctl;
mod run;
mod state;
mod ui;

use anyhow::{Context, Result, anyhow};
use clap::{ArgAction, Parser, Subcommand, ValueHint};
use config::{AppConfig, Workset, default_config_path};
use run::{CleanPolicy, RunOptions, run_workset as run_workset_launch};
use std::{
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
    },
    /// Open editor for a workset id
    Edit { id: String },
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

fn try_main() -> Result<()> {
    let cli = Cli::parse();

    if matches!(cli.command.as_ref(), Some(Command::Version)) {
        print_version();
        return Ok(());
    }

    let config_path = cli.config.unwrap_or_else(default_config_path);
    let app_cfg = AppConfig::load_or_init(&config_path)
        .with_context(|| format!("failed to load config at {}", config_path.display()))?;

    let result = match cli.command {
        Some(Command::Run {
            id,
            clean,
            keep,
            reuse,
            silent,
        }) => {
            let opts = RunOptions {
                verbose: cli.verbose > 0,
                clean_policy: clean_policy_from_flags(clean, keep),
                reuse,
                silent,
            };
            run_workset(&app_cfg, &id, opts)
        }
        Some(Command::Edit { id }) => edit_workset(config_path.as_path(), &id),
        Some(Command::Version) => unreachable!("version is handled earlier"),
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
    loop {
        let initial_selection = last_selected_id.take();
        match run_home(app_cfg.clone(), config_path, initial_selection)? {
            HomeExit::Quit => return Ok(()),
            HomeExit::Run {
                id,
                preconfirm_clean,
            } => {
                let cfg = AppConfig::load_or_init(config_path)?;
                let clean_policy = if preconfirm_clean {
                    CleanPolicy::Clean
                } else {
                    CleanPolicy::Prompt
                };
                let opts = RunOptions {
                    verbose,
                    clean_policy,
                    reuse: false,
                    silent: false,
                };
                return run_workset(&cfg, &id, opts);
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
    run_workset_launch(ws, opts)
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
}
