use super::HomeApp;
use crate::{config::LayoutNode, ui::editor::split_area};
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Paragraph, Wrap},
};

#[derive(Default)]
pub(super) struct PreviewState {
    pub hidden: bool,
    selected: Option<usize>,
    workspace: usize,
}

impl HomeApp {
    pub(super) fn step_preview(&mut self, forward: bool) {
        if let Some(i) = self.selected_global_index() {
            let n = self.cfg.worksets[i].workspaces.len().max(1);
            let delta = if forward { 1 } else { n - 1 };
            self.preview.workspace = (self.preview.workspace + delta) % n;
        }
    }

    pub(super) fn render_preview(&mut self, f: &mut Frame, area: Rect, full: bool) {
        let selected = self.selected_global_index();
        if self.preview.selected != selected {
            self.preview.selected = selected;
            self.preview.workspace = 0;
        }
        let Some(ws) = selected.and_then(|i| self.cfg.worksets.get(i)) else {
            return;
        };
        let n = ws.workspaces.len().max(1);
        let index = self.preview.workspace.min(n - 1);
        let entry = ws.workspaces.get(index);
        let (workspace, monitor, layout, commands) = match entry {
            Some(w) => (
                &w.workspace,
                w.monitor.as_ref().or(ws.monitor.as_ref()),
                &w.layout,
                &w.commands,
            ),
            None => (&ws.workspace, ws.monitor.as_ref(), &ws.layout, &ws.commands),
        };
        let target = workspace
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("active");
        let display = monitor.map(|m| format!(" · {m}")).unwrap_or_default();
        let mut footer = if n > 1 {
            format!(" [ ] {}/{} ", index + 1, n)
        } else {
            String::new()
        };
        if full {
            footer.push_str(" Esc Close ");
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", ws.name))
            .title_bottom(footer)
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.height < 3 || inner.width < 2 {
            return;
        }
        let flags = format!(
            " {}  ·  {}",
            if ws.reuse { "Reuse" } else { "New windows" },
            if ws.silent {
                "Restore focus"
            } else {
                "Follow launch"
            }
        );
        f.render_widget(
            Paragraph::new(vec![
                Line::styled(
                    format!(" Workspace {target}{display}"),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Line::raw(flags),
            ]),
            inner,
        );
        let body = Rect::new(inner.x, inner.y + 2, inner.width, inner.height - 2);
        if let Some(root) = layout {
            let (tiles, floats) = root.partition_windows();
            let reserved = if tiles.is_some() {
                body.height.min(3)
            } else {
                0
            };
            let n = floats.len().min((body.height - reserved) as usize) as u16;
            let tile_height = if tiles.is_some() { body.height - n } else { 0 };
            if let Some(root) = tiles {
                draw_node(f, Rect::new(body.x, body.y, body.width, tile_height), &root);
            }
            let lines: Vec<_> = floats
                .iter()
                .take(n as usize)
                .filter_map(|node| {
                    let LayoutNode::Leaf(slot) = node else {
                        return None;
                    };
                    Some(Line::raw(format!(
                        " #{} {} · {}",
                        slot.slot_id,
                        slot.placement,
                        slot.match_class.as_ref().unwrap_or(&slot.command)
                    )))
                })
                .collect();
            f.render_widget(
                Paragraph::new(lines),
                Rect::new(body.x, body.y + tile_height, body.width, n),
            );
        } else {
            let lines: Vec<_> = commands
                .iter()
                .enumerate()
                .take(body.height as usize)
                .map(|(i, cmd)| Line::raw(format!(" {}. {cmd}", i + 1)))
                .collect();
            f.render_widget(Paragraph::new(lines), body);
        }
    }
}

fn draw_node(f: &mut Frame, area: Rect, node: &LayoutNode) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    match node {
        LayoutNode::Split(s) => {
            let ratio = if s.ratio.is_finite() && s.ratio > 0.0 {
                s.ratio
            } else {
                1.0
            };
            let (left, right) = split_area(area, s.direction, ratio);
            if left.width.min(right.width) < 4 || left.height.min(right.height) < 2 {
                f.render_widget(Paragraph::new(" … expand terminal"), area);
                return;
            }
            draw_node(f, left, &s.left);
            draw_node(f, right, &s.right);
        }
        LayoutNode::Leaf(slot) => {
            let title = if slot.group.is_empty() {
                format!(" #{} ", slot.slot_id)
            } else {
                format!(" #{} · {} tabs ", slot.slot_id, slot.group.len() + 1)
            };
            let block = Block::default()
                .borders(Borders::ALL)
                .title(title)
                .border_style(Style::default().fg(Color::DarkGray));
            let inner = block.inner(area);
            f.render_widget(block, area);
            let label = slot.match_class.as_deref().unwrap_or(&slot.command);
            let label = label
                .strip_prefix("chrome-")
                .and_then(|s| s.split_once("__"))
                .map_or(label, |(site, _)| site);
            let mut lines = vec![Line::styled(
                label,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )];
            if slot.placement != Default::default() {
                lines.push(Line::raw(slot.placement.to_string()));
            }
            lines.extend(slot.group.iter().map(|cmd| Line::raw(format!("+ {cmd}"))));
            let padding = inner.height.saturating_sub(lines.len() as u16) / 2;
            let text_area = if lines
                .iter()
                .all(|line| line.width() <= inner.width as usize)
            {
                Rect::new(
                    inner.x,
                    inner.y + padding,
                    inner.width,
                    inner.height - padding,
                )
            } else {
                inner
            };
            f.render_widget(
                Paragraph::new(lines)
                    .alignment(Alignment::Center)
                    .wrap(Wrap { trim: true }),
                text_area,
            );
        }
    }
}
