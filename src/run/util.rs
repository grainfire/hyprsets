use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

use anyhow::{Result, bail};

pub(super) fn is_valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn build_exec_command<'a>(
    base_cmd: &str,
    cwd: Option<&Path>,
    env_layers: impl IntoIterator<Item = &'a HashMap<String, String>>,
) -> Result<String> {
    let mut merged_env: BTreeMap<&str, &str> = BTreeMap::new();
    for env in env_layers {
        for (key, value) in env {
            if !is_valid_env_key(key) {
                bail!("invalid environment variable name: {key:?}");
            }
            merged_env.insert(key.as_str(), value.as_str());
        }
    }

    let mut parts: Vec<String> = Vec::new();

    if let Some(dir) = cwd {
        parts.push(format!("cd {}", shell_escape(&dir.to_string_lossy())));
    }

    for (key, value) in merged_env {
        parts.push(format!("export {key}={}", shell_escape(value)));
    }

    if parts.is_empty() {
        Ok(base_cmd.to_string())
    } else {
        Ok(format!("{} && {}", parts.join(" && "), base_cmd))
    }
}

pub(crate) fn shell_escape(raw: &str) -> String {
    let mut escaped = String::from("'");
    for ch in raw.chars() {
        if ch == '\'' {
            escaped.push_str("'\"'\"'");
        } else {
            escaped.push(ch);
        }
    }
    escaped.push('\'');
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn shell_escape_handles_quotes() {
        let raw = "O'Reilly & \"Friends\"";
        let escaped = shell_escape(raw);
        assert_eq!(escaped, "'O'\"'\"'Reilly & \"Friends\"'");
    }

    #[test]
    fn build_exec_command_with_cwd_and_env() {
        let mut env1 = HashMap::new();
        env1.insert("FOO".to_string(), "bar".to_string());
        env1.insert("OVERRIDE".to_string(), "base".to_string());
        let mut env2 = HashMap::new();
        env2.insert("BAZ".to_string(), "qux".to_string());
        env2.insert("OVERRIDE".to_string(), "slot".to_string());

        let cmd = build_exec_command(
            "echo $FOO && echo $BAZ",
            Some(Path::new("/tmp/work")),
            [&env1, &env2],
        )
        .expect("valid env keys should succeed");
        assert_eq!(
            cmd,
            "cd '/tmp/work' && export BAZ='qux' && export FOO='bar' && export OVERRIDE='slot' && echo $FOO && echo $BAZ"
        );
    }

    #[test]
    fn build_exec_command_without_cwd() {
        let cmd = build_exec_command(
            "ls -la",
            None,
            std::iter::empty::<&HashMap<String, String>>(),
        )
        .expect("empty env should succeed");
        assert_eq!(cmd, "ls -la");
    }

    #[test]
    fn build_exec_command_scopes_env_for_compound_commands() {
        let mut env = HashMap::new();
        env.insert("APP_MODE".to_string(), "dev".to_string());

        let cmd = build_exec_command("step1 | step2; step3", None, [&env])
            .expect("valid env should succeed");
        assert_eq!(cmd, "export APP_MODE='dev' && step1 | step2; step3");
    }

    #[test]
    fn build_exec_command_rejects_invalid_env_keys() {
        for bad_key in ["", "1ABC", "FOO-BAR", "FOO BAR", "A;rm -rf /", "KEY=VAL"] {
            let mut env = HashMap::new();
            env.insert(bad_key.to_string(), "val".to_string());
            let err = build_exec_command("echo hi", None, [&env])
                .expect_err(&format!("expected error for key {bad_key:?}"));
            assert!(
                err.to_string()
                    .contains("invalid environment variable name"),
                "unexpected error for {bad_key:?}: {err}"
            );
        }
    }
}
