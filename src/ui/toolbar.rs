use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone)]
pub(super) struct ButtonHit<A> {
    pub x_start: u16,
    pub x_end: u16,
    pub y: u16,
    pub action: A,
}

// Place complete buttons first so the caller can reserve exactly the rows used.
pub(super) fn draw<A: Copy + Eq>(
    f: &mut Frame,
    area: Rect,
    buttons: &[(A, &str)],
    hover: Option<A>,
) -> (u16, Vec<ButtonHit<A>>) {
    let mut hits = Vec::with_capacity(buttons.len());
    let (mut x, mut row) = (0u16, 0u16);
    for &(action, label) in buttons {
        let width = label.width() as u16;
        if x > 0 && x.saturating_add(width) > area.width {
            x = 0;
            row += 1;
        }
        hits.push(ButtonHit {
            x_start: area.x + x,
            x_end: area.x + x + width - 1,
            y: row,
            action,
        });
        x += width + 1;
    }
    let height = (row + 1).min(area.height);
    for (hit, (_, label)) in hits.iter_mut().zip(buttons) {
        hit.y += area.bottom() - height;
        if hit.y >= area.bottom() || hit.x_end >= area.right() {
            continue;
        }
        let style = if Some(hit.action) == hover {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::UNDERLINED | Modifier::BOLD)
        } else {
            Style::default()
        };
        f.buffer_mut().set_string(hit.x_start, hit.y, *label, style);
    }
    hits.retain(|hit| hit.y < area.bottom() && hit.x_end < area.right());
    (height, hits)
}

#[cfg(test)]
pub(super) fn check_buttons<A: Copy + Eq + std::fmt::Debug>(buttons: &[(A, &str)]) {
    use ratatui::{Terminal, backend::TestBackend};
    for width in [32, 40, 60, 80, 100, 120, 160] {
        let mut terminal = Terminal::new(TestBackend::new(width, 16)).unwrap();
        terminal
            .draw(|f| {
                let (rows, hits) = draw(f, f.size(), buttons, None);
                assert_eq!(hits.len(), buttons.len());
                assert_eq!(hits.last().unwrap().y, 15);
                assert_eq!(hits[0].y, 16 - rows);
                for (hit, (action, label)) in hits.iter().zip(buttons) {
                    assert_eq!(&hit.action, action);
                    let line: String = (hit.x_start..=hit.x_end)
                        .map(|x| f.buffer_mut().get(x, hit.y).symbol().to_owned())
                        .collect();
                    assert_eq!(line, *label);
                }
                if width == 160 {
                    assert_eq!(rows, 1);
                }
                if width == 80 {
                    assert_eq!(rows, 2);
                }
            })
            .unwrap();
    }
}
