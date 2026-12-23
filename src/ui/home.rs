use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result};
use crossterm::{
    cursor::{Hide, Show},
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind, MouseEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend, widgets::TableState};

use crate::{
    config::AppConfig,
    run::CleanPolicy,
    state::{AppState, default_state_path},
};

mod actions;
mod actions_selection;
mod actions_tabs;
mod actions_worksets;
mod events;
mod preview;
mod render;
mod tabs;
mod tools;

const ALL_TAB_ID: &str = "all";

#[derive(Debug, Clone)]
pub enum HomeExit {
    Quit,
    Run {
        id: String,
        clean_policy: CleanPolicy,
        approved: Option<crate::run::CleanupPlan>,
    },
    Edit(String),
}

#[derive(Debug, Clone)]
struct ResolvedTab {
    id: String,
    label: String,
    indices: Vec<usize>,
}

#[derive(Debug, Clone)]
struct TabHit {
    x_start: u16,
    x_end: u16,
    y_start: u16,
    y_end: u16,
    kind: TabHitKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabHitKind {
    Tab(usize),
    AddButton,
}

pub fn run_home(
    cfg: AppConfig,
    config_path: &Path,
    initial_selected_id: Option<String>,
    launch_error: Option<String>,
) -> Result<HomeExit> {
    let mut app = HomeApp::new(cfg, config_path.to_path_buf(), initial_selected_id);
    app.show_startup_problems(launch_error);
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture, Hide)?;
    let result = app.event_loop(&mut terminal);
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        Show
    )?;

    result
}

struct HomeApp {
    cfg: AppConfig,
    // The config as last read or written, used to notice edits made elsewhere.
    saved_cfg: AppConfig,
    config_path: PathBuf,
    state_path: PathBuf,
    state: AppState,
    table_state: TableState,
    scroll: usize,
    preview: preview::PreviewState,
    mode: Mode,
    message: Option<String>,
    last_click: Option<LastClick>,
    hover_toolbar: Option<ToolbarAction>,
    hover_tab: Option<TabHitKind>,
    numeric_input: Option<NumericInput>,
    tabs: Vec<ResolvedTab>,
    active_tab_idx: usize,
    tab_selected_ids: HashMap<String, String>,
    workset_tab_labels: HashMap<String, String>,
}

#[derive(Debug, Clone)]
enum Mode {
    Search(tools::Search),
    Report(tools::Report),
    Settings(tools::Settings),
    Preview,
    Normal,
    ConfirmDelete { idx: usize },
    ConfirmRun(ConfirmRunState),
    NewDialog(NewDialogState),
    CaptureDialog(CaptureDialogState),
    TabNew(TabForm),
    TabRename(TabRenameState),
    ConfirmTabDelete { tab_id: String, tab_label: String },
    TabAssign(TabAssignState),
    TabMenu(TabMenuState),
}

#[derive(Debug, Clone)]
struct NewDialogState {
    id: String,
    name: String,
    desc: String,
    selected_tab: Option<String>,
    focus: DialogField,
}

#[derive(Debug, Clone)]
struct CaptureDialogState {
    id: String,
    name: String,
    desc: String,
    workspace: String,
    all_workspaces: bool,
    selected_tab: Option<String>,
    current_ws_hint: Option<String>,
    focus: CaptureField,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogField {
    Name,
    Desc,
    Id,
    Tab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureField {
    Name,
    Desc,
    Id,
    Workspace,
    AllWorkspaces,
    Tab,
}

impl CaptureField {
    fn next(self, all_workspaces: bool) -> Self {
        match self {
            Self::Name => Self::Desc,
            Self::Desc => Self::Id,
            Self::Id => {
                if all_workspaces {
                    Self::AllWorkspaces
                } else {
                    Self::Workspace
                }
            }
            Self::Workspace => Self::AllWorkspaces,
            Self::AllWorkspaces => Self::Tab,
            Self::Tab => Self::Name,
        }
    }

    fn prev(self, all_workspaces: bool) -> Self {
        match self {
            Self::Name => Self::Tab,
            Self::Desc => Self::Name,
            Self::Id => Self::Desc,
            Self::Workspace => Self::Id,
            Self::AllWorkspaces => {
                if all_workspaces {
                    Self::Id
                } else {
                    Self::Workspace
                }
            }
            Self::Tab => Self::AllWorkspaces,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabFormField {
    Id,
    Label,
    IncludeUnassigned,
}

#[derive(Debug, Clone)]
struct ConfirmRunState {
    id: String,
    workset_name: String,
    plan: crate::run::CleanupPlan,
}

#[derive(Debug, Clone)]
struct LastClick {
    idx: usize,
    at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarAction {
    Search,
    Preview,
    DryRun,
    Help,
    Validate,
    Settings,
    Run,
    Edit,
    New,
    Capture,
    Clone,
    Delete,
    MoveUp,
    MoveDown,
    Quit,
    TabAssign,
    TabMenu,
}

#[derive(Default, Debug, Clone)]
struct UiMeta {
    data_start_y: u16,
    list_width: u16,
    side_by_side: bool,
    page: usize,
    max_scroll: usize,
    visible_rows: usize,
    visible_offset: usize,
    toolbar_hits: Vec<ButtonHit>,
    tab_hits: Vec<TabHit>,
}

type ButtonHit = super::toolbar::ButtonHit<ToolbarAction>;

#[derive(Debug, Clone)]
struct NumericInput {
    buffer: String,
    last_input: Instant,
}

#[derive(Debug, Clone)]
struct TabForm {
    id: String,
    label: String,
    include_unassigned: bool,
    focus: TabFormField,
}

#[derive(Debug, Clone)]
struct TabRenameState {
    tab_id: String,
    label: String,
}

#[derive(Debug, Clone)]
struct TabAssignState {
    workset_id: String,
    cursor: usize,
    memberships: Vec<TabAssignRow>,
}

#[derive(Debug, Clone)]
struct TabAssignRow {
    tab_id: String,
    label: String,
    member: bool,
}

#[derive(Debug, Clone)]
struct TabMenuState {
    cursor: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabMenuItem {
    Add,
    Rename,
    Delete,
    MoveLeft,
    MoveRight,
    Exit,
}

const NUMERIC_INPUT_TIMEOUT_MS: u64 = 900;

impl HomeApp {
    fn new(cfg: AppConfig, config_path: PathBuf, initial_selected_id: Option<String>) -> Self {
        let mut app = Self {
            saved_cfg: cfg.clone(),
            cfg,
            config_path,
            state_path: default_state_path(),
            state: AppState::default(),
            table_state: TableState::default(),
            scroll: 0,
            preview: Default::default(),
            mode: Mode::Normal,
            message: None,
            last_click: None,
            hover_toolbar: None,
            hover_tab: None,
            numeric_input: None,
            tabs: Vec::new(),
            active_tab_idx: 0,
            tab_selected_ids: HashMap::new(),
            workset_tab_labels: HashMap::new(),
        };
        app.load_and_apply_tabs(initial_selected_id);
        app
    }

    /// Save pending changes. If the file was edited elsewhere, drop them, load the
    /// file and return `false`. Callers must stop there and keep any open dialog.
    fn save(&mut self) -> Result<bool> {
        if self.saved_cfg.matches_disk(&self.config_path)? {
            self.cfg.save(&self.config_path).with_context(|| {
                format!("failed to write config to {}", self.config_path.display())
            })?;
            self.saved_cfg = self.cfg.clone();
            return Ok(true);
        }

        // Rows still index the config from before the pending change.
        let selected = self
            .selected_global_index()
            .and_then(|idx| self.saved_cfg.worksets.get(idx))
            .map(|ws| ws.id.clone());
        let tab = self.current_tab_id().map(str::to_string);
        let message = match AppConfig::read_only(&self.config_path) {
            Ok(disk) => {
                self.saved_cfg = disk;
                "Config changed on disk and was reloaded. Try again."
            }
            Err(_) => "Not saved: the config on disk was changed and is invalid.",
        };
        self.cfg = self.saved_cfg.clone();
        self.apply_tabs(tab, selected);
        self.message = Some(message.into());
        Ok(false)
    }

    fn event_loop(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    ) -> Result<HomeExit> {
        let mut ui_meta = UiMeta::default();
        let mut redraw = true;
        loop {
            if redraw {
                terminal.draw(|f| {
                    ui_meta = self.draw(f);
                })?;
            }
            redraw = true;
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if let Some(exit) = self.handle_key(key, &ui_meta)? {
                        return Ok(exit);
                    }
                }
                Event::Mouse(mouse) => {
                    let before = (
                        self.hover_tab,
                        self.hover_toolbar,
                        self.table_state.selected(),
                    );
                    if let Some(exit) = self.handle_mouse(mouse, &ui_meta)? {
                        return Ok(exit);
                    }
                    if mouse.kind == MouseEventKind::Moved {
                        redraw = before
                            != (
                                self.hover_tab,
                                self.hover_toolbar,
                                self.table_state.selected(),
                            );
                    }
                }
                Event::Resize(_, _) => {}
                _ => redraw = false,
            }
        }
    }
}

impl Default for NewDialogState {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            desc: String::new(),
            selected_tab: None,
            focus: DialogField::Name,
        }
    }
}

fn cycle_dialog_tab(
    selected_tab: &mut Option<String>,
    tabs: &[crate::config::TabConfig],
    delta: isize,
) {
    if tabs.is_empty() {
        *selected_tab = None;
        return;
    }
    let options_len = tabs.len() + 1; // +1 for unassigned
    let current_idx = selected_tab
        .as_ref()
        .and_then(|id| tabs.iter().position(|t| t.id == *id))
        .map(|idx| idx + 1)
        .unwrap_or(0);
    let mut next = (current_idx as isize + delta).rem_euclid(options_len as isize);
    if next < 0 {
        next += options_len as isize;
    }
    let next = next as usize;
    *selected_tab = if next == 0 {
        None
    } else {
        tabs.get(next - 1).map(|t| t.id.clone())
    };
}
