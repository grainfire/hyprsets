use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub default_tab: Option<String>,
    #[serde(default)]
    pub show_all_tab: Option<bool>, // deprecated; ignored
    #[serde(default)]
    pub all_tab_position: Option<AllTabPosition>, // deprecated; ignored
    #[serde(rename = "tab", default)]
    pub tabs: Vec<TabConfig>,
    #[serde(rename = "workset")]
    pub worksets: Vec<Workset>,
    /// Settings in the file that HyprSets does not know, such as typos.
    #[serde(skip)]
    pub unknown_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TabConfig {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub worksets: Vec<String>,
    #[serde(default)]
    pub include_unassigned: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AllTabPosition {
    First,
    Last,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workset {
    pub id: String,
    pub name: String,
    pub desc: String,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<String>,
    #[serde(default)]
    pub commands: Vec<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub layout: Option<LayoutNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<WorkspaceEntry>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub reuse: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub silent: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<LayoutNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum LayoutNode {
    Leaf(WindowSlot),
    Split(SplitNode),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowSlot {
    #[serde(flatten)]
    pub placement: Placement,
    pub slot_id: u32,
    pub command: String,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub wait_after_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_class: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    #[default]
    Default,
    Tiled,
    Floating,
}

impl WindowMode {
    fn is_default(&self) -> bool {
        *self == Self::Default
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    #[serde(default, skip_serializing_if = "WindowMode::is_default")]
    pub mode: WindowMode,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub x: Option<i32>,
    pub y: Option<i32>,
}

impl Placement {
    pub fn validate(self) -> Result<()> {
        if self.mode != WindowMode::Floating
            && [self.width, self.height, self.x, self.y]
                .iter()
                .any(Option::is_some)
        {
            bail!("geometry requires floating mode");
        }
        if self.width.is_some_and(|v| v <= 0) || self.height.is_some_and(|v| v <= 0) {
            bail!("width and height must be positive");
        }
        if self.x.is_some() != self.y.is_some() {
            bail!("provide both x and y or neither");
        }
        Ok(())
    }
}

impl std::fmt::Display for Placement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.mode)?;
        if self.mode == WindowMode::Floating {
            let dim = |v: Option<i32>| v.map_or_else(|| "auto".into(), |n| n.to_string());
            write!(f, " {}×{}", dim(self.width), dim(self.height))?;
            match (self.x, self.y) {
                (None, None) => write!(f, " centered")?,
                (Some(x), Some(y)) => write!(f, " at {x},{y}")?,
                _ => write!(f, " incomplete position")?,
            }
        }
        Ok(())
    }
}

impl LayoutNode {
    pub fn validate_placement(&self) -> Result<()> {
        match self {
            Self::Leaf(slot) => slot
                .placement
                .validate()
                .with_context(|| format!("invalid placement for slot #{}", slot.slot_id)),
            Self::Split(split) => {
                split.left.validate_placement()?;
                split.right.validate_placement()
            }
        }
    }

    /// Whether a launch must focus the workspace. Splits and tab groups act on the
    /// focused window, while a lone or floating window can open in the background.
    pub fn needs_focus(&self) -> bool {
        fn grouped(node: &LayoutNode) -> bool {
            match node {
                LayoutNode::Leaf(slot) => !slot.group.is_empty(),
                LayoutNode::Split(s) => grouped(&s.left) || grouped(&s.right),
            }
        }
        matches!(self.partition_windows().0, Some(Self::Split(_))) || grouped(self)
    }

    /// Give repeated slot ids a new number, since launches track windows by id.
    pub fn make_slot_ids_unique(&mut self) {
        fn visit(node: &mut LayoutNode, f: &mut impl FnMut(&mut u32)) {
            match node {
                LayoutNode::Leaf(slot) => f(&mut slot.slot_id),
                LayoutNode::Split(s) => {
                    visit(&mut s.left, f);
                    visit(&mut s.right, f);
                }
            }
        }
        let mut used = HashSet::new();
        visit(self, &mut |id| {
            used.insert(*id);
        });
        let mut seen = HashSet::new();
        visit(self, &mut |id| {
            if !seen.insert(*id) {
                *id = (1..).find(|n| !used.contains(n)).unwrap_or(*id);
                used.insert(*id);
                seen.insert(*id);
            }
        });
    }

    // Floating leaves share the editor tree, but consume no split at launch.
    pub fn partition_windows(&self) -> (Option<Self>, Vec<Self>) {
        fn project(node: &LayoutNode, floats: &mut Vec<LayoutNode>) -> Option<LayoutNode> {
            match node {
                LayoutNode::Leaf(slot) if slot.placement.mode == WindowMode::Floating => {
                    floats.push(node.clone());
                    None
                }
                LayoutNode::Leaf(_) => Some(node.clone()),
                LayoutNode::Split(s) => match (project(&s.left, floats), project(&s.right, floats))
                {
                    (Some(left), Some(right)) => Some(LayoutNode::Split(SplitNode {
                        direction: s.direction,
                        ratio: s.ratio,
                        left: Box::new(left),
                        right: Box::new(right),
                    })),
                    (left, right) => left.or(right),
                },
            }
        }
        let mut floats = Vec::new();
        (project(self, &mut floats), floats)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitNode {
    pub direction: SplitDirection,
    pub ratio: f32,
    pub left: Box<LayoutNode>,
    pub right: Box<LayoutNode>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitDirection {
    Horizontal,
    Vertical,
}

impl AppConfig {
    /// Load config from path. If the file is missing or empty, write and return a default template.
    pub fn load_or_init(path: &Path) -> Result<Self> {
        if path.exists() {
            let raw = fs::read_to_string(path)
                .with_context(|| format!("failed to read config file: {}", path.display()))?;
            if raw.trim().is_empty() {
                return Self::write_default(path);
            }
            return Self::parse(&raw, path);
        }

        Self::write_default(path)
    }

    /// Inspection commands must never create or replace a user's config.
    pub fn read_only(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        Self::parse(&raw, path)
    }

    fn parse(raw: &str, path: &Path) -> Result<Self> {
        let mut cfg: Self = toml::from_str(raw)
            .with_context(|| format!("failed to parse config file: {}", path.display()))?;
        cfg.unknown_keys = find_unknown_keys(&toml::from_str(raw)?);
        cfg.validate_tabs()?;
        cfg.warn_tab_version();
        Ok(cfg)
    }

    /// Whether the file still holds these settings. A missing file has nothing to
    /// lose, so it counts as matching. An unreadable or invalid one does not.
    pub fn matches_disk(&self, path: &Path) -> Result<bool> {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(true),
            Err(err) => {
                return Err(err).with_context(|| format!("failed to read {}", path.display()));
            }
        };
        let Ok(disk) = toml::from_str::<Self>(&raw) else {
            return Ok(false);
        };
        Ok(toml::Value::try_from(&disk)? == toml::Value::try_from(self)?)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.ensure_parent(path)?;
        let serialized = toml::to_string_pretty(self).context("failed to serialize config")?;
        match fs::read(path) {
            Ok(previous) if previous == serialized.as_bytes() => return Ok(()),
            Ok(previous) if !previous.is_empty() => {
                backup_config(path, &previous)
                    .with_context(|| format!("failed to back up {}", path.display()))?;
            }
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| format!("failed to read {}", path.display()));
            }
        }
        write_atomic(path, &serialized)
            .with_context(|| format!("failed to write config file: {}", path.display()))
    }

    fn write_default(path: &Path) -> Result<Self> {
        let cfg = Self::default_template();
        cfg.save(path)?;
        Ok(cfg)
    }

    fn ensure_parent(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create config dir: {}", parent.display()))?;
        }
        Ok(())
    }

    fn default_template() -> Self {
        let layout = LayoutNode::Split(SplitNode {
            direction: SplitDirection::Horizontal,
            ratio: 1.2,
            left: Box::new(LayoutNode::Leaf(WindowSlot {
                placement: Default::default(),
                slot_id: 1,
                command: String::from(r#"code -n "$HOME/ws/demo""#),
                cwd: None,
                env: HashMap::new(),
                wait_after_ms: None,
                launch_timeout_ms: None,
                group: Vec::new(),
                match_class: None,
            })),
            right: Box::new(LayoutNode::Leaf(WindowSlot {
                placement: Default::default(),
                slot_id: 2,
                command: String::from(
                    r#"omarchy-launch-browser --new-window "https://example.com""#,
                ),
                cwd: None,
                env: HashMap::new(),
                wait_after_ms: None,
                launch_timeout_ms: None,
                group: Vec::new(),
                match_class: None,
            })),
        });

        let workset = Workset {
            id: "sample".into(),
            name: "Sample Workset".into(),
            desc: "Code + Browser example".into(),
            workspace: Some(String::new()),
            monitor: None,
            commands: vec![
                String::from(r#"code -n "$HOME/ws/demo""#),
                String::from(r#"omarchy-launch-browser --new-window "https://example.com""#),
            ],
            cwd: None,
            env: HashMap::new(),
            layout: Some(layout),
            workspaces: Vec::new(),
            reuse: false,
            silent: false,
        };

        Self {
            version: 1,
            default_tab: None,
            show_all_tab: None,
            all_tab_position: None,
            tabs: Vec::new(),
            worksets: vec![workset],
            unknown_keys: Vec::new(),
        }
    }
}

impl AppConfig {
    fn validate_tabs(&self) -> Result<()> {
        let mut ids = HashSet::new();
        for tab in &self.tabs {
            if tab.id.trim().is_empty() {
                bail!("tab id must not be empty");
            }
            if tab.label.trim().is_empty() {
                bail!("tab label must not be empty (id: {})", tab.id);
            }
            if !ids.insert(tab.id.clone()) {
                bail!("duplicate tab id found: {}", tab.id);
            }
        }
        Ok(())
    }

    pub fn warn_unknown_keys(&self) {
        for key in &self.unknown_keys {
            eprintln!("warning: ignored {key}");
        }
    }

    fn warn_tab_version(&self) {
        if self.version <= 1 && !self.tabs.is_empty() {
            eprintln!("warning: config version <=1 with [[tab]] entries; enabling tab feature");
        }
        if matches!(self.show_all_tab, Some(false)) {
            eprintln!("warning: show_all_tab is deprecated and ignored (All tab is always shown)");
        }
        if self.all_tab_position.is_some() {
            eprintln!(
                "warning: all_tab_position is deprecated and ignored (All tab is always last)"
            );
        }
    }
}

// Serde cannot report unknown fields inside tagged or flattened types, so check
// names here. A test keeps these lists in step with the structs.
fn find_unknown_keys(root: &toml::Table) -> Vec<String> {
    const ROOT: &[&str] = &[
        "version",
        "default_tab",
        "show_all_tab",
        "all_tab_position",
        "tab",
        "workset",
    ];
    const TAB: &[&str] = &["id", "label", "worksets", "include_unassigned"];
    const ENTRY: &[&str] = &["workspace", "monitor", "commands", "cwd", "env", "layout"];
    const WORKSET: &[&str] = &["id", "name", "desc", "workspaces", "reuse", "silent"];
    const SPLIT: &[&str] = &["type", "direction", "ratio", "left", "right"];
    const LEAF: &[&str] = &[
        "type",
        "mode",
        "width",
        "height",
        "x",
        "y",
        "slot_id",
        "command",
        "cwd",
        "env",
        "wait_after_ms",
        "launch_timeout_ms",
        "group",
        "match_class",
    ];

    fn check(table: &toml::Table, known: &[&[&str]], at: &str, out: &mut Vec<String>) {
        for key in table.keys() {
            if !known.iter().any(|names| names.contains(&key.as_str())) {
                out.push(format!("unknown setting '{key}' in {at}"));
            }
        }
    }
    fn tables<'a>(parent: &'a toml::Table, key: &str) -> impl Iterator<Item = &'a toml::Table> {
        parent
            .get(key)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_table)
    }
    fn layout(parent: &toml::Table, key: &str, at: &str, out: &mut Vec<String>) {
        let Some(node) = parent.get(key).and_then(toml::Value::as_table) else {
            return;
        };
        if node.get("type").and_then(toml::Value::as_str) == Some("split") {
            check(node, &[SPLIT], &format!("{at} split"), out);
            layout(node, "left", at, out);
            layout(node, "right", at, out);
        } else {
            let id = node.get("slot_id").map(ToString::to_string);
            let at = format!("{at} slot #{}", id.unwrap_or_default());
            check(node, &[LEAF], &at, out);
        }
    }

    let mut out = Vec::new();
    check(root, &[ROOT], "the config", &mut out);
    let name = |table: &toml::Table| {
        let id = table.get("id").and_then(toml::Value::as_str);
        id.unwrap_or_default().to_string()
    };
    for tab in tables(root, "tab") {
        check(tab, &[TAB], &format!("tab '{}'", name(tab)), &mut out);
    }
    for ws in tables(root, "workset") {
        let at = format!("workset '{}'", name(ws));
        check(ws, &[WORKSET, ENTRY], &at, &mut out);
        layout(ws, "layout", &at, &mut out);
        for (i, entry) in tables(ws, "workspaces").enumerate() {
            let at = format!("{at} entry {}", i + 1);
            check(entry, &[ENTRY], &at, &mut out);
            layout(entry, "layout", &at, &mut out);
        }
    }
    out
}

fn default_version() -> u32 {
    1
}

pub fn default_config_path() -> PathBuf {
    let home = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    home.join(".config").join("hyprsets").join("hyprsets.toml")
}

const BACKUP_COUNT: usize = 5;

fn backup_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".bak.{index}"));
    name.into()
}

fn backup_config(path: &Path, previous: &[u8]) -> Result<()> {
    let backup = |index| backup_path(path, index);
    for index in 1..=BACKUP_COUNT {
        let dest = backup(index);
        match dest.symlink_metadata() {
            Ok(meta) if !meta.is_file() => bail!("invalid backup path {}", dest.display()),
            Err(err) if err.kind() != ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
    }
    for index in (1..BACKUP_COUNT).rev() {
        match fs::rename(backup(index), backup(index + 1)) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    write_atomic(&backup(1), previous)
}

// Renaming over a symlink would replace the link, so find the file it points to.
// Unlike canonicalize, this also works when that file does not exist yet.
fn follow_symlinks(path: &Path) -> Result<PathBuf> {
    let mut resolved = path.to_path_buf();
    for _ in 0..40 {
        let Ok(target) = fs::read_link(&resolved) else {
            return Ok(resolved);
        };
        resolved = match resolved.parent() {
            Some(parent) => parent.join(target),
            None => target,
        };
    }
    bail!("too many levels of symlinks: {}", path.display())
}

pub(crate) fn write_atomic(path: &Path, contents: impl AsRef<[u8]>) -> Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let path = &follow_symlinks(path)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("hyprsets");
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp_path)
        .with_context(|| format!("failed to create temp file: {}", tmp_path.display()))?;
    if let Err(err) = file.write_all(contents.as_ref()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err)
            .with_context(|| format!("failed to write temp file: {}", tmp_path.display()));
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| {
            format!(
                "failed to rename temp file {} to {}",
                tmp_path.display(),
                path.display()
            )
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_failure_preserves_the_original_config() {
        let dir =
            std::env::temp_dir().join(format!("hyprsets-backup-test-{}", rand::random::<u64>()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("custom.toml");
        let original = "# keep this comment\nworkset = []\n";
        fs::write(&path, original).unwrap();
        fs::create_dir(backup_path(&path, 1)).unwrap();
        assert!(AppConfig::default_template().save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn write_atomic_creates_the_target_of_a_dangling_symlink_and_rejects_loops() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("hyprsets-link-{}", rand::random::<u64>()));
        fs::create_dir(&dir).unwrap();
        let link = dir.join("link.toml");
        symlink("real.toml", &link).unwrap();
        write_atomic(&link, "saved").unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(dir.join("real.toml")).unwrap(), "saved");

        let cycle = dir.join("cycle.toml");
        symlink("cycle.toml", &cycle).unwrap();
        assert!(write_atomic(&cycle, "lost").is_err());
        assert!(cycle.is_symlink());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn app_config_save_is_atomic_and_cleans_up_temp_files() {
        let dir = std::env::temp_dir().join(format!("hyprsets-config-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("hyprsets.toml");

        let cfg = AppConfig::default_template();
        cfg.save(&path).expect("initial save should succeed");
        let loaded = AppConfig::load_or_init(&path).expect("reload should succeed");
        assert_eq!(loaded.worksets.len(), 1);
        assert_eq!(loaded.worksets[0].id, "sample");

        let mut updated = loaded;
        updated.worksets[0].name = "Updated Name".into();
        updated.save(&path).expect("overwrite save should succeed");
        let reloaded = AppConfig::load_or_init(&path).expect("second reload should succeed");
        assert_eq!(reloaded.worksets[0].name, "Updated Name");

        let mut entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(entries, vec!["hyprsets.toml", "hyprsets.toml.bak.1"]);
        let backup = backup_path(&path, 1);
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            toml::to_string_pretty(&cfg).unwrap()
        );
        updated.save(&path).unwrap();
        assert!(!backup_path(&path, 2).exists());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&backup).unwrap().permissions().mode() & 0o077,
            0
        );
        for n in 0..7 {
            updated.worksets[0].name = format!("Revision {n}");
            updated.save(&path).unwrap();
        }
        for n in 1..=5 {
            let saved = AppConfig::read_only(&backup_path(&path, n)).unwrap();
            assert_eq!(saved.worksets[0].name, format!("Revision {}", 6 - n));
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 6);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_setting_we_save_is_known() {
        let text = |s: &str| Some(s.to_string());
        let env = HashMap::from([("ANY".to_string(), "1".to_string())]);
        // No `..Default::default()`: a new field must be added here.
        let leaf = LayoutNode::Leaf(WindowSlot {
            placement: Placement {
                mode: WindowMode::Floating,
                width: Some(1),
                height: Some(1),
                x: Some(1),
                y: Some(1),
            },
            slot_id: 1,
            command: "a".into(),
            cwd: Some("/".into()),
            env: env.clone(),
            wait_after_ms: Some(1),
            launch_timeout_ms: Some(1),
            group: vec!["b".into()],
            match_class: text("c"),
        });
        let layout = Some(LayoutNode::Split(SplitNode {
            direction: SplitDirection::Vertical,
            ratio: 1.0,
            left: Box::new(leaf.clone()),
            right: Box::new(leaf),
        }));
        let entry = WorkspaceEntry {
            workspace: text("1"),
            monitor: text("DP-1"),
            commands: vec!["a".into()],
            cwd: Some("/".into()),
            env: env.clone(),
            layout: layout.clone(),
        };
        let mut cfg = AppConfig {
            version: 2,
            default_tab: text("t"),
            show_all_tab: Some(true),
            all_tab_position: Some(AllTabPosition::First),
            tabs: vec![TabConfig {
                id: "t".into(),
                label: "T".into(),
                worksets: vec!["w".into()],
                include_unassigned: true,
            }],
            worksets: vec![Workset {
                id: "w".into(),
                name: "W".into(),
                desc: "d".into(),
                workspace: text("1"),
                monitor: text("DP-1"),
                commands: vec!["a".into()],
                cwd: Some("/".into()),
                env,
                layout,
                workspaces: vec![entry],
                reuse: true,
                silent: true,
            }],
            unknown_keys: Vec::new(),
        };
        let raw = toml::Table::try_from(&cfg).unwrap();
        assert_eq!(find_unknown_keys(&raw), Vec::<String>::new());
        cfg.unknown_keys.push("never saved".into());
        assert_eq!(toml::Table::try_from(&cfg).unwrap(), raw);
    }

    #[test]
    fn config_backward_compatible_with_v1_and_v2_toml() {
        let legacy_toml = r#"
version = 2

[[tab]]
id = "work"
label = "Work"
worksets = ["dev"]

[[workset]]
id = "dev"
name = "Dev"
desc = "Legacy workset"
workspace = "2"
commands = ["code", "firefox"]

[workset.layout]
type = "leaf"
slot_id = 1
command = "code"
"#;
        let cfg: AppConfig = toml::from_str(legacy_toml).expect("legacy TOML should parse");
        assert_eq!(cfg.worksets.len(), 1);
        let ws = &cfg.worksets[0];
        assert_eq!(ws.monitor, None);
        assert!(ws.workspaces.is_empty());
        assert!(!ws.reuse);
        assert!(!ws.silent);
        match ws.layout.as_ref().unwrap() {
            LayoutNode::Leaf(slot) => {
                assert!(slot.group.is_empty());
                assert_eq!(slot.match_class, None);
            }
            _ => panic!("expected leaf"),
        }

        let serialized = toml::to_string_pretty(&cfg).expect("serialization should succeed");
        assert!(!serialized.contains("reuse = false"));
        assert!(!serialized.contains("silent = false"));
        assert!(!serialized.contains("monitor ="));
    }

    #[test]
    fn config_parses_new_p2_fields_and_default_template_is_clean() {
        let p2_toml = r#"
version = 2

[[workset]]
id = "multi"
name = "Multi"
desc = "Multi-workspace with monitor, group, reuse, silent"
monitor = "DP-1"
reuse = true
silent = true

[[workset.workspaces]]
workspace = "1"
monitor = "eDP-1"
commands = ["firefox"]

[[workset.workspaces]]
workspace = "name:code"

[workset.workspaces.layout]
type = "leaf"
slot_id = 1
command = "code"
group = ["kitty", "btop"]
match_class = "Code"
"#;
        let cfg: AppConfig = toml::from_str(p2_toml).expect("p2 TOML should parse");
        let ws = &cfg.worksets[0];
        assert_eq!(ws.monitor.as_deref(), Some("DP-1"));
        assert!(ws.reuse);
        assert!(ws.silent);
        assert_eq!(ws.workspaces.len(), 2);
        assert_eq!(ws.workspaces[0].workspace.as_deref(), Some("1"));
        assert_eq!(ws.workspaces[0].monitor.as_deref(), Some("eDP-1"));
        assert_eq!(ws.workspaces[0].commands, vec!["firefox"]);
        match ws.workspaces[1].layout.as_ref().unwrap() {
            LayoutNode::Leaf(slot) => {
                assert_eq!(slot.group, vec!["kitty", "btop"]);
                assert_eq!(slot.match_class.as_deref(), Some("Code"));
            }
            _ => panic!("expected leaf"),
        }

        let default_cfg = AppConfig::default_template();
        let default_cmds = &default_cfg.worksets[0].commands;
        assert_eq!(default_cmds.len(), 2);
        assert!(
            default_cmds.iter().all(|c| !c.contains("hyprctl dispatch")),
            "default template must not contain obsolete hyprctl dispatch commands"
        );
    }
}
