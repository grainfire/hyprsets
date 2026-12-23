use super::{HomeApp, Mode, ResolvedTab, UiMeta};
use crate::{
    config::{AppConfig, Workset},
    run::{self, RunOptions},
};
use anyhow::{Result, ensure};
use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthChar;

// Keep the insertion point visible when the input exceeds the field width.
fn input_tail(value: &str, width: u16) -> &str {
    let mut remaining = width as usize;
    for (i, ch) in value.char_indices().rev() {
        let size = ch.width().unwrap_or(0);
        if size > remaining {
            return &value[i + ch.len_utf8()..];
        }
        remaining -= size;
    }
    value
}

const HELP: &str = "WORKSETS
↑ ↓  j k    Select a workset
0–9        Jump by number (0 selects 10)
/          Search this tab by name, ID or description
Enter      Run selected workset
r          Dry run with live window matches
p          Toggle layout preview
[ ]        Previous or next preview workspace
E          Reuse, silent launch and monitor
V          Validate the saved configuration
e          Open the layout editor
s          Capture a workspace
n          Create a workset
c          Duplicate selection
d          Delete with confirmation
K J        Move up or down
← →  Tab   Switch tabs
a          Assign a workset to a tab
t          Manage tabs
q Esc      Quit from home

LAUNCH CONFIRMATION
y          Close listed windows and launch
k          Keep windows and launch
n Esc      Cancel

LAYOUT EDITOR
Tab        Select next slot
[ ]        Switch workspace
h v        Split horizontally or vertically
+ -        Resize split
Enter      Edit command and delay
e          Edit workset details
w          Swap slots
f          Set window placement
u          Undo last change
d          Delete slot
q Esc      Return home";

#[derive(Debug, Clone, Default)]
pub(super) struct Search {
    query: String,
    rows: Vec<usize>,
    cursor: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Report {
    title: &'static str,
    text: String,
    offset: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Settings {
    index: usize,
    reuse: bool,
    silent: bool,
    monitors: Vec<String>,
    workspace: usize,
    field: usize,
}

fn score(text: &str, query: &str) -> Option<usize> {
    let text = text.to_lowercase();
    if text == query {
        return Some(0);
    }
    if let Some(start) = text.find(query) {
        return Some(1 + start.min(50));
    }
    let mut chars = text.chars().enumerate();
    let mut end = 0;
    for ch in query.chars() {
        end = chars.find(|(_, c)| *c == ch)?.0;
    }
    Some(60 + end)
}

impl Search {
    fn update(&mut self, cfg: &AppConfig, tab: Option<&ResolvedTab>) {
        let query = self.query.trim().to_lowercase();
        let mut matches: Vec<_> = tab
            .into_iter()
            .flat_map(|t| &t.indices)
            .enumerate()
            .filter_map(|(i, &index)| {
                let ws = cfg.worksets.get(index)?;
                let rank = if query.is_empty() {
                    0
                } else {
                    [&ws.name, &ws.id, &ws.desc]
                        .into_iter()
                        .filter_map(|s| score(s, &query))
                        .min()?
                };
                Some((rank, i))
            })
            .collect();
        matches.sort_unstable();
        self.rows = matches.into_iter().map(|(_, i)| i).collect();
        self.cursor = 0;
    }
}

impl Settings {
    fn new(index: usize, ws: &Workset) -> Self {
        let monitors = if ws.workspaces.is_empty() {
            vec![ws.monitor.clone().unwrap_or_default()]
        } else {
            ws.workspaces
                .iter()
                .map(|w| w.monitor.clone().unwrap_or_default())
                .collect()
        };
        Self {
            index,
            reuse: ws.reuse,
            silent: ws.silent,
            monitors,
            workspace: 0,
            field: 0,
        }
    }
    fn save(&self, cfg: &AppConfig, path: &std::path::Path) -> Result<AppConfig> {
        let mut updated = AppConfig::read_only(path)?;
        ensure!(
            toml::Value::try_from(&updated)? == toml::Value::try_from(cfg)?,
            "The configuration changed on disk. Reopen HyprSets before saving."
        );
        self.apply(&mut updated.worksets[self.index]);
        updated.save(path)?;
        Ok(updated)
    }

    fn apply(&self, ws: &mut Workset) {
        ws.reuse = self.reuse;
        ws.silent = self.silent;
        let monitor = |s: &String| (!s.trim().is_empty()).then(|| s.trim().to_owned());
        if ws.workspaces.is_empty() {
            ws.monitor = monitor(&self.monitors[0]);
        } else {
            for (entry, value) in ws.workspaces.iter_mut().zip(&self.monitors) {
                entry.monitor = monitor(value);
            }
        }
    }
}

impl HomeApp {
    pub(super) fn report(&mut self, title: &'static str, text: String) {
        self.mode = Mode::Report(Report {
            title,
            text,
            offset: 0,
        });
    }
    pub(super) fn open_tool(&mut self, ch: char, ui: &UiMeta) {
        self.last_click = None;
        self.numeric_input = None;
        self.message = None;
        let selection = self.selected_global_index();
        if selection.is_none() && matches!(ch, 'p' | 'r' | 'E') {
            self.message = Some("Select a workset first".into());
            return;
        }
        match (ch, selection) {
            ('?', _) => self.report("Keyboard shortcuts", HELP.into()),
            ('/', _) => {
                let mut search = Search::default();
                search.update(&self.cfg, self.current_tab());
                self.mode = Mode::Search(search);
            }
            ('V', _) => {
                let result = AppConfig::read_only(&self.config_path).and_then(|cfg| {
                    run::validate(&cfg)?;
                    Ok(format!(
                        "Valid configuration · {} worksets",
                        cfg.worksets.len()
                    ))
                });
                self.report(
                    "Validation",
                    format!(
                        "{}\n\n{}",
                        self.config_path.display(),
                        result.unwrap_or_else(|err| format!("{err:#}"))
                    ),
                );
            }
            ('p', _) if ui.side_by_side => self.preview.hidden = !self.preview.hidden,
            ('p', _) => self.mode = Mode::Preview,
            ('E', Some(i)) => {
                self.mode = Mode::Settings(Settings::new(i, &self.cfg.worksets[i]));
            }
            ('r', Some(i)) => {
                let ws = &self.cfg.worksets[i];
                let text = match run::preview_report(ws, RunOptions::default()) {
                    Ok(mut report) => {
                        report.warnings.append(&mut report.lines);
                        report.warnings.join("\n")
                    }
                    Err(err) => format!("{err:#}"),
                };
                self.report("Dry run · no changes", text);
            }
            _ => {}
        }
    }

    pub(super) fn handle_tool_key(&mut self, key: KeyCode, ui: &UiMeta) -> bool {
        use KeyCode::*;
        match &mut self.mode {
            Mode::Preview => match key {
                Esc | Char('p' | 'q') => self.mode = Mode::Normal,
                Left | Char('[') => self.step_preview(false),
                Right | Char(']') => self.step_preview(true),
                _ => {}
            },
            Mode::Report(report) => match key {
                Esc | Enter | Char('q' | '?') => self.mode = Mode::Normal,
                Up | Char('k') => report.offset = report.offset.saturating_sub(1),
                Down | Char('j') => report.offset = (report.offset + 1).min(ui.max_scroll),
                PageUp => report.offset = report.offset.saturating_sub(ui.page),
                PageDown => report.offset = (report.offset + ui.page).min(ui.max_scroll),
                Home => report.offset = 0,
                End => report.offset = ui.max_scroll,
                _ => {}
            },
            Mode::Search(search) => match key {
                Esc => self.mode = Mode::Normal,
                Enter => {
                    if let Some(&row) = search.rows.get(search.cursor) {
                        self.mode = Mode::Normal;
                        self.select_index(row, ui.visible_rows);
                    }
                }
                Up => search.cursor = search.cursor.saturating_sub(1),
                Down => {
                    search.cursor = (search.cursor + 1).min(search.rows.len().saturating_sub(1))
                }
                Char(_) | Backspace => {
                    if let Char(ch) = key {
                        search.query.push(ch);
                    } else {
                        search.query.pop();
                    }
                    search.update(&self.cfg, self.tabs.get(self.active_tab_idx));
                }
                _ => {}
            },
            Mode::Settings(s) => match key {
                Esc => self.mode = Mode::Normal,
                Enter => match s.save(&self.cfg, &self.config_path) {
                    Ok(updated) => {
                        self.saved_cfg = updated.clone();
                        self.cfg = updated;
                        self.message = Some("Launch settings saved".into());
                        self.mode = Mode::Normal;
                    }
                    Err(err) => self.report("Save failed", format!("{err:#}")),
                },
                Tab | Down => s.field = (s.field + 1) % 3,
                BackTab | Up => s.field = (s.field + 2) % 3,
                Left => s.workspace = (s.workspace + s.monitors.len() - 1) % s.monitors.len(),
                Right => s.workspace = (s.workspace + 1) % s.monitors.len(),
                Char(' ') if s.field == 0 => s.reuse = !s.reuse,
                Char(' ') if s.field == 1 => s.silent = !s.silent,
                Char(ch) if s.field == 2 => s.monitors[s.workspace].push(ch),
                Backspace if s.field == 2 => {
                    s.monitors[s.workspace].pop();
                }
                _ => {}
            },
            _ => return false,
        }
        true
    }

    pub(super) fn draw_tool(&mut self, f: &mut Frame, ui: &mut UiMeta) {
        let area = f.size();
        let (title, hint) = match &self.mode {
            Mode::Report(r) => (r.title, "↑↓ Scroll · Esc Close"),
            Mode::Search(_) => ("Find in tab", "↑↓ Select · Enter Jump · Esc"),
            Mode::Settings(_) => ("Launch settings", "Tab · Space · Enter Save · Esc"),
            _ => return,
        };
        let hint = if area.width < 32 { "Esc Close" } else { hint };
        let width = area.width.min(88);
        let height = area.height.min(if matches!(self.mode, Mode::Settings(_)) {
            11
        } else {
            32
        });
        let popup = Rect::new(
            (area.width - width) / 2,
            (area.height - height) / 2,
            width,
            height,
        );
        let border = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan))
            .title(format!(" {title} "))
            .title_bottom(hint);
        let inner = border.inner(popup);
        f.render_widget(Clear, popup);
        f.render_widget(border, popup);
        if inner.is_empty() {
            return;
        }
        let selected = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::REVERSED | Modifier::BOLD);
        let mut lines = Vec::new();
        match &self.mode {
            Mode::Search(s) => {
                lines.push(Line::styled(
                    format!("/ {}▏", input_tail(&s.query, inner.width.saturating_sub(3))),
                    Style::default().fg(Color::Yellow),
                ));
                if s.rows.is_empty() {
                    lines.push(Line::raw("No matches"));
                }
                let size = inner.height.saturating_sub(1) as usize;
                let start = (s.cursor + 1).saturating_sub(size);
                for (i, &index) in s.rows.iter().enumerate().skip(start).take(size) {
                    if let Some(ws) = self.workset_at_tab_index(index) {
                        lines.push(Line::styled(
                            format!(" {:>2}  {}  ·  {}", index + 1, ws.name, ws.id),
                            if i == s.cursor {
                                selected
                            } else {
                                Style::default()
                            },
                        ));
                    }
                }
            }
            Mode::Settings(s) => {
                let ws = &self.cfg.worksets[s.index];
                let entry = ws.workspaces.get(s.workspace);
                let target = entry
                    .map(|w| &w.workspace)
                    .unwrap_or(&ws.workspace)
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .unwrap_or("active");
                let fallback = entry.and(ws.monitor.as_deref()).unwrap_or("current");
                let marker = |on| if on { "×" } else { " " };
                lines.push(Line::raw(format!(" {}", ws.name)));
                for (i, label) in [
                    format!(" [{}] Reuse windows", marker(s.reuse)),
                    format!(" [{}] Restore focus (silent)", marker(s.silent)),
                    format!(
                        " Monitor  {}{}",
                        input_tail(&s.monitors[s.workspace], inner.width.saturating_sub(11)),
                        if s.field == 2 { "▏" } else { "" }
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    lines.push(Line::styled(
                        label,
                        if i == s.field {
                            selected
                        } else {
                            Style::default()
                        },
                    ));
                }
                lines.push(Line::raw(format!(
                    " ← →  Workspace {}/{} · {target}",
                    s.workspace + 1,
                    s.monitors.len()
                )));
                lines.push(Line::raw(format!(" Blank monitor uses {fallback}")));
                lines.push(Line::raw(" Both toggles apply to all."));
            }
            Mode::Report(r) => {
                let wrapped = wrap(&r.text, inner.width as usize);
                ui.page = inner.height as usize;
                ui.max_scroll = wrapped.len().saturating_sub(ui.page);
                let offset = r.offset.min(ui.max_scroll);
                for line in wrapped.into_iter().skip(offset).take(ui.page) {
                    let style = if line.starts_with("warning") {
                        Style::default().fg(Color::Yellow)
                    } else if line.starts_with("Workspace ")
                        || line.chars().next().is_some_and(char::is_uppercase)
                            && line == line.to_uppercase()
                    {
                        Style::default().fg(Color::Cyan)
                    } else {
                        Style::default()
                    };
                    lines.push(Line::styled(line, style));
                }
                f.render_widget(Paragraph::new(lines), inner);
                if let Mode::Report(report) = &mut self.mode {
                    report.offset = offset;
                }
                return;
            }
            _ => {}
        }
        f.render_widget(Paragraph::new(lines), inner);
    }
}

fn wrap(text: &str, width: usize) -> Vec<&str> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let (mut start, mut used) = (0, 0);
        let mut space = None;
        for (index, ch) in line.char_indices() {
            let size = ch.width().unwrap_or(0);
            if used > 0 && used + size > width {
                let (end, remaining) = space.take().unwrap_or((index, 0));
                lines.push(&line[start..end]);
                start = end;
                used = remaining;
            }
            used += size;
            if ch == ' ' && !line[start..index].trim().is_empty() {
                space = Some((index + 1, 0));
            } else if let Some((_, remaining)) = &mut space {
                *remaining += size;
            }
        }
        lines.push(&line[start..]);
    }
    lines
}
