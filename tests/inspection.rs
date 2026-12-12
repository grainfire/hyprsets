use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
};

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("hyprsets-inspect-{}", rand::random::<u64>()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }
    fn executable(&self, file: &str, text: &str) {
        self.write(file, text);
        fs::set_permissions(self.0.join(file), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_hyprsets"))
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("XDG_RUNTIME_DIR", &self.0)
            .env("PATH", &self.0)
            .args(["-c", "sets.toml"])
            .args(args)
            .output()
            .unwrap()
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn inspection_never_initializes_config() {
    let dir = Sandbox::new();
    for args in [&["validate"][..], &["run", "demo", "--dry-run"]] {
        assert!(!dir.run(args).status.success());
        assert!(!dir.0.join("sets.toml").exists());
    }
    dir.write("sets.toml", "");
    assert!(!dir.run(&["validate"]).status.success());
    assert_eq!(fs::metadata(dir.0.join("sets.toml")).unwrap().len(), 0);
}

#[test]
fn validation_reports_nested_errors_without_running_commands() {
    let dir = Sandbox::new();
    dir.executable("hyprctl", "#!/bin/sh\n: > called");
    dir.write(
        "sets.toml",
        r#"
[[tab]]
id="work"
label="Work"
worksets=["missing"]
[[workset]]
id="demo"
name="Demo"
desc=""
commands=["hyprctl && echo hi > called"]
[[workset]]
id="demo"
name="Duplicate"
desc=""
[[workset.workspaces]]
workspace="2"
cwd="./missing"
[workset.workspaces.layout]
type="split"
direction="horizontal"
ratio=0.0
[workset.workspaces.layout.left]
type="leaf"
slot_id=1
command=" "
[workset.workspaces.layout.right]
type="leaf"
slot_id=1
command="hyprctl"
group=["missing-app"]
env={"bad-key"="private"}
"#,
    );
    let out = dir.run(&["validate"]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    for expected in [
        "unknown workset",
        "duplicate workset",
        "cwd",
        "ratio",
        "missing command",
        "duplicate slot",
        "group 1",
        "missing-app",
        "bad-key",
    ] {
        assert!(err.contains(expected), "{expected} missing in {err}");
    }
    assert!(!err.contains("private"));
    assert!(!dir.0.join("called").exists());
}

#[test]
fn clean_preview_uses_only_queries_and_reserves_later_slots() {
    let dir = Sandbox::new();
    dir.executable("hyprctl",r#"#!/bin/sh
echo "$@" >> queries
case "$*" in
"clients -j") echo '[{"address":"0xa","class":"Browser","workspace":{"name":"special:scratchpad"}},{"address":"0xb","class":"Notes","workspace":{"name":"special:scratchpad"}},{"address":"0xc","class":"Console","workspace":{"name":"special:qconsole"}}]' ;;
"monitors -j") echo '[{"name":"DP-1","description":"Desk"}]' ;;
*) exit 1 ;;
esac
"#);
    dir.executable("app", "#!/bin/sh\n: > called");
    let config = r#"
[[workset]]
id="demo"
name="Demo"
desc=""
monitor="Desk"
reuse=true
[[workset.workspaces]]
workspace="special:scratchpad"
commands=["app"]
[[workset.workspaces]]
workspace="2"
[workset.workspaces.layout]
type="leaf"
slot_id=1
command="app"
match_class="Browser"
group=["app --tab"]
"#;
    dir.write("sets.toml", config);
    let validate = dir.run(&["validate"]);
    assert!(validate.status.success(), "{validate:?}");
    assert!(!dir.0.join("queries").exists());
    let result = dir.run(&["run", "demo", "--clean", "--silent", "--dry-run"]);
    assert!(result.status.success(), "{result:?}");
    let text = String::from_utf8(result.stdout).unwrap();
    for expected in [
        "Would close Notes",
        "reuse Browser",
        "move from workspace special:scratchpad",
        "DP-1",
        "silent: true",
        "would launch app",
        "Group tab 1",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(!text.contains("Console") && !text.contains("close Browser"));
    assert_eq!(
        fs::read_to_string(dir.0.join("queries")).unwrap(),
        "clients -j\nmonitors -j\n"
    );
    assert!(!dir.0.join("called").exists());
    assert!(!dir.0.join("hyprsets.run.lock").exists());
    assert_eq!(fs::read_to_string(dir.0.join("sets.toml")).unwrap(), config);
}

#[test]
fn offline_preview_marks_unknown_state() {
    let dir = Sandbox::new();
    dir.write(
        "sets.toml",
        r#"
[[workset]]
id="demo"
name="Demo"
desc=""
commands=["echo test"]
"#,
    );
    let out = dir.run(&["run", "demo", "--reuse", "--dry-run"]);
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("may launch echo test")
    );
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("reuse unknown")
    );
}
