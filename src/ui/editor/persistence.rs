use std::path::Path;

use anyhow::{Result, bail};

use crate::config::{AppConfig, Workset};

use super::TabOption;

pub(super) fn load_tab_state(
    config_path: &Path,
    workset_id: &str,
) -> (Vec<TabOption>, Option<String>) {
    match AppConfig::load_or_init(config_path) {
        Ok(cfg) => {
            let mut selected = None;
            let mut options = Vec::new();
            for tab in cfg.tabs {
                if selected.is_none() && tab.worksets.iter().any(|id| id == workset_id) {
                    selected = Some(tab.id.clone());
                }
                options.push(TabOption {
                    id: tab.id.clone(),
                    label: tab.label.clone(),
                });
            }
            (options, selected)
        }
        Err(err) => {
            eprintln!("warning: failed to load tabs: {err}");
            (Vec::new(), None)
        }
    }
}

pub(super) fn persist_workset(
    ws: &Workset,
    saved_id: &str,
    selected_tab: &Option<String>,
    config_path: &Path,
) -> Result<()> {
    let mut cfg = AppConfig::load_or_init(config_path)?;

    if cfg
        .worksets
        .iter()
        .any(|existing| existing.id == ws.id && existing.id != saved_id)
    {
        bail!("ID already exists");
    }

    if let Some(idx) = cfg.worksets.iter().position(|w| w.id == saved_id) {
        cfg.worksets[idx] = ws.clone();
    } else if let Some(idx) = cfg.worksets.iter().position(|w| w.id == ws.id) {
        cfg.worksets[idx] = ws.clone();
    } else {
        cfg.worksets.push(ws.clone());
    }

    let mut previous_tab_id = None;
    let mut previous_pos = None;
    for tab in &cfg.tabs {
        if let Some(pos) = tab
            .worksets
            .iter()
            .position(|id| id == saved_id || id == &ws.id)
        {
            previous_tab_id = Some(tab.id.clone());
            previous_pos = Some(pos);
            break;
        }
    }

    // apply tab assignment (single tab membership)
    for tab in cfg.tabs.iter_mut() {
        tab.worksets.retain(|id| id != saved_id && id != &ws.id);
    }
    if let Some(target_tab) = selected_tab {
        if let Some(tab) = cfg.tabs.iter_mut().find(|t| &t.id == target_tab) {
            if cfg.version < 2 {
                cfg.version = 2;
            }
            let insert_at = if previous_tab_id.as_deref() == Some(target_tab.as_str()) {
                previous_pos.unwrap_or(tab.worksets.len())
            } else {
                tab.worksets.len()
            }
            .min(tab.worksets.len());
            tab.worksets.insert(insert_at, ws.id.clone());
        } else {
            eprintln!("warning: selected tab '{target_tab}' not found; skipping assignment");
        }
    }

    cfg.save(config_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::config::{LayoutNode, SplitDirection, SplitNode, TabConfig, WindowSlot};

    fn temp_config_path(prefix: &str) -> std::path::PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("hyprsets_test_{prefix}_{suffix}"));
        fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    fn sample_leaf(slot_id: u32, command: &str) -> LayoutNode {
        LayoutNode::Leaf(WindowSlot {
            placement: Default::default(),
            slot_id,
            command: command.to_string(),
            cwd: None,
            env: Default::default(),
            wait_after_ms: None,
            launch_timeout_ms: None,
            group: Vec::new(),
            match_class: None,
        })
    }

    fn sample_workset(id: &str) -> Workset {
        Workset {
            id: id.to_string(),
            name: format!("Workset {id}"),
            desc: "".into(),
            workspace: None,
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

    fn cleanup(path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn load_tab_state_selects_first_matching_tab() {
        let path = temp_config_path("load_tab_state");
        let cfg = AppConfig {
            unknown_keys: Vec::new(),
            version: 1,
            default_tab: None,
            show_all_tab: None,
            all_tab_position: None,
            tabs: vec![
                TabConfig {
                    id: "t1".into(),
                    label: "Tab1".into(),
                    worksets: vec!["w1".into()],
                    include_unassigned: false,
                },
                TabConfig {
                    id: "t2".into(),
                    label: "Tab2".into(),
                    worksets: vec!["w1".into(), "w2".into()],
                    include_unassigned: false,
                },
            ],
            worksets: vec![],
        };
        cfg.save(&path).unwrap();

        let (options, selected) = load_tab_state(&path, "w1");
        assert_eq!(options.len(), 2);
        assert_eq!(selected.as_deref(), Some("t1"));

        cleanup(&path);
    }

    #[test]
    fn persist_workset_replaces_saved_id_and_assigns_tab() {
        let path = temp_config_path("persist_workset");
        let existing = Workset {
            id: "old".into(),
            name: "Old".into(),
            desc: "".into(),
            workspace: None,
            monitor: None,
            commands: vec!["oldcmd".into()],
            cwd: None,
            env: Default::default(),
            layout: Some(sample_leaf(1, "oldcmd")),
            workspaces: Vec::new(),
            reuse: false,
            silent: false,
        };
        let cfg = AppConfig {
            unknown_keys: Vec::new(),
            version: 1,
            default_tab: None,
            show_all_tab: None,
            all_tab_position: None,
            tabs: vec![
                TabConfig {
                    id: "tabA".into(),
                    label: "A".into(),
                    worksets: vec!["old".into()],
                    include_unassigned: false,
                },
                TabConfig {
                    id: "tabB".into(),
                    label: "B".into(),
                    worksets: vec![],
                    include_unassigned: false,
                },
            ],
            worksets: vec![existing],
        };
        cfg.save(&path).unwrap();

        let new_ws = Workset {
            id: "new".into(),
            name: "New".into(),
            desc: "d".into(),
            workspace: Some("ws".into()),
            monitor: None,
            commands: vec!["newcmd".into()],
            cwd: None,
            env: Default::default(),
            layout: Some(LayoutNode::Split(SplitNode {
                direction: SplitDirection::Vertical,
                ratio: 1.0,
                left: Box::new(sample_leaf(1, "a")),
                right: Box::new(sample_leaf(2, "b")),
            })),
            workspaces: Vec::new(),
            reuse: false,
            silent: false,
        };
        persist_workset(&new_ws, "old", &Some("tabB".into()), &path).unwrap();

        let updated = AppConfig::load_or_init(&path).unwrap();
        assert_eq!(updated.version, 2);
        assert_eq!(updated.worksets.len(), 1);
        assert_eq!(updated.worksets[0].id, "new");
        let tab_a = updated.tabs.iter().find(|t| t.id == "tabA").unwrap();
        assert!(tab_a.worksets.is_empty());
        let tab_b = updated.tabs.iter().find(|t| t.id == "tabB").unwrap();
        assert_eq!(tab_b.worksets, vec!["new"]);

        cleanup(&path);
    }

    #[test]
    fn persist_workset_errors_on_conflicting_id() {
        let path = temp_config_path("persist_workset_conflict");
        let cfg = AppConfig {
            unknown_keys: Vec::new(),
            version: 1,
            default_tab: None,
            show_all_tab: None,
            all_tab_position: None,
            tabs: vec![],
            worksets: vec![Workset {
                id: "other".into(),
                name: "Other".into(),
                desc: "".into(),
                workspace: None,
                monitor: None,
                commands: vec![],
                cwd: None,
                env: Default::default(),
                layout: Some(sample_leaf(1, "x")),
                workspaces: Vec::new(),
                reuse: false,
                silent: false,
            }],
        };
        cfg.save(&path).unwrap();

        let ws = Workset {
            id: "other".into(),
            name: "New".into(),
            desc: "".into(),
            workspace: None,
            monitor: None,
            commands: vec![],
            cwd: None,
            env: Default::default(),
            layout: Some(sample_leaf(2, "y")),
            workspaces: Vec::new(),
            reuse: false,
            silent: false,
        };
        let err = persist_workset(&ws, "different", &None, &path).unwrap_err();
        assert!(format!("{err}").contains("ID already exists"));

        cleanup(&path);
    }

    #[test]
    fn persist_workset_preserves_tab_order_on_edit() {
        let path = temp_config_path("persist_workset_order");
        let cfg = AppConfig {
            unknown_keys: Vec::new(),
            version: 2,
            default_tab: None,
            show_all_tab: None,
            all_tab_position: None,
            tabs: vec![TabConfig {
                id: "tabA".into(),
                label: "A".into(),
                worksets: vec!["w1".into(), "w2".into(), "w3".into()],
                include_unassigned: false,
            }],
            worksets: vec![
                sample_workset("w1"),
                sample_workset("w2"),
                sample_workset("w3"),
            ],
        };
        cfg.save(&path).unwrap();

        let mut edited = sample_workset("w2");
        edited.name = "Updated".into();
        persist_workset(&edited, "w2", &Some("tabA".into()), &path).unwrap();

        let updated = AppConfig::load_or_init(&path).unwrap();
        let tab = updated.tabs.iter().find(|t| t.id == "tabA").unwrap();
        assert_eq!(tab.worksets, vec!["w1", "w2", "w3"]);

        cleanup(&path);
    }

    #[test]
    fn load_tab_state_returns_empty_on_missing_file() {
        let path = temp_config_path("load_missing");
        let (opts, selected) = load_tab_state(&path, "whatever");
        assert!(opts.is_empty());
        assert!(selected.is_none());
        cleanup(&path);
    }

    #[test]
    fn editing_sequential_commands_preserves_order_and_launch_mode() {
        let path = temp_config_path("sequential");
        let mut ws = sample_workset("seq");
        ws.commands = vec!["one".into(), "two".into(), "three".into()];
        let mut app = super::super::EditorApp::new(ws, path.clone());
        app.current_leaf_mut().unwrap().command = "edited".into();
        app.mark_changed();
        let cfg = AppConfig::load_or_init(&path).unwrap();
        let saved = cfg.worksets.iter().find(|w| w.id == "seq").unwrap();
        assert_eq!(saved.commands, ["edited", "two", "three"]);
        assert!(saved.layout.is_none());
        app.split_selected(SplitDirection::Vertical);
        assert!(app.workset.layout.is_some());
        assert_eq!(app.workset.commands, ["edited", "", "two", "three"]);
        cleanup(&path);
    }

    #[test]
    fn dragging_a_split_saves_once_on_release() {
        use super::super::{EditorApp, SplitHit, UiMeta};
        use crossterm::event::{KeyModifiers, MouseButton::Left, MouseEvent, MouseEventKind::*};
        use ratatui::layout::Rect;
        let path = temp_config_path("drag");
        let mut ws = sample_workset("drag");
        ws.commands = vec!["one".into(), "two".into()];
        let mut app = EditorApp::new(ws, path.clone());
        let original = fs::read(&path).unwrap();
        let mut ui = UiMeta::default();
        ui.split_hits.push(SplitHit {
            boundary: Rect::new(10, 0, 1, 10),
            area: Rect::new(0, 0, 20, 10),
            path: vec![super::super::Side::Left],
            direction: SplitDirection::Horizontal,
        });
        let mouse = |kind, column| MouseEvent {
            kind,
            column,
            row: 1,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(mouse(Down(Left), 10), &ui).unwrap();
        for x in 11..16 {
            app.handle_mouse(mouse(Drag(Left), x), &ui).unwrap();
        }
        assert_eq!(fs::read(&path).unwrap(), original);
        app.handle_mouse(mouse(Up(Left), 15), &ui).unwrap();
        assert_eq!(
            fs::read(path.with_file_name("config.toml.bak.1")).unwrap(),
            original
        );
        assert!(!path.with_file_name("config.toml.bak.2").exists());
        let saved = AppConfig::read_only(&path).unwrap();
        assert!(matches!(
            saved.worksets.last().unwrap().layout,
            Some(LayoutNode::Split(_))
        ));
        cleanup(&path);
    }

    #[test]
    fn undo_restores_saved_states_and_nudges_save_once() {
        use crossterm::event::{KeyCode::Char, KeyEvent, KeyModifiers};
        let path = temp_config_path("undo");
        let mut ws = sample_workset("undo");
        ws.commands = vec!["one".into(), "two".into()];
        let mut app = super::super::EditorApp::new(ws, path.clone());
        let mut press = |codes: &str| {
            for c in codes.chars() {
                app.handle_key(KeyEvent::new(Char(c), KeyModifiers::NONE))
                    .unwrap();
            }
        };
        let backup = |n: u8| path.with_file_name(format!("config.toml.bak.{n}"));
        let saved = || {
            let cfg = AppConfig::read_only(&path).unwrap();
            toml::to_string(cfg.worksets.last().unwrap()).unwrap()
        };

        press("+++-+");
        assert!(!backup(1).exists());
        press("h"); // saves the nudges, then the split
        let split = saved();
        assert!(backup(2).exists() && !backup(3).exists());
        assert!(split.contains("slot_id = 3"));
        press("dy");
        assert!(!saved().contains("slot_id = 3"));
        press("u");
        assert_eq!(saved(), split);
        press("uu");
        let original = saved();
        assert!(!original.contains("layout") && original.contains("\"two\""));
        press("u");
        assert_eq!(app.message.as_deref(), Some("Nothing to undo"));
        assert_eq!(saved(), original);
        cleanup(&path);
    }

    #[test]
    fn splitting_selects_the_new_slot_and_double_click_edits_it() {
        use super::super::{EditorApp, LeafHit, Mode, UiMeta};
        use crossterm::event::{KeyModifiers, MouseButton::Left, MouseEvent, MouseEventKind::Down};
        let path = temp_config_path("double");
        let mut ws = sample_workset("double");
        ws.commands = vec!["one".into()];
        let mut app = EditorApp::new(ws, path.clone());
        app.split_selected(SplitDirection::Vertical);
        assert_eq!(app.current_leaf().unwrap().command, "");
        let before = app.workset.commands.clone();
        let mut ui = UiMeta::default();
        ui.leaf_hits.push(LeafHit {
            rect: ratatui::layout::Rect::new(0, 0, 20, 10),
            path: vec![super::super::Side::Left],
        });
        for _ in 0..2 {
            let click = MouseEvent {
                kind: Down(Left),
                column: 5,
                row: 5,
                modifiers: KeyModifiers::NONE,
            };
            app.handle_mouse(click, &ui).unwrap();
        }
        assert!(!matches!(app.mode, Mode::Normal));
        assert_eq!(app.workset.commands, before);
        assert_eq!(app.current_leaf().unwrap().command, "one");
        cleanup(&path);
    }

    #[test]
    fn switching_workspaces_edits_only_selected_entry() {
        use crate::config::WorkspaceEntry;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let path = temp_config_path("nested");
        let mut ws = sample_workset("multi");
        ws.workspaces = vec![
            WorkspaceEntry {
                workspace: Some("1".into()),
                commands: vec!["a".into(), "b".into()],
                ..Default::default()
            },
            WorkspaceEntry {
                workspace: Some("2".into()),
                layout: Some(sample_leaf(7, "code")),
                monitor: Some("DP-1".into()),
                ..Default::default()
            },
        ];
        let mut app = super::super::EditorApp::new(ws, path.clone());
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_key(key(KeyCode::Char(']'))).unwrap();
        assert_eq!(app.current_slot_id(), Some(7));
        app.handle_key(key(KeyCode::Char('e'))).unwrap();
        let super::super::Mode::EditWorkset { form } = &mut app.mode else {
            panic!()
        };
        assert_eq!(form.workspace, "2");
        form.workspace = "3".into();
        app.handle_key(key(KeyCode::Enter)).unwrap();
        app.handle_key(key(KeyCode::Char('h'))).unwrap();
        app.handle_key(key(KeyCode::Char('['))).unwrap();
        assert_eq!(app.current_leaf().unwrap().command, "a");
        let cfg = AppConfig::load_or_init(&path).unwrap();
        let saved = cfg.worksets.iter().find(|w| w.id == "multi").unwrap();
        assert!(saved.layout.is_none() && saved.workspace.is_none() && saved.commands.is_empty());
        assert_eq!(saved.workspaces[0].commands, ["a", "b"]);
        assert!(saved.workspaces[0].layout.is_none());
        assert_eq!(saved.workspaces[1].workspace.as_deref(), Some("3"));
        assert_eq!(saved.workspaces[1].monitor.as_deref(), Some("DP-1"));
        assert!(matches!(
            saved.workspaces[1].layout,
            Some(LayoutNode::Split(_))
        ));
        cleanup(&path);
    }

    #[test]
    fn placement_dialog_validates_cancels_and_round_trips() {
        use crossterm::event::{KeyCode::*, KeyEvent, KeyModifiers};
        let path = temp_config_path("placement");
        let mut ws = sample_workset("placement");
        ws.commands = vec!["notes".into()];
        let mut app = super::super::EditorApp::new(ws, path.clone());
        let original = fs::read(&path).unwrap();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        for code in [
            Char('f'),
            Right,
            Esc,
            Char('f'),
            Left,
            Tab,
            Char('8'),
            Char('0'),
            Tab,
            Tab,
            Char('-'),
            Char('3'),
            Enter,
        ] {
            app.handle_key(key(code)).unwrap();
        }
        assert_eq!(fs::read(&path).unwrap(), original);
        for code in [Tab, Char('0'), Enter] {
            app.handle_key(key(code)).unwrap();
        }
        let saved = AppConfig::read_only(&path).unwrap();
        let Some(LayoutNode::Leaf(slot)) = &saved.worksets.last().unwrap().layout else {
            panic!()
        };
        assert_eq!(slot.placement.to_string(), "Floating 80×auto at -3,0");
        for code in [Char('f'), Left, Enter] {
            app.handle_key(key(code)).unwrap();
        }
        assert_eq!(app.current_leaf().unwrap().placement.to_string(), "Tiled");
        assert_eq!(app.current_leaf().unwrap().placement.width, None);
        cleanup(&path);
    }
}
