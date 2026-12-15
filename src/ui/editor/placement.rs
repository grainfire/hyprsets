use super::{EditorApp, Mode};
use crate::config::{Placement, WindowMode};
use anyhow::{Context, Result};
use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Form {
    mode: WindowMode,
    fields: [String; 4],
    focus: usize,
    error: Option<String>,
}

impl Form {
    fn new(p: Placement) -> Self {
        Self {
            mode: p.mode,
            fields: [p.width, p.height, p.x, p.y]
                .map(|v| v.map(|n| n.to_string()).unwrap_or_default()),
            focus: 0,
            error: None,
        }
    }

    fn parse(&self) -> Result<Placement> {
        let mut p = Placement {
            mode: self.mode,
            ..Default::default()
        };
        if self.mode == WindowMode::Floating {
            for (text, value) in
                self.fields
                    .iter()
                    .zip([&mut p.width, &mut p.height, &mut p.x, &mut p.y])
            {
                if !text.is_empty() {
                    *value = Some(text.parse().context("Enter a valid 32-bit integer")?);
                }
            }
        }
        p.validate()?;
        Ok(p)
    }

    fn input(&mut self, key: KeyCode) {
        self.error = None;
        let count = if self.mode == WindowMode::Floating {
            5
        } else {
            1
        };
        match key {
            KeyCode::Tab | KeyCode::Down => self.focus = (self.focus + 1) % count,
            KeyCode::BackTab | KeyCode::Up => self.focus = (self.focus + count - 1) % count,
            KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if self.focus == 0 => {
                use WindowMode::*;
                self.mode = match (self.mode, key == KeyCode::Left) {
                    (Default, false) | (Floating, true) => Tiled,
                    (Tiled, false) | (Default, true) => Floating,
                    _ => Default,
                }
            }
            _ if self.focus > 0 => {
                let text = &mut self.fields[self.focus - 1];
                match key {
                    KeyCode::Backspace => {
                        text.pop();
                    }
                    KeyCode::Delete => text.clear(),
                    KeyCode::Char(c)
                        if text.len() < 11
                            && (c.is_ascii_digit()
                                || (self.focus >= 3 && text.is_empty() && c == '-')) =>
                    {
                        text.push(c)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn draw(&self, f: &mut Frame, area: Rect) {
        let w = area.width.min(60);
        let h = area.height.min(12);
        let popup = Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        );
        let mut lines = vec![Line::raw(format!(" Mode     ‹ {:?} ›", self.mode))];
        if self.mode == WindowMode::Floating {
            for (label, value) in ["Width", "Height", "X", "Y"].iter().zip(&self.fields) {
                lines.push(Line::raw(format!(" {label:<8} {value}_")));
            }
            lines.push(Line::raw(
                " Blank size keeps that axis. Blank X and Y center.",
            ));
        } else {
            lines.push(Line::raw(if self.mode == WindowMode::Default {
                " Follow Hyprland rules."
            } else {
                " Force this window into the tiled layout."
            }));
        }
        lines[self.focus].style = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::REVERSED);
        lines.push(Line::raw(" ← → Mode   Tab Field   Del Clear"));
        lines.push(Line::raw(" Enter Save   Esc Cancel"));
        if let Some(error) = &self.error {
            lines.push(Line::styled(
                error.as_str(),
                Style::default().fg(Color::Red),
            ));
        }
        f.render_widget(Clear, popup);
        f.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Window placement "),
            ),
            popup,
        );
    }
}

impl EditorApp {
    pub(super) fn open_placement(&mut self) {
        if let Some(slot) = self.current_leaf() {
            self.mode = Mode::Placement(Form::new(slot.placement));
        }
    }

    pub(super) fn edit_placement(&mut self, key: KeyCode, mut form: Form) {
        match key {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Enter => match form.parse() {
                Ok(p) => {
                    self.mode = Mode::Normal;
                    if let Some(slot) = self.current_leaf_mut()
                        && slot.placement != p
                    {
                        slot.placement = p;
                        self.sequential = false;
                        self.mark_changed();
                    }
                    return;
                }
                Err(e) => form.error = Some(e.to_string()),
            },
            _ => form.input(key),
        }
        self.mode = Mode::Placement(form);
    }
}
