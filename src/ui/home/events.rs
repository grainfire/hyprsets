use std::time::Instant;

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};

use crate::run::CleanPolicy;

use super::{
    CaptureField, DialogField, HomeApp, HomeExit, LastClick, Mode, TabFormField, TabHitKind,
    TabMenuItem, ToolbarAction, UiMeta, cycle_dialog_tab,
};

impl HomeApp {
    pub(super) fn handle_key(&mut self, key: KeyEvent, ui: &UiMeta) -> Result<Option<HomeExit>> {
        if self.handle_tool_key(key.code, ui) {
            return Ok(None);
        }
        match self.mode.clone() {
            Mode::Search(_) | Mode::Report(_) | Mode::Settings(_) | Mode::Preview => unreachable!(),
            Mode::Normal => self.handle_key_normal(key, ui),
            Mode::ConfirmDelete { idx } => {
                match key.code {
                    KeyCode::Char('y') => {
                        self.mode = Mode::Normal;
                        self.delete_at(idx)?;
                    }
                    KeyCode::Char('n') | KeyCode::Esc => {
                        self.mode = Mode::Normal;
                        self.message = Some("Deletion cancelled".into());
                    }
                    _ => {}
                }
                Ok(None)
            }
            Mode::ConfirmRun(state) => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    self.mode = Mode::Normal;
                    Ok(Some(HomeExit::Run {
                        id: state.id,
                        clean_policy: CleanPolicy::Clean,
                        approved: Some(state.plan),
                    }))
                }
                KeyCode::Char('k') | KeyCode::Char('K') => {
                    self.mode = Mode::Normal;
                    Ok(Some(HomeExit::Run {
                        id: state.id,
                        clean_policy: CleanPolicy::Keep,
                        approved: None,
                    }))
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.mode = Mode::Normal;
                    self.message = Some("Launch cancelled".into());
                    Ok(None)
                }
                _ => Ok(None),
            },
            Mode::NewDialog(_) => self.handle_key_new_dialog(key),
            Mode::CaptureDialog(_) => self.handle_key_capture_dialog(key),
            Mode::TabNew(_) => self.handle_key_tab_new(key),
            Mode::TabRename(_) => self.handle_key_tab_rename(key),
            Mode::ConfirmTabDelete { tab_id, .. } => {
                match key.code {
                    KeyCode::Char('y') => {
                        self.mode = Mode::Normal;
                        self.delete_tab(&tab_id)?;
                    }
                    KeyCode::Char('n') | KeyCode::Esc => {
                        self.mode = Mode::Normal;
                        self.message = Some("Tab deletion cancelled".into());
                    }
                    _ => {}
                }
                Ok(None)
            }
            Mode::TabAssign(_) => self.handle_key_tab_assign(key),
            Mode::TabMenu(_) => self.handle_key_tab_menu(key),
        }
    }

    fn handle_key_normal(&mut self, key: KeyEvent, ui: &UiMeta) -> Result<Option<HomeExit>> {
        self.reset_numeric_input_if_stale();

        match key.code {
            KeyCode::Char('[' | ']') if ui.side_by_side && !self.preview.hidden => {
                self.step_preview(key.code == KeyCode::Char(']'))
            }
            KeyCode::Char(ch @ ('/' | 'p' | 'r' | '?' | 'V' | 'E')) => self.open_tool(ch, ui),
            KeyCode::Char('q') | KeyCode::Esc => return Ok(Some(HomeExit::Quit)),
            KeyCode::Enter => {
                return self.begin_run_selected();
            }
            KeyCode::Char('e') => {
                if let Some(id) = self.current_id() {
                    return Ok(Some(HomeExit::Edit(id)));
                }
            }
            KeyCode::Char(ch @ '0'..='9') => {
                self.handle_numeric_selection(ch, ui.visible_rows);
            }
            KeyCode::Char('n') => {
                self.start_new_dialog()?;
                return Ok(None);
            }
            KeyCode::Char('s') => {
                self.start_capture_dialog()?;
                return Ok(None);
            }
            KeyCode::Char('c') => {
                self.clone_selected()?;
            }
            KeyCode::Char('d') => {
                if let Some(idx) = self.table_state.selected() {
                    self.mode = Mode::ConfirmDelete { idx };
                }
            }
            KeyCode::Char('a') => {
                self.start_tab_assign()?;
            }
            KeyCode::Char('t') => {
                self.start_tab_menu()?;
            }
            KeyCode::Left => self.move_tab(-1)?,
            KeyCode::Right => self.move_tab(1)?,
            KeyCode::Tab => self.move_tab(1)?,
            KeyCode::BackTab => self.move_tab(-1)?,
            KeyCode::Up => self.move_selection(-1, ui.visible_rows),
            KeyCode::Down => self.move_selection(1, ui.visible_rows),
            KeyCode::Char('k') => self.move_selection(-1, ui.visible_rows),
            KeyCode::Char('j') => self.move_selection(1, ui.visible_rows),
            KeyCode::Char('K') => self.move_workset(-1, ui.visible_rows)?,
            KeyCode::Char('J') => self.move_workset(1, ui.visible_rows)?,
            KeyCode::PageUp => self.move_selection(-(ui.visible_rows as isize), ui.visible_rows),
            KeyCode::PageDown => self.move_selection(ui.visible_rows as isize, ui.visible_rows),
            KeyCode::Home => self.select_index(0, ui.visible_rows),
            KeyCode::End if self.current_tab_len() > 0 => {
                self.select_index(self.current_tab_len() - 1, ui.visible_rows);
            }
            _ => {}
        }
        Ok(None)
    }

    fn handle_key_new_dialog(&mut self, key: KeyEvent) -> Result<Option<HomeExit>> {
        let tabs_snapshot = self.cfg.tabs.clone();
        let Mode::NewDialog(ref mut form) = self.mode else {
            return Ok(None);
        };

        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.hide_cursor()?;
                self.message = Some("Creation cancelled".into());
            }
            KeyCode::Tab => {
                form.focus = match form.focus {
                    DialogField::Name => DialogField::Desc,
                    DialogField::Desc => DialogField::Id,
                    DialogField::Id => DialogField::Tab,
                    DialogField::Tab => DialogField::Name,
                };
            }
            KeyCode::BackTab => {
                form.focus = match form.focus {
                    DialogField::Name => DialogField::Tab,
                    DialogField::Desc => DialogField::Name,
                    DialogField::Id => DialogField::Desc,
                    DialogField::Tab => DialogField::Id,
                };
            }
            KeyCode::Backspace => match form.focus {
                DialogField::Id => {
                    form.id.pop();
                }
                DialogField::Name => {
                    form.name.pop();
                }
                DialogField::Desc => {
                    form.desc.pop();
                }
                DialogField::Tab => {}
            },
            KeyCode::Enter => {
                let form_clone = form.clone();
                if self.create_new(&form_clone)? {
                    self.mode = Mode::Normal;
                    self.hide_cursor()?;
                }
            }
            KeyCode::Char(ch) => match form.focus {
                DialogField::Id => form.id.push(ch),
                DialogField::Name => form.name.push(ch),
                DialogField::Desc => form.desc.push(ch),
                DialogField::Tab => {
                    if matches!(ch, ' ' | 'l' | 'L' | 'h' | 'H') {
                        let delta = if matches!(ch, 'h' | 'H') { -1 } else { 1 };
                        cycle_dialog_tab(&mut form.selected_tab, &tabs_snapshot, delta);
                    }
                }
            },
            KeyCode::Left if form.focus == DialogField::Tab => {
                cycle_dialog_tab(&mut form.selected_tab, &tabs_snapshot, -1);
            }
            KeyCode::Right if form.focus == DialogField::Tab => {
                cycle_dialog_tab(&mut form.selected_tab, &tabs_snapshot, 1);
            }
            _ => {}
        }
        Ok(None)
    }

    pub(super) fn handle_key_capture_dialog(&mut self, key: KeyEvent) -> Result<Option<HomeExit>> {
        let tabs_snapshot = self.cfg.tabs.clone();
        let Mode::CaptureDialog(ref mut form) = self.mode else {
            return Ok(None);
        };

        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.hide_cursor()?;
                self.message = Some("Capture cancelled".into());
            }
            KeyCode::Tab => {
                form.focus = form.focus.next(form.all_workspaces);
            }
            KeyCode::BackTab => {
                form.focus = form.focus.prev(form.all_workspaces);
            }
            KeyCode::Backspace => match form.focus {
                CaptureField::Name => {
                    form.name.pop();
                }
                CaptureField::Desc => {
                    form.desc.pop();
                }
                CaptureField::Id => {
                    form.id.pop();
                }
                CaptureField::Workspace => {
                    form.workspace.pop();
                }
                CaptureField::AllWorkspaces | CaptureField::Tab => {}
            },
            KeyCode::Enter => {
                let form_clone = form.clone();
                if self.capture_from_dialog(&form_clone)? {
                    self.mode = Mode::Normal;
                    self.hide_cursor()?;
                }
            }
            KeyCode::Char(ch) => match form.focus {
                CaptureField::Name => form.name.push(ch),
                CaptureField::Desc => form.desc.push(ch),
                CaptureField::Id => form.id.push(ch),
                CaptureField::Workspace => form.workspace.push(ch),
                CaptureField::AllWorkspaces => {
                    if ch == ' ' {
                        form.all_workspaces = !form.all_workspaces;
                    }
                }
                CaptureField::Tab => {
                    if matches!(ch, ' ' | 'l' | 'L' | 'h' | 'H') {
                        let delta = if matches!(ch, 'h' | 'H') { -1 } else { 1 };
                        cycle_dialog_tab(&mut form.selected_tab, &tabs_snapshot, delta);
                    }
                }
            },
            KeyCode::Left => match form.focus {
                CaptureField::Tab => {
                    cycle_dialog_tab(&mut form.selected_tab, &tabs_snapshot, -1);
                }
                CaptureField::AllWorkspaces => {
                    form.all_workspaces = !form.all_workspaces;
                }
                _ => {}
            },
            KeyCode::Right => match form.focus {
                CaptureField::Tab => {
                    cycle_dialog_tab(&mut form.selected_tab, &tabs_snapshot, 1);
                }
                CaptureField::AllWorkspaces => {
                    form.all_workspaces = !form.all_workspaces;
                }
                _ => {}
            },
            _ => {}
        }
        Ok(None)
    }

    fn handle_key_tab_new(&mut self, key: KeyEvent) -> Result<Option<HomeExit>> {
        let Mode::TabNew(ref mut form) = self.mode else {
            return Ok(None);
        };
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.hide_cursor()?;
                self.message = Some("Tab creation cancelled".into());
            }
            KeyCode::Tab => {
                form.focus = match form.focus {
                    TabFormField::Id => TabFormField::Label,
                    TabFormField::Label => TabFormField::IncludeUnassigned,
                    TabFormField::IncludeUnassigned => TabFormField::Id,
                };
            }
            KeyCode::BackTab => {
                form.focus = match form.focus {
                    TabFormField::Id => TabFormField::IncludeUnassigned,
                    TabFormField::Label => TabFormField::Id,
                    TabFormField::IncludeUnassigned => TabFormField::Label,
                };
            }
            KeyCode::Backspace => match form.focus {
                TabFormField::Id => {
                    form.id.pop();
                }
                TabFormField::Label => {
                    form.label.pop();
                }
                TabFormField::IncludeUnassigned => {}
            },
            KeyCode::Enter => {
                let form_clone = form.clone();
                if self.create_tab(&form_clone)? {
                    self.mode = Mode::Normal;
                    self.hide_cursor()?;
                }
            }
            KeyCode::Char(ch) => match form.focus {
                TabFormField::Id => form.id.push(ch),
                TabFormField::Label => form.label.push(ch),
                TabFormField::IncludeUnassigned => {
                    if ch == ' ' {
                        form.include_unassigned = !form.include_unassigned;
                    }
                }
            },
            _ => {}
        }
        Ok(None)
    }

    fn handle_key_tab_rename(&mut self, key: KeyEvent) -> Result<Option<HomeExit>> {
        let Mode::TabRename(ref mut form) = self.mode else {
            return Ok(None);
        };
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.hide_cursor()?;
                self.message = Some("Tab rename cancelled".into());
            }
            KeyCode::Backspace => {
                form.label.pop();
            }
            KeyCode::Enter => {
                let form_clone = form.clone();
                if self.rename_tab(&form_clone)? {
                    self.mode = Mode::Normal;
                    self.hide_cursor()?;
                }
            }
            KeyCode::Char(ch) => form.label.push(ch),
            _ => {}
        }
        Ok(None)
    }

    fn handle_key_tab_assign(&mut self, key: KeyEvent) -> Result<Option<HomeExit>> {
        let Mode::TabAssign(ref mut state) = self.mode else {
            return Ok(None);
        };
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.message = Some("Tab assignment cancelled".into());
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if state.cursor > 0 {
                    state.cursor -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if state.cursor + 1 < state.memberships.len() {
                    state.cursor += 1;
                }
            }
            KeyCode::Char(' ') | KeyCode::Char('x') => {
                let already_member = state
                    .memberships
                    .get(state.cursor)
                    .map(|row| row.member)
                    .unwrap_or(false);
                if already_member {
                    if let Some(row) = state.memberships.get_mut(state.cursor) {
                        row.member = false;
                    }
                } else {
                    for entry in state.memberships.iter_mut() {
                        entry.member = false;
                    }
                    if let Some(row) = state.memberships.get_mut(state.cursor) {
                        row.member = true;
                    }
                }
            }
            KeyCode::Enter => {
                let state_clone = state.clone();
                self.apply_tab_assignment(&state_clone)?;
                self.mode = Mode::Normal;
            }
            _ => {}
        }
        Ok(None)
    }

    fn handle_key_tab_menu(&mut self, key: KeyEvent) -> Result<Option<HomeExit>> {
        let Mode::TabMenu(ref mut state) = self.mode else {
            return Ok(None);
        };
        let items = [
            TabMenuItem::Add,
            TabMenuItem::Rename,
            TabMenuItem::Delete,
            TabMenuItem::MoveLeft,
            TabMenuItem::MoveRight,
            TabMenuItem::Exit,
        ];
        match key.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                self.message = Some("Tab menu closed".into());
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if state.cursor > 0 {
                    state.cursor -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if state.cursor + 1 < items.len() {
                    state.cursor += 1;
                }
            }
            KeyCode::Enter => match items.get(state.cursor).copied() {
                Some(TabMenuItem::Add) => {
                    self.mode = Mode::Normal;
                    self.start_tab_new()?;
                }
                Some(TabMenuItem::Rename) => {
                    self.mode = Mode::Normal;
                    self.start_tab_rename()?;
                }
                Some(TabMenuItem::Delete) => {
                    self.mode = Mode::Normal;
                    self.start_tab_delete()?;
                }
                Some(TabMenuItem::MoveLeft) => {
                    self.move_active_tab(-1)?;
                }
                Some(TabMenuItem::MoveRight) => {
                    self.move_active_tab(1)?;
                }
                Some(TabMenuItem::Exit) | None => {
                    self.mode = Mode::Normal;
                }
            },
            _ => {}
        }
        Ok(None)
    }

    pub(super) fn handle_mouse(
        &mut self,
        mouse: MouseEvent,
        ui: &UiMeta,
    ) -> Result<Option<HomeExit>> {
        if matches!(self.mode, Mode::Report(_) | Mode::Search(_)) {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    self.handle_tool_key(KeyCode::Up, ui);
                }
                MouseEventKind::ScrollDown => {
                    self.handle_tool_key(KeyCode::Down, ui);
                }
                _ => {}
            }
            return Ok(None);
        }
        if !matches!(self.mode, Mode::Normal) {
            return Ok(None);
        }

        if mouse.column >= ui.list_width
            && mouse.row >= ui.data_start_y.saturating_sub(1)
            && mouse.row < ui.data_start_y.saturating_add(ui.visible_rows as u16)
        {
            return Ok(None);
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.move_selection(-1, ui.visible_rows);
            }
            MouseEventKind::ScrollDown => {
                self.move_selection(1, ui.visible_rows);
            }
            MouseEventKind::Moved => {
                let tab_hit = self.hit_tab(mouse.column, mouse.row, ui);
                self.hover_tab = tab_hit;

                if let Some(idx) = self.row_from_y(mouse.row, ui)
                    && self.table_state.selected() != Some(idx)
                {
                    self.select_index(idx, ui.visible_rows);
                }
                let hit = self.hit_toolbar(mouse.column, mouse.row, ui);
                if hit != self.hover_toolbar {
                    self.hover_toolbar = hit;
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(tab_target) = self.hit_tab(mouse.column, mouse.row, ui) {
                    match tab_target {
                        TabHitKind::Tab(idx) => {
                            self.switch_tab(idx)?;
                        }
                        TabHitKind::AddButton => {
                            self.start_tab_new()?;
                        }
                    }
                } else if let Some(idx) = self.row_from_y(mouse.row, ui) {
                    let double = self.is_double_click(idx);
                    self.select_index(idx, ui.visible_rows);
                    if double {
                        return self.begin_run_selected();
                    }
                    self.last_click = Some(LastClick {
                        idx,
                        at: Instant::now(),
                    });
                } else if let Some(action) = self.hit_toolbar(mouse.column, mouse.row, ui) {
                    self.hover_toolbar = Some(action);
                    return self.trigger_toolbar(action, ui);
                } else {
                    self.hover_toolbar = None;
                }
            }
            _ => {}
        }
        Ok(None)
    }

    fn trigger_toolbar(&mut self, action: ToolbarAction, ui: &UiMeta) -> Result<Option<HomeExit>> {
        let visible_rows = ui.visible_rows;
        match action {
            ToolbarAction::Search => self.open_tool('/', ui),
            ToolbarAction::Preview => self.open_tool('p', ui),
            ToolbarAction::DryRun => self.open_tool('r', ui),
            ToolbarAction::Help => self.open_tool('?', ui),
            ToolbarAction::Validate => self.open_tool('V', ui),
            ToolbarAction::Settings => self.open_tool('E', ui),
            ToolbarAction::Run => {
                return self.begin_run_selected();
            }
            ToolbarAction::Edit => {
                if let Some(id) = self.current_id() {
                    return Ok(Some(HomeExit::Edit(id)));
                }
            }
            ToolbarAction::New => {
                self.start_new_dialog()?;
            }
            ToolbarAction::Capture => {
                self.start_capture_dialog()?;
            }
            ToolbarAction::Clone => {
                self.clone_selected()?;
            }
            ToolbarAction::MoveUp => self.move_workset(-1, visible_rows)?,
            ToolbarAction::MoveDown => self.move_workset(1, visible_rows)?,
            ToolbarAction::Delete => {
                if let Some(idx) = self.table_state.selected() {
                    self.mode = Mode::ConfirmDelete { idx };
                }
            }
            ToolbarAction::TabAssign => {
                self.start_tab_assign()?;
            }
            ToolbarAction::TabMenu => {
                self.start_tab_menu()?;
            }
            ToolbarAction::Quit => return Ok(Some(HomeExit::Quit)),
        }
        self.ensure_offset(visible_rows);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::widgets::TableState;

    use super::*;
    use crate::{
        config::{AppConfig, TabConfig, Workset},
        state::AppState,
        ui::home::{CaptureDialogState, actions_worksets::apply_capture_name_fallback},
    };

    fn sample_workset(id: &str) -> Workset {
        Workset {
            id: id.to_string(),
            name: format!("Workset {id}"),
            desc: String::new(),
            workspace: Some("3".into()),
            monitor: None,
            commands: vec![],
            cwd: None,
            env: Default::default(),
            layout: None,
            workspaces: Vec::new(),
            reuse: false,
            silent: false,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn test_app_with_capture_dialog(
        worksets: Vec<Workset>,
        tabs: Vec<TabConfig>,
        dialog: CaptureDialogState,
    ) -> HomeApp {
        let cfg = AppConfig {
            unknown_keys: Vec::new(),
            version: 2,
            default_tab: None,
            show_all_tab: None,
            all_tab_position: None,
            tabs,
            worksets,
        };
        HomeApp {
            saved_cfg: cfg.clone(),
            cfg,
            config_path: PathBuf::new(),
            state_path: PathBuf::new(),
            state: AppState::default(),
            table_state: TableState::default(),
            scroll: 0,
            preview: Default::default(),
            mode: Mode::CaptureDialog(dialog),
            message: None,
            last_click: None,
            hover_toolbar: None,
            hover_tab: None,
            numeric_input: None,
            tabs: Vec::new(),
            active_tab_idx: 0,
            tab_selected_ids: Default::default(),
            workset_tab_labels: Default::default(),
        }
    }

    fn default_capture_dialog() -> CaptureDialogState {
        CaptureDialogState {
            id: "ws-new".into(),
            name: String::new(),
            desc: String::new(),
            workspace: String::new(),
            all_workspaces: false,
            selected_tab: None,
            current_ws_hint: Some("3".into()),
            focus: CaptureField::Name,
        }
    }

    #[test]
    fn capture_dialog_tab_and_backtab_cycle_and_skip_workspace_when_all_enabled() {
        let mut app = test_app_with_capture_dialog(vec![], vec![], default_capture_dialog());

        let expected_forward = [
            CaptureField::Desc,
            CaptureField::Id,
            CaptureField::Workspace,
            CaptureField::AllWorkspaces,
            CaptureField::Tab,
            CaptureField::Name,
        ];
        for expected in expected_forward {
            app.handle_key_capture_dialog(key(KeyCode::Tab)).unwrap();
            let Mode::CaptureDialog(ref form) = app.mode else {
                panic!("expected CaptureDialog");
            };
            assert_eq!(form.focus, expected);
        }

        // Move to AllWorkspaces and toggle on with Space
        for _ in 0..4 {
            app.handle_key_capture_dialog(key(KeyCode::Tab)).unwrap();
        }
        app.handle_key_capture_dialog(key(KeyCode::Char(' ')))
            .unwrap();
        {
            let Mode::CaptureDialog(ref form) = app.mode else {
                panic!("expected CaptureDialog");
            };
            assert!(form.all_workspaces);
            assert_eq!(form.focus, CaptureField::AllWorkspaces);
        }

        // BackTab from AllWorkspaces should skip Workspace and land on Id
        app.handle_key_capture_dialog(key(KeyCode::BackTab))
            .unwrap();
        {
            let Mode::CaptureDialog(ref form) = app.mode else {
                panic!("expected CaptureDialog");
            };
            assert_eq!(form.focus, CaptureField::Id);
        }

        // Tab from Id should skip Workspace and land on AllWorkspaces
        app.handle_key_capture_dialog(key(KeyCode::Tab)).unwrap();
        {
            let Mode::CaptureDialog(ref form) = app.mode else {
                panic!("expected CaptureDialog");
            };
            assert_eq!(form.focus, CaptureField::AllWorkspaces);
        }
    }

    #[test]
    fn capture_dialog_cycles_tabs_with_left_right_and_space() {
        let tabs = vec![
            TabConfig {
                id: "dev".into(),
                label: "Dev".into(),
                worksets: vec![],
                include_unassigned: false,
            },
            TabConfig {
                id: "comms".into(),
                label: "Comms".into(),
                worksets: vec![],
                include_unassigned: false,
            },
        ];
        let mut dialog = default_capture_dialog();
        dialog.focus = CaptureField::Tab;
        let mut app = test_app_with_capture_dialog(vec![], tabs, dialog);

        app.handle_key_capture_dialog(key(KeyCode::Right)).unwrap();
        let Mode::CaptureDialog(ref form) = app.mode else {
            panic!("expected CaptureDialog");
        };
        assert_eq!(form.selected_tab.as_deref(), Some("dev"));

        app.handle_key_capture_dialog(key(KeyCode::Char(' ')))
            .unwrap();
        let Mode::CaptureDialog(ref form) = app.mode else {
            panic!("expected CaptureDialog");
        };
        assert_eq!(form.selected_tab.as_deref(), Some("comms"));

        app.handle_key_capture_dialog(key(KeyCode::Left)).unwrap();
        let Mode::CaptureDialog(ref form) = app.mode else {
            panic!("expected CaptureDialog");
        };
        assert_eq!(form.selected_tab.as_deref(), Some("dev"));

        app.handle_key_capture_dialog(key(KeyCode::Left)).unwrap();
        let Mode::CaptureDialog(ref form) = app.mode else {
            panic!("expected CaptureDialog");
        };
        assert_eq!(form.selected_tab, None);
    }

    #[test]
    fn capture_dialog_esc_cancels_cleanly() {
        let mut app = test_app_with_capture_dialog(vec![], vec![], default_capture_dialog());
        app.handle_key_capture_dialog(key(KeyCode::Esc)).unwrap();
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(app.message.as_deref(), Some("Capture cancelled"));
    }

    #[test]
    fn capture_dialog_rejects_duplicate_and_empty_ids() {
        let mut dup_dialog = default_capture_dialog();
        dup_dialog.id = "existing-id".into();
        let mut app =
            test_app_with_capture_dialog(vec![sample_workset("existing-id")], vec![], dup_dialog);
        app.handle_key_capture_dialog(key(KeyCode::Enter)).unwrap();
        assert!(matches!(app.mode, Mode::CaptureDialog(_)));
        assert_eq!(app.message.as_deref(), Some("ID already exists"));

        let mut empty_dialog = default_capture_dialog();
        empty_dialog.id = "   ".into();
        let mut app = test_app_with_capture_dialog(vec![], vec![], empty_dialog);
        app.handle_key_capture_dialog(key(KeyCode::Enter)).unwrap();
        assert!(matches!(app.mode, Mode::CaptureDialog(_)));
        assert_eq!(app.message.as_deref(), Some("Please enter an id"));
    }

    #[test]
    fn capture_name_fallback_handles_blank_and_explicit_names() {
        let mut ws = sample_workset("ws-1");
        ws.workspace = Some("name:dev".into());
        apply_capture_name_fallback(&mut ws, "", false);
        assert_eq!(ws.name, "Workspace name:dev");

        let mut ws_no_target = sample_workset("ws-2");
        ws_no_target.workspace = None;
        apply_capture_name_fallback(&mut ws_no_target, "   ", false);
        assert_eq!(ws_no_target.name, "ws-2");

        let mut ws_all = sample_workset("ws-all");
        ws_all.workspace = None;
        apply_capture_name_fallback(&mut ws_all, "", true);
        assert_eq!(ws_all.name, "All Workspaces");

        let mut ws_named = sample_workset("ws-3");
        ws_named.name = "My Custom Name".into();
        apply_capture_name_fallback(&mut ws_named, "My Custom Name", false);
        assert_eq!(ws_named.name, "My Custom Name");
    }

    #[test]
    fn confirm_run_handles_clean_keep_and_cancel() {
        use crate::ui::home::ConfirmRunState;

        let make_app = || {
            let mut app = test_app_with_capture_dialog(vec![], vec![], default_capture_dialog());
            app.mode = Mode::ConfirmRun(ConfirmRunState {
                id: "ws-dev".into(),
                workset_name: "Dev".into(),
                plan: Default::default(),
            });
            app
        };

        let mut app_clean = make_app();
        let res_clean = app_clean
            .handle_key(key(KeyCode::Char('y')), &UiMeta::default())
            .unwrap();
        assert!(matches!(
            res_clean,
            Some(HomeExit::Run { ref id, clean_policy: CleanPolicy::Clean,approved:Some(_) }) if id == "ws-dev"
        ));
        assert!(matches!(app_clean.mode, Mode::Normal));

        let mut app_keep = make_app();
        let res_keep = app_keep
            .handle_key(key(KeyCode::Char('k')), &UiMeta::default())
            .unwrap();
        assert!(matches!(
            res_keep,
            Some(HomeExit::Run { ref id, clean_policy: CleanPolicy::Keep,approved:None }) if id == "ws-dev"
        ));
        assert!(matches!(app_keep.mode, Mode::Normal));

        for cancel_key in [KeyCode::Char('n'), KeyCode::Esc] {
            let mut app_cancel = make_app();
            let res_cancel = app_cancel
                .handle_key(key(cancel_key), &UiMeta::default())
                .unwrap();
            assert!(res_cancel.is_none());
            assert!(matches!(app_cancel.mode, Mode::Normal));
            assert_eq!(app_cancel.message.as_deref(), Some("Launch cancelled"));
        }
    }
    fn home_fixture() -> HomeApp {
        let mut meeting = sample_workset("meet");
        meeting.name = "Meeting".into();
        meeting.commands = vec!["true".into()];
        let mut mail = sample_workset("inbox");
        mail.name = "Email".into();
        mail.desc = "Outlook".into();
        mail.commands = vec!["true".into()];
        let mut app =
            test_app_with_capture_dialog(vec![meeting, mail], vec![], default_capture_dialog());
        app.tabs = app.build_tabs().0;
        app.mode = Mode::Normal;
        app.table_state.select(Some(0));
        app
    }

    fn screen(app: &mut HomeApp, width: u16, height: u16) -> (UiMeta, String) {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        let mut meta = UiMeta::default();
        let frame = terminal.draw(|f| meta = app.draw(f)).unwrap();
        let text = frame
            .buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        (meta, text)
    }

    #[test]
    fn launch_errors_and_unknown_settings_are_shown_on_the_home_screen() {
        let mut app = home_fixture();
        app.cfg.unknown_keys = vec!["unknown setting 'resue' in workset 'meet'".into()];
        app.show_startup_problems(None);
        assert!(screen(&mut app, 120, 24).1.contains("'resue'"));
        app.show_startup_problems(Some("2 window(s) did not appear".into()));
        let (_, text) = screen(&mut app, 120, 24);
        assert!(text.contains("Launch failed") && text.contains("2 window(s) did not appear"));

        // A launch that cannot be planned reports the reason and stays open.
        let mut app = home_fixture();
        let mut broken = app.cfg.worksets[0].clone();
        let layout = "type='leaf'\nslot_id=1\ncommand='true'\nwidth=5";
        broken.layout = Some(toml::from_str(layout).unwrap());
        assert!(app.begin_run(broken).unwrap().is_none());
        assert!(screen(&mut app, 120, 24).1.contains("Launch failed"));
    }

    #[test]
    fn fuzzy_search_jumps_without_launching_and_escape_preserves_selection() {
        let mut app = home_fixture();
        let (ui, _) = screen(&mut app, 40, 12);
        for ch in "/EML".chars() {
            assert!(
                app.handle_key(key(KeyCode::Char(ch)), &ui)
                    .unwrap()
                    .is_none()
            );
        }
        let (_, text) = screen(&mut app, 40, 12);
        assert!(text.contains("Email") && !text.contains("Meeting"));
        assert!(app.handle_key(key(KeyCode::Enter), &ui).unwrap().is_none());
        assert_eq!(app.current_id().as_deref(), Some("inbox"));
        for ch in "/mtg".chars() {
            app.handle_key(key(KeyCode::Char(ch)), &ui).unwrap();
        }
        app.handle_key(key(KeyCode::Esc), &ui).unwrap();
        assert_eq!(app.current_id().as_deref(), Some("inbox"));
        for ch in "/zzzz".chars() {
            app.handle_key(key(KeyCode::Char(ch)), &ui).unwrap();
        }
        app.handle_key(key(KeyCode::Enter), &ui).unwrap();
        assert!(screen(&mut app, 40, 12).1.contains("No matches"));
    }

    #[test]
    fn preview_resizes_cycles_and_ignores_clicks_over_the_layout() {
        use crate::config::WorkspaceEntry;
        let mut app = home_fixture();
        app.cfg.worksets[0].workspaces = vec![
            WorkspaceEntry {
                workspace: Some("11".into()),
                commands: vec!["one".into()],
                ..Default::default()
            },
            WorkspaceEntry {
                workspace: Some("name:desk".into()),
                commands: vec!["two".into()],
                ..Default::default()
            },
        ];
        let (ui, text) = screen(&mut app, 110, 20);
        assert!(text.contains("Workspace 11"));
        for _ in 0..2 {
            let click = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: ui.list_width + 1,
                row: ui.data_start_y + 1,
                modifiers: KeyModifiers::NONE,
            };
            assert!(app.handle_mouse(click, &ui).unwrap().is_none());
        }
        assert_eq!(app.current_id().as_deref(), Some("meet"));
        app.handle_key(key(KeyCode::Char(']')), &ui).unwrap();
        assert!(screen(&mut app, 110, 20).1.contains("Workspace name:desk"));
        let (narrow, text) = screen(&mut app, 36, 12);
        assert!(!text.contains("Workspace name:desk") && text.contains("[? Help]"));
        app.handle_key(key(KeyCode::Char('p')), &narrow).unwrap();
        assert!(screen(&mut app, 36, 12).1.contains("Workspace name:desk"));
        app.handle_key(key(KeyCode::Esc), &narrow).unwrap();
        app.handle_key(key(KeyCode::Char('p')), &ui).unwrap();
        assert!(!screen(&mut app, 110, 20).1.contains("Workspace name:desk"));
    }

    #[test]
    fn help_scrolls_to_last_line_and_survives_resize() {
        let mut app = home_fixture();
        app.open_tool('?', &UiMeta::default());
        let (ui, text) = screen(&mut app, 32, 10);
        assert!(text.contains("WORKSETS") && ui.max_scroll > 0);
        app.handle_key(key(KeyCode::End), &ui).unwrap();
        assert!(screen(&mut app, 32, 10).1.contains("Return home"));
        let (wide, _) = screen(&mut app, 115, 40);
        app.handle_key(key(KeyCode::Home), &wide).unwrap();
        assert!(screen(&mut app, 115, 40).1.contains("WORKSETS"));
    }

    #[test]
    fn validation_is_read_only_and_settings_save_only_on_enter() {
        use crate::config::WorkspaceEntry;
        use std::fs;
        let mut app = home_fixture();
        let dir = std::env::temp_dir().join(format!("hyprsets-tools-{}", rand::random::<u64>()));
        app.config_path = dir.join("test.toml");
        app.cfg.worksets[0].workspaces = vec![
            WorkspaceEntry {
                commands: vec!["true".into()],
                ..Default::default()
            };
            2
        ];
        app.cfg.save(&app.config_path).unwrap();
        let original = fs::read(&app.config_path).unwrap();
        let ui = UiMeta::default();
        app.open_tool('V', &ui);
        assert!(screen(&mut app, 60, 14).1.contains("Valid configuration"));
        app.handle_tool_key(KeyCode::Esc, &ui);
        app.open_tool('E', &ui);
        app.handle_tool_key(KeyCode::Char(' '), &ui);
        app.handle_tool_key(KeyCode::Esc, &ui);
        assert!(!app.cfg.worksets[0].reuse);
        assert_eq!(fs::read(&app.config_path).unwrap(), original);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        app.open_tool('E', &ui);
        for code in [
            KeyCode::Char(' '),
            KeyCode::Tab,
            KeyCode::Char(' '),
            KeyCode::Tab,
            KeyCode::Right,
        ] {
            app.handle_tool_key(code, &ui);
        }
        for ch in "DP-2".chars() {
            app.handle_tool_key(KeyCode::Char(ch), &ui);
        }
        app.handle_tool_key(KeyCode::Enter, &ui);
        let saved = AppConfig::read_only(&app.config_path).unwrap();
        assert!(saved.worksets[0].reuse && saved.worksets[0].silent);
        assert_eq!(
            saved.worksets[0].workspaces[1].monitor.as_deref(),
            Some("DP-2")
        );
        assert!(saved.worksets[0].workspaces[0].monitor.is_none());
        assert!(!saved.worksets[1].reuse);
        app.open_tool('E', &ui);
        fs::write(&app.config_path, &original).unwrap();
        app.handle_tool_key(KeyCode::Enter, &ui);
        assert!(screen(&mut app, 80, 16).1.contains("changed on disk"));
        assert_eq!(fs::read(&app.config_path).unwrap(), original);
        fs::remove_dir_all(dir).unwrap();
    }

    /// A home screen whose config was saved to a temp dir and then edited elsewhere.
    fn externally_edited_fixture() -> (HomeApp, std::path::PathBuf) {
        let mut app = home_fixture();
        let dir = std::env::temp_dir().join(format!("hyprsets-home-{}", rand::random::<u64>()));
        app.config_path = dir.join("test.toml");
        app.state_path = dir.join("state.toml");
        app.cfg.tabs = vec![TabConfig {
            id: "work".into(),
            label: "Work".into(),
            worksets: vec!["inbox".into()],
            include_unassigned: false,
        }];
        app.saved_cfg = app.cfg.clone();
        app.tabs = app.build_tabs().0;
        app.cfg.save(&app.config_path).unwrap();

        let mut external = app.cfg.clone();
        external.worksets[1].name = "Renamed elsewhere".into();
        external.worksets.insert(0, sample_workset("external"));
        external.save(&app.config_path).unwrap();
        (app, dir)
    }

    #[test]
    fn home_edits_never_overwrite_changes_made_elsewhere() {
        type Edit = fn(&mut HomeApp);
        let edits: [(&str, Edit); 7] = [
            ("delete", |app| {
                let ui = UiMeta::default();
                app.handle_key(key(KeyCode::Char('d')), &ui).unwrap();
                app.handle_key(key(KeyCode::Char('y')), &ui).unwrap();
            }),
            ("duplicate", |app| app.clone_selected().unwrap()),
            ("reorder", |app| app.move_workset(1, 10).unwrap()),
            ("rename tab", |app| {
                let form = super::super::TabRenameState {
                    tab_id: "work".into(),
                    label: "Mine".into(),
                };
                assert!(!app.rename_tab(&form).unwrap());
            }),
            ("create tab", |app| {
                let form = super::super::TabForm {
                    id: "mine".into(),
                    label: "Mine".into(),
                    include_unassigned: false,
                    focus: TabFormField::Label,
                };
                assert!(!app.create_tab(&form).unwrap());
            }),
            ("delete tab", |app| app.delete_tab("work").unwrap()),
            ("assign tab", |app| {
                let state = super::super::TabAssignState {
                    workset_id: "meet".into(),
                    cursor: 0,
                    memberships: vec![],
                };
                app.apply_tab_assignment(&state).unwrap();
            }),
        ];
        for (name, edit) in edits {
            let (mut app, dir) = externally_edited_fixture();
            let on_disk = std::fs::read(&app.config_path).unwrap();
            edit(&mut app);
            assert_eq!(std::fs::read(&app.config_path).unwrap(), on_disk, "{name}");
            // The reload shifts rows, but the same workset stays selected.
            assert_eq!(app.current_id().as_deref(), Some("meet"), "{name}");
            let text = screen(&mut app, 110, 20).1;
            assert!(
                text.contains("changed on disk") && text.contains("Renamed elsewhere"),
                "{name}: {text}"
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn retry_after_reload_keeps_both_changes() {
        let (mut app, dir) = externally_edited_fixture();
        let form = super::super::NewDialogState {
            id: "mine".into(),
            name: "Mine".into(),
            desc: String::new(),
            selected_tab: None,
            focus: DialogField::Name,
        };
        app.mode = Mode::NewDialog(form);
        let ui = UiMeta::default();
        app.handle_key(key(KeyCode::Enter), &ui).unwrap();
        assert!(matches!(&app.mode, Mode::NewDialog(form) if form.id == "mine"));
        assert!(screen(&mut app, 110, 24).1.contains("changed on disk"));

        app.handle_key(key(KeyCode::Enter), &ui).unwrap();
        assert!(matches!(app.mode, Mode::Normal));
        app.clone_selected().unwrap(); // Our own save is not an outside change.
        let saved = AppConfig::read_only(&app.config_path).unwrap();
        let ids: Vec<_> = saved.worksets.iter().map(|ws| ws.id.as_str()).collect();
        assert_eq!(ids[..4], ["external", "meet", "inbox", "mine"]);
        assert_eq!(ids.len(), 5);
        assert_eq!(saved.worksets[2].name, "Renamed elsewhere");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_config_on_disk_is_left_alone() {
        let (mut app, dir) = externally_edited_fixture();
        std::fs::write(&app.config_path, "[[workset]\nhalf an edit").unwrap();
        app.clone_selected().unwrap();
        assert_eq!(
            std::fs::read_to_string(&app.config_path).unwrap(),
            "[[workset]\nhalf an edit"
        );
        assert_eq!(app.cfg.worksets.len(), 2);
        assert!(app.message.as_deref().unwrap().contains("Not saved"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
