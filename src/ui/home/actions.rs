use std::io;

use anyhow::Result;
use crossterm::{
    cursor::{Hide, Show},
    execute,
};

use super::{ALL_TAB_ID, HomeApp};

impl HomeApp {
    pub(super) fn start_new_dialog(&mut self) -> Result<()> {
        execute!(io::stdout(), Show)?;
        let state = self.new_dialog_state();
        self.mode = super::Mode::NewDialog(state);
        Ok(())
    }

    pub(super) fn new_dialog_state(&self) -> super::NewDialogState {
        super::NewDialogState {
            id: self.generate_id(),
            name: String::new(),
            desc: String::new(),
            selected_tab: self.default_new_tab(),
            focus: super::DialogField::Name,
        }
    }

    pub(super) fn start_capture_dialog(&mut self) -> Result<()> {
        execute!(io::stdout(), Show)?;
        self.message = None;
        let state = self.capture_dialog_state();
        self.mode = super::Mode::CaptureDialog(state);
        Ok(())
    }

    pub(super) fn capture_dialog_state(&self) -> super::CaptureDialogState {
        super::CaptureDialogState {
            id: self.generate_id(),
            name: String::new(),
            desc: String::new(),
            workspace: String::new(),
            all_workspaces: false,
            selected_tab: self.default_new_tab(),
            current_ws_hint: crate::capture::current_workspace_hint(),
            focus: super::CaptureField::Name,
        }
    }

    pub(super) fn default_new_tab(&self) -> Option<String> {
        self.current_tab_id()
            .filter(|id| *id != ALL_TAB_ID)
            .map(str::to_string)
    }

    pub(super) fn hide_cursor(&self) -> Result<()> {
        execute!(io::stdout(), Hide)?;
        Ok(())
    }
}
