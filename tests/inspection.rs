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

#[test]
fn clean_rejects_invalid_later_workspace_before_any_dispatch() {
    let dir = Sandbox::new();
    dir.executable("hyprctl", "#!/bin/sh\n: > called");
    dir.write(
        "sets.toml",
        r#"
[[workset]]
id="demo"
name="Demo"
desc=""
[[workset.workspaces]]
workspace="1"
commands=["true"]
[[workset.workspaces]]
workspace="2"
[workset.workspaces.layout]
type="leaf"
slot_id=1
command="true"
group=["missing-app"]
"#,
    );
    let out = dir.run(&["run", "demo", "--clean", "--silent"]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    assert!(
        err.contains("entry 2") && err.contains("missing-app"),
        "{err}"
    );
    assert!(!dir.0.join("called").exists());
}

#[test]
fn clean_waits_for_original_window_and_ignores_replacement() {
    let dir = Sandbox::new();
    dir.write(
        "sets.toml",
        r#"
[[workset]]
id="demo"
name="Demo"
desc=""
workspace="1"
commands=["true"]
"#,
    );
    dir.executable(
        "hyprctl",
        r#"#!/bin/sh
case "$*" in
"monitors -j") echo '[]' ;;
"clients -j")
    if [ ! -f closing ]; then
        echo '[{"address":"0xa","pid":9999999,"workspace":{"id":1}}]'
    elif [ ! -f moved ]; then
        : > moved
        echo '[{"address":"0xa","pid":9999999,"workspace":{"id":2}}]'
    else
        : > replaced
        echo '[{"address":"0xa","pid":9999998,"workspace":{"id":1}}]'
    fi ;;
eval*window.close*0xa*) : > closing; echo ok ;;
eval*exec_cmd*) test -f replaced && echo ok ;;
*) exit 1 ;;
esac
"#,
    );
    let out = dir.run(&["run", "demo", "--clean", "--silent"]);
    assert!(out.status.success(), "{out:?}");
    assert!(dir.0.join("replaced").exists());
    let log = String::from_utf8(out.stdout).unwrap();
    assert!(
        log.contains("[Workspace 1/1] 1")
            && log.contains("[Command 1/1]")
            && log.contains("Launch complete"),
        "{log}"
    );
}

#[test]
fn capture_all_includes_named_workspaces_and_excludes_specials() {
    let dir = Sandbox::new();
    dir.executable(
        "hyprctl",
        r#"#!/bin/sh
case "$*" in
"monitors -j") echo '[{"id":1,"name":"DP-1"}]' ;;
"clients -j") echo '[
{"address":"0xa","monitor":1,"class":"chromium","workspace":{"id":-1337,"name":"work"}},
{"address":"0xb","monitor":1,"class":"chromium","workspace":{"id":0,"name":"specialty"}},
{"address":"0xc","monitor":1,"class":"chromium","workspace":{"id":-99,"name":"special:chat"}},
{"address":"0xd","monitor":1,"class":"chromium","workspace":{"id":-98,"name":"special"}},
{"address":"0xe","monitor":1,"class":"chromium","workspace":{"id":0,"name":""}}
]' ;;
*) exit 1 ;;
esac
"#,
    );
    let out = dir.run(&["capture", "demo", "--all-workspaces", "--dry-run"]);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("name:work") && text.contains("name:specialty"),
        "{text}"
    );
    assert_eq!(text.matches("DP-1").count(), 2, "{text}");
}

const SLOT: &str = r#"
[[workset]]
id="demo"
name="Demo"
desc=""
workspace="1"
[workset.layout]
type="leaf"
slot_id=1
command="true"
match_class="Notes"
"#;

#[test]
fn invalid_geometry_stops_even_keep_before_hyprctl() {
    let dir = Sandbox::new();
    dir.executable("hyprctl", "#!/bin/sh\n: > called");
    for fields in [
        "width=500",
        "mode='tiled'\nx=0\ny=0",
        "mode='floating'\nx=12",
        "mode='floating'\nheight=0",
        "mode='floating'\nwidth=-1",
        "mode='other'",
    ] {
        dir.write("sets.toml", &format!("{SLOT}{fields}"));
        for args in [&["validate"][..], &["run", "demo", "--keep"]] {
            let out = dir.run(args);
            assert!(!out.status.success(), "{fields}: {out:?}");
        }
    }
    assert!(!dir.0.join("called").exists());
}

#[test]
fn floating_dispatch_targets_new_and_reused_clients() {
    let dir = Sandbox::new();
    dir.executable("hyprctl",r#"#!/bin/sh
case "$*" in
"monitors -j") echo '[{"id":3,"x":-1600,"y":80,"focused":true,"activeWorkspace":{"id":1,"name":"1"}}]' ;;
"activewindow -j") echo '{"address":"0xaa","workspace":{"id":1,"name":"1"}}' ;;
"clients -j")
    if [ -f launched ]; then
        echo '[{"address":"0xaa","monitor":3,"class":"Notes","workspace":{"id":1,"name":"1"},"size":[500,400]}]'
    else echo '[]'
    fi ;;
eval*)
    echo "$*" >> actions
    case "$*" in *exec_cmd*) : > launched ;; esac
    echo ok ;;
*) exit 1 ;;
esac
"#);
    dir.write("sets.toml", &format!("{SLOT}mode='floating'\nwidth=640"));
    let out = dir.run(&["run", "demo", "--keep"]);
    assert!(out.status.success(), "{out:?}");
    let log = fs::read_to_string(dir.0.join("actions")).unwrap();
    assert!(log.contains("window.float({ action = \"on\", window = \"address:0xaa\""));
    assert!(log.contains("window.resize({ x = 640, y = 400"));
    assert!(log.contains("window.center({ window = \"address:0xaa\""));
    dir.write("actions", "");
    dir.write("sets.toml", &format!("{SLOT}mode='floating'\nx=120\ny=-20"));
    let preview = dir.run(&["run", "demo", "--keep", "--reuse", "--dry-run"]);
    let text = String::from_utf8(preview.stdout).unwrap();
    assert!(
        text.contains("Floating auto×auto at 120,-20") && text.contains("would reuse Notes"),
        "{text}"
    );
    assert_eq!(fs::read_to_string(dir.0.join("actions")).unwrap(), "");
    let out = dir.run(&["run", "demo", "--keep", "--reuse"]);
    assert!(out.status.success(), "{out:?}");
    let log = fs::read_to_string(dir.0.join("actions")).unwrap();
    assert!(
        log.contains(
            "window.move({ x = -1480, y = 60, relative = false, window = \"address:0xaa\""
        ),
        "{log}"
    );
    assert!(!log.contains("exec_cmd") && !log.contains("resize") && !log.contains("center"));
    for mode in ["default", "tiled"] {
        dir.write("actions", "");
        dir.write("sets.toml", &format!("{SLOT}mode='{mode}'"));
        let out = dir.run(&["run", "demo", "--keep", "--reuse"]);
        assert!(out.status.success(), "{out:?}");
        let log = fs::read_to_string(dir.0.join("actions")).unwrap();
        assert_eq!(log.contains("window.float"), mode == "tiled");
        assert!(!log.contains("action = \"on\""));
    }
}

#[test]
fn floating_slot_does_not_consume_a_split_or_the_first_reuse_match() {
    let dir = Sandbox::new();
    dir.write(
        "sets.toml",
        r#"
[[workset]]
id="demo"
name="Demo"
desc=""
workspace="1"
[workset.layout]
type="split"
direction="horizontal"
ratio=1.0
[workset.layout.left]
type="leaf"
slot_id=1
command="true"
match_class="Notes"
mode="floating"
[workset.layout.right]
type="leaf"
slot_id=2
command="true"
match_class="Notes"
mode="tiled"
wait_after_ms=0
"#,
    );
    dir.executable("hyprctl",r#"#!/bin/sh
case "$*" in
"monitors -j") echo '[{"focused":true,"activeWorkspace":{"id":1,"name":"1"}}]' ;;
"activewindow -j") echo '{"address":"0xa","workspace":{"id":1,"name":"1"}}' ;;
"clients -j") echo '[{"address":"0xa","class":"Notes","workspace":{"id":1}},{"address":"0xb","class":"Notes","workspace":{"id":1}}]' ;;
eval*) echo "$*" >> actions; echo ok ;;
*) exit 1 ;;
esac
"#);
    let out = dir.run(&["run", "demo", "--keep", "--reuse"]);
    assert!(out.status.success(), "{out:?}");
    let log = fs::read_to_string(dir.0.join("actions")).unwrap();
    assert!(
        log.contains("action = \"off\", window = \"address:0xa\"")
            && log.contains("action = \"on\", window = \"address:0xb\""),
        "{log}"
    );
    assert!(
        !log.contains("preselect") && !log.contains("splitratio"),
        "{log}"
    );
}

#[test]
fn missing_windows_do_not_stop_later_slots_tabs_or_workspaces() {
    let dir = Sandbox::new();
    // Slot 1 is the leftmost anchor, so slot 2 has to take over its place.
    dir.write(
        "sets.toml",
        r#"
[[workset]]
id="demo"
name="Demo"
desc=""
[[workset.workspaces]]
workspace="1"
[workset.workspaces.layout]
type="split"
direction="horizontal"
ratio=3.0
[workset.workspaces.layout.left]
type="split"
direction="vertical"
ratio=1.0
[workset.workspaces.layout.left.left]
type="leaf"
slot_id=1
command="app-missing"
launch_timeout_ms=150
[workset.workspaces.layout.left.right]
type="leaf"
slot_id=2
command="app-b"
[workset.workspaces.layout.right]
type="leaf"
slot_id=3
command="app-c"
launch_timeout_ms=150
group=["tab-missing", "app-d"]
[[workset.workspaces]]
workspace="2"
[workset.workspaces.layout]
type="leaf"
slot_id=1
command="app-e"
"#,
    );
    dir.executable(
        "hyprctl",
        r#"#!/bin/sh
ws=1
[ -f on-2 ] && ws=2
case "$*" in
"monitors -j") echo "[{\"focused\":true,\"activeWorkspace\":{\"id\":$ws,\"name\":\"$ws\"}}]" ;;
"activewindow -j") echo '{}' ;;
"clients -j")
    out=
    for app in b c d e; do
        w=1
        [ $app = e ] && w=2
        [ -f open-$app ] && out="$out${out:+,}{\"address\":\"0x$app\",\"class\":\"app-$app\",\"workspace\":{\"id\":$w,\"name\":\"$w\"}}"
    done
    echo "[$out]" ;;
eval*)
    echo "$*" >> actions
    case "$*" in *'focus({ workspace = "2"'*) : > on-2 ;; esac
    for app in b c d e; do
        case "$*" in *exec_cmd*"app-$app"*) : > open-$app ;; esac
    done
    echo ok ;;
*) exit 1 ;;
esac
"#,
    );
    let out = dir.run(&["run", "demo", "--keep"]);
    let err = String::from_utf8(out.stderr).unwrap();
    let log = fs::read_to_string(dir.0.join("actions")).unwrap();
    assert!(!out.status.success(), "missing windows must be reported");
    for expected in ["slot #1", "app-missing", "tab-missing"] {
        assert!(err.contains(expected), "{expected} missing in {err}");
    }

    let at = |text: &str| {
        log.find(text)
            .unwrap_or_else(|| panic!("{text} missing in {log}"))
    };
    let order = [
        at("app-missing"),
        at("app-b"),
        at("preselect r"),
        at("app-c"),
        at("splitratio 1.500 exact"),
        at("tab-missing"),
        at("app-d"),
        at("app-e"),
    ];
    assert!(order.is_sorted(), "{order:?} in {log}");
    // The inner split has only one window left, so it must not be applied.
    assert!(!log.contains("preselect d"), "{log}");
    assert_eq!(log.matches("splitratio").count(), 1, "{log}");
    assert_eq!(log.matches("exec_cmd").count(), 6, "{log}");
}

#[test]
fn zero_launch_timeout_is_invalid() {
    let dir = Sandbox::new();
    dir.executable("true", "#!/bin/sh\n");
    dir.write("sets.toml", &format!("{SLOT}launch_timeout_ms=0"));
    let out = dir.run(&["validate"]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    assert!(err.contains("launch_timeout_ms"), "{err}");
}

#[test]
fn capture_updates_the_target_of_a_symlinked_config() {
    let dir = Sandbox::new();
    dir.executable(
        "hyprctl",
        r#"#!/bin/sh
case "$*" in
"monitors -j") echo '[{"id":1,"name":"DP-1"}]' ;;
"clients -j") echo '[{"address":"0xa","monitor":1,"class":"chromium","workspace":{"id":1,"name":"1"}}]' ;;
*) exit 1 ;;
esac
"#,
    );
    fs::create_dir(dir.0.join("dotfiles")).unwrap();
    dir.write("dotfiles/real.toml", SLOT);
    // Two hops, with relative targets as stow creates them.
    std::os::unix::fs::symlink("real.toml", dir.0.join("dotfiles/link.toml")).unwrap();
    std::os::unix::fs::symlink("dotfiles/link.toml", dir.0.join("sets.toml")).unwrap();

    let out = dir.run(&["capture", "new", "--workspace", "1"]);
    assert!(out.status.success(), "{out:?}");
    for link in ["sets.toml", "dotfiles/link.toml"] {
        assert!(dir.0.join(link).is_symlink(), "{link} was replaced");
    }
    let saved = fs::read_to_string(dir.0.join("dotfiles/real.toml")).unwrap();
    assert!(
        saved.contains("\"demo\"") && saved.contains("\"new\""),
        "{saved}"
    );
    // Backups stay beside the link, out of the dotfiles directory.
    assert!(dir.0.join("sets.toml.bak.1").is_file());
    assert_eq!(fs::read_dir(dir.0.join("dotfiles")).unwrap().count(), 2);
}

/// A stub session with stateful focus, special workspaces and windows. Launching
/// `foot -a <class>` opens a window on the workspace in its launch rule.
const SESSION: &str = r#"#!/bin/bash
ws=1; [ -f ws ] && ws=$(<ws)
special=; [ -f special ] && special=$(<special)
[ -f windows ] && mapfile -t all < windows
save() { printf '%s\n' "${all[@]}" > windows; }
case "$*" in
"monitors -j") echo "[{\"id\":0,\"name\":\"DP-1\",\"focused\":true,\"activeWorkspace\":{\"id\":$ws,\"name\":\"$ws\"},\"specialWorkspace\":{\"id\":0,\"name\":\"$special\"}}]" ;;
"activewindow -j") echo '{}' ;;
"clients -j") IFS=,; echo "[${all[*]}]" ;;
"getoption dwindle:preserve_split") [ -f no-preserve ] && echo "bool: false" || echo "bool: true" ;;
eval*)
    echo "$2" >> actions
    if [[ $2 =~ 'focus({ workspace = "'([0-9]+) ]]; then echo "${BASH_REMATCH[1]}" > ws
    elif [[ $2 =~ 'toggle_special('\"?([a-z]*) ]]; then
        name=special:${BASH_REMATCH[1]:-special}
        [ "$special" = "$name" ] && : > special || echo "$name" > special
    elif [[ $2 =~ 'foot -a '([a-z]+) ]]; then
        class=${BASH_REMATCH[1]}; on=${special:-$ws}; tag=
        n=1; [ -f count ] && n=$(($(<count) + 1)); echo $n > count
        [[ $2 =~ 'workspace = "'([^\" ]+) ]] && on=${BASH_REMATCH[1]}
        [[ $2 =~ 'tag = "+'([^\"]+) ]] && tag=",\"${BASH_REMATCH[1]}*\""
        all+=("{\"address\":\"0x$class$n\",\"class\":\"$class\",\"size\":[9,9],\"tags\":[\"\"$tag],\"workspace\":{\"id\":0,\"name\":\"$on\"}}")
        save
    elif [[ $2 =~ 'address:'(0x[a-z0-9]+) ]]; then
        address="\"${BASH_REMATCH[1]}\""
        for i in "${!all[@]}"; do
            [[ ${all[i]} == *"$address"* ]] || continue
            if [[ $2 =~ 'tag = "+'([^\"]+) ]]; then all[i]=${all[i]/'[""'/'["","'${BASH_REMATCH[1]}'"'}
            elif [[ $2 =~ 'tag = "-'([^\"]+) ]]; then all[i]=${all[i]/',"'"${BASH_REMATCH[1]}"'"'/}
            elif [[ $2 =~ 'move({ workspace = "'([^\"]+) ]]; then all[i]="${all[i]%\"name\"*}\"name\":\"${BASH_REMATCH[1]}\"}}"
            elif [[ $2 == *window.close* ]]; then unset "all[i]"
            fi
        done
        save
    fi
    echo ok ;;
*) exit 1 ;;
esac
"#;

impl Sandbox {
    fn session(config: &str) -> Self {
        let dir = Self::new();
        dir.executable("hyprctl", SESSION);
        dir.executable("foot", "#!/bin/sh\n");
        dir.write("sets.toml", config);
        dir
    }
    fn log(&self) -> String {
        fs::read_to_string(self.0.join("actions")).unwrap_or_default()
    }
}

fn leaf(at: &str, id: u32, class: &str, extra: &str) -> String {
    format!(
        "[{at}]\ntype=\"leaf\"\nslot_id={id}\ncommand=\"foot -a {class}\"\nmatch_class=\"{class}\"\nwait_after_ms=0\n{extra}\n"
    )
}

fn split_workset(workspace: &str, ids: [u32; 2]) -> String {
    format!(
        "[[workset]]\nid=\"demo\"\nname=\"Demo\"\ndesc=\"\"\nworkspace=\"{workspace}\"\n[workset.layout]\ntype=\"split\"\ndirection=\"horizontal\"\nratio=1.0\n{}{}",
        leaf("workset.layout.left", ids[0], "left", ""),
        leaf("workset.layout.right", ids[1], "right", "")
    )
}

fn leaf_workset(workspace: &str, extra: &str) -> String {
    format!(
        "[[workset]]\nid=\"demo\"\nname=\"Demo\"\ndesc=\"\"\nworkspace=\"{workspace}\"\n{}",
        leaf("workset.layout", 1, "solo", extra)
    )
}

#[test]
fn silent_launch_leaves_focus_alone_unless_a_split_or_group_needs_it() {
    for workspace in ["4", "special:pad"] {
        for extra in ["mode=\"floating\"", ""] {
            let dir = Sandbox::session(&leaf_workset(workspace, extra));
            let out = dir.run(&["run", "demo", "--keep", "--silent"]);
            assert!(out.status.success(), "{out:?}");
            let log = dir.log();
            assert!(log.contains(&format!("workspace = \"{workspace} silent\"")));
            assert!(
                !log.contains("focus(") && !log.contains("toggle_special"),
                "{log}"
            );
        }
    }
    let dir = Sandbox::session(&split_workset("4", [1, 2]));
    assert!(
        dir.run(&["run", "demo", "--keep", "--silent"])
            .status
            .success()
    );
    assert!(dir.log().contains("focus({ workspace = \"4\""));
    assert_eq!(fs::read_to_string(dir.0.join("ws")).unwrap().trim(), "1");
}

#[test]
fn silent_split_on_a_special_workspace_hides_it_again() {
    let dir = Sandbox::session(&split_workset("special:pad", [1, 2]));
    let out = dir.run(&["run", "demo", "--keep", "--silent"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read_to_string(dir.0.join("special")).unwrap(), "");

    // One that was already open stays open.
    dir.write("special", "special:pad\n");
    let out = dir.run(&["run", "demo", "--keep", "--silent"]);
    assert!(out.status.success(), "{out:?}");
    let special = fs::read_to_string(dir.0.join("special")).unwrap();
    assert_eq!(special.trim(), "special:pad");
}

#[test]
fn unnamed_special_workspace_uses_the_name_hyprland_reports() {
    let dir = Sandbox::session(&leaf_workset("special", ""));
    let out = dir.run(&["run", "demo", "--keep"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn keep_launch_warns_and_still_opens_slots_with_duplicate_ids() {
    let dir = Sandbox::session(&split_workset("4", [1, 1]));
    let out = dir.run(&["run", "demo", "--keep"]);
    assert!(out.status.success(), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("duplicate slot id"), "{err}");
    assert_eq!(dir.log().matches("exec_cmd").count(), 2, "{}", dir.log());
}

#[test]
fn split_launch_warns_when_hyprland_ignores_directions() {
    let dir = Sandbox::session(&split_workset("4", [1, 2]));
    let warned = |mode| {
        let out = dir.run(&["run", "demo", mode]);
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("preserve_split")
    };
    assert!(!warned("--dry-run") && !warned("--keep"));
    dir.write("no-preserve", "");
    assert!(warned("--dry-run") && warned("--keep"));
}

#[test]
fn unknown_settings_fail_validation_and_warn_on_run() {
    let slot = leaf("workset.workspaces.layout", 1, "solo", "lunch_timeout_ms=9");
    let dir = Sandbox::session(&format!(
        "colour=1\n[[tab]]\nid=\"t\"\nlabel=\"T\"\nicon=\"x\"\n[[workset]]\nid=\"demo\"\nname=\"Demo\"\ndesc=\"\"\nresue=true\n[[workset.workspaces]]\nmontior=\"DP-1\"\n{slot}"
    ));
    let text = |args: &[&str]| String::from_utf8(dir.run(args).stderr).unwrap();
    for err in [text(&["validate"]), text(&["run", "demo", "--dry-run"])] {
        for expected in [
            "'colour' in the config",
            "'icon' in tab 't'",
            "'resue' in workset 'demo'",
            "'montior' in workset 'demo' entry 1",
            "'lunch_timeout_ms' in workset 'demo' entry 1 slot #1",
        ] {
            assert!(err.contains(expected), "{expected} missing in {err}");
        }
    }
}

#[test]
fn capture_moves_a_workset_between_tabs_and_list_shows_its_only_entry() {
    let dir = Sandbox::session(
        "version=2\n[[tab]]\nid=\"a\"\nlabel=\"A\"\nworksets=[\"demo\"]\n[[tab]]\nid=\"b\"\nlabel=\"B\"\n[[workset]]\nid=\"demo\"\nname=\"Demo\"\ndesc=\"\"\ncommands=[\"foot\"]\n",
    );
    dir.write(
        "windows",
        "{\"address\":\"0x1\",\"class\":\"chromium\",\"workspace\":{\"id\":7,\"name\":\"7\"}}\n",
    );
    let capture = [
        "capture",
        "demo",
        "--all-workspaces",
        "--force",
        "--tab",
        "b",
    ];
    assert!(dir.run(&capture).status.success());
    let out = dir.run(&["list"]);
    let list = String::from_utf8(out.stdout).unwrap();
    assert!(list.contains("ws:7 | mon:DP-1"), "{list}");
    assert!(list.contains("tabs:B(b)"), "{list}");
}

/// What a run did, as `(what it opened, addresses it reused)`.
fn outcome(out: &Output, open: &str, reuse: &str) -> (Vec<String>, Vec<String>) {
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout.clone()).unwrap();
    let opened = text
        .lines()
        .filter_map(|l| Some(l.split_once(open)?.1.into()));
    let reused = text.lines().filter(|l| l.contains(reuse)).map(|l| {
        let address = &l[l.find("(0x").unwrap() + 1..];
        address[..address.find(')').unwrap()].to_string()
    });
    (opened.collect(), reused.collect())
}

/// Run with reuse and check that the dry run promised the same thing.
fn reuse_run(dir: &Sandbox, mode: &str) -> (Vec<String>, Vec<String>) {
    let args = ["run", "demo", mode, "--reuse"];
    let dry = dir.run(&[&args[..], &["--dry-run"]].concat());
    let promised = outcome(&dry, "would launch ", "would reuse ");
    let done = outcome(&dir.run(&args), "exec: ", " reuse: ");
    assert_eq!(done, promised);
    done
}

#[test]
fn reuse_returns_identical_terminals_to_their_own_slots() {
    // Three terminals of the same class, one of them a grouped tab.
    let config = split_workset("4", [1, 2])
        .replace("match_class=\"left\"\n", "group=[\"foot -a foot\"]\n")
        .replace("match_class=\"right\"\n", "")
        .replace("foot -a left", "foot -a foot")
        .replace("foot -a right", "foot -a foot");
    let dir = Sandbox::session(&config);
    let none = Vec::<String>::new();
    let (opened, reused) = reuse_run(&dir, "--keep");
    assert_eq!((opened.len(), reused), (3, none.clone()));
    // Both slots stay out of tab groups. The tab must be free to join one.
    assert_eq!(dir.log().matches("group = \"barred\"").count(), 2);

    // List the windows in another order, on another workspace, beside a stranger.
    let file = fs::read_to_string(dir.0.join("windows")).unwrap();
    let mut windows: Vec<_> = file.lines().rev().map(String::from).collect();
    windows[0] = windows[0].replace("\"name\":\"4\"", "\"name\":\"7\"");
    let stranger = "{\"address\":\"0xfoot9\",\"class\":\"foot\",\"tags\":[\"\"],\"workspace\":{\"id\":0,\"name\":\"4\"}}";
    windows.insert(0, stranger.into());
    dir.write("windows", &(windows.join("\n") + "\n"));
    let ours = ["0xfoot1", "0xfoot2", "0xfoot3"].map(String::from).to_vec();
    assert_eq!(reuse_run(&dir, "--clean"), (none.clone(), ours.clone()));

    // Cleanup closed only the stranger, and the moved window came back.
    let file = fs::read_to_string(dir.0.join("windows")).unwrap();
    assert!(!file.contains("0xfoot9"), "{file}");
    assert_eq!(file.matches("\"name\":\"4\"").count(), 3, "{file}");

    // Editing a slot launches the new command and leaves the other slot alone.
    dir.write(
        "sets.toml",
        &config.replacen("wait_after_ms=0", "cwd=\"/\"\nwait_after_ms=0", 1),
    );
    let (opened, reused) = reuse_run(&dir, "--keep");
    assert_eq!((opened.len(), reused), (2, vec![ours[2].clone()]));
}

#[test]
fn reuse_recognises_terminals_opened_by_plain_commands() {
    let dir = Sandbox::session(
        "[[workset]]\nid=\"demo\"\nname=\"Demo\"\ndesc=\"\"\nworkspace=\"4\"\ncommands=[\"foot -a foot\"]\n",
    );
    assert_eq!(reuse_run(&dir, "--keep").0.len(), 1);
    let again = (vec![], vec!["0xfoot1".to_string()]);
    assert_eq!(reuse_run(&dir, "--keep"), again);
    assert_eq!(dir.log().matches("exec_cmd").count(), 1);
}

#[test]
fn a_window_matched_by_class_joins_the_slot_that_reuses_it() {
    let dir = Sandbox::session(&leaf_workset("4", ""));
    dir.write(
        "windows",
        "{\"address\":\"0xsolo9\",\"class\":\"solo\",\"tags\":[\"\",\"hyprsets:0ld*\",\"mine\"],\"workspace\":{\"id\":0,\"name\":\"2\"}}\n",
    );
    assert_eq!(reuse_run(&dir, "--keep").1, ["0xsolo9"]);
    let file = fs::read_to_string(dir.0.join("windows")).unwrap();
    assert!(!file.contains("0ld") && file.contains("\"mine\""), "{file}");
    assert_eq!(file.matches("hyprsets:").count(), 1, "{file}");
}

#[test]
fn a_launch_continues_when_hyprland_cannot_tag_windows() {
    let dir = Sandbox::session(&leaf_workset("4", ""));
    let refuse = "*window.tag*) echo 'no such dispatcher' ;;\neval*)";
    dir.executable("hyprctl", &SESSION.replacen("eval*)", refuse, 1));
    let out = dir.run(&["run", "demo", "--keep"]);
    assert!(out.status.success(), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("could not tag solo window"), "{err}");
}
