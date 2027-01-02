//! Non-grantable squad permissions. Accept a single, literal command, never
//! infer safety from a prefix (e.g. `kerb-ctl diff ... && ...`).
use super::vault_guard::VaultRisk;

pub(crate) fn read_only(role: Option<&str>) -> bool {
    matches!(role, Some("lead" | "reviewer"))
}

// A deliberately small subset of shell quoting. In particular, keep quoted
// JSON/prompts intact but reject expansions, redirects, pipes and compound
// commands. Codex can report the shell argv instead of the inner command.
fn words(command: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\0' | '\r' | '\n') => return None,
            (Some(q), _) if q == c => quote = None,
            (Some('\''), _) => word.push(c),
            (_, '$' | '`') => return None,
            (_, '\\') => match chars.next()? {
                c @ ('\\' | '"' | '\'' | ' ') => word.push(c),
                _ => return None,
            },
            (Some('"'), _) => word.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, ' ' | '\t') => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            (
                None,
                ';' | '|' | '&' | '<' | '>' | '(' | ')' | '{' | '}' | '*' | '?' | '[' | ']' | '#'
                | '!' | '~',
            ) => return None,
            _ => word.push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    if !word.is_empty() {
        out.push(word);
    }
    Some(out)
}

fn command_words(command: &str) -> Option<Vec<String>> {
    let argv = words(command)?;
    if let [shell, flag, script] = argv.as_slice() {
        if matches!(
            shell.as_str(),
            "bash" | "sh" | "zsh" | "/bin/bash" | "/bin/sh" | "/bin/zsh" | "/usr/bin/bash"
        ) && matches!(flag.as_str(), "-c" | "-lc")
        {
            return words(script);
        }
    }
    Some(argv)
}

fn control(role: &str, argv: &[String]) -> bool {
    let [bin, verb, rest @ ..] = argv else {
        return false;
    };
    if bin != "kerb-ctl"
        && !std::env::current_exe()
            .is_ok_and(|exe| exe.with_file_name("kerb-ctl") == std::path::Path::new(bin))
    {
        return false;
    }
    match role {
        "lead" => matches!(
            verb.as_str(),
            "status" | "plan" | "spawn" | "wait" | "steer" | "diff" | "dna"
        ),
        "reviewer" => verb == "diff" && !rest.is_empty(),
        _ => false,
    }
}

pub(crate) fn is_control(role: Option<&str>, command: Option<&str>) -> bool {
    role.zip(command)
        .is_some_and(|(role, cmd)| command_words(cmd).is_some_and(|argv| control(role, &argv)))
}

fn allowed_command(role: &str, command: &str) -> bool {
    let Some(argv) = command_words(command) else {
        return false;
    };
    let Some((bin, args)) = argv.split_first() else {
        return false;
    };
    let first = args.first().map(String::as_str).unwrap_or("");
    let engineer = role == "engineer";
    match bin.as_str() {
        "pwd" | "ls" | "cat" | "head" | "tail" | "wc" | "grep" => true,
        // These rg options can run programs, even when no shell syntax is present.
        "rg" => !args
            .iter()
            .any(|a| a.starts_with("--pre") || a.starts_with("--hostname-bin")),
        "sed" => {
            first == "-n"
                && args.get(1).is_some_and(|script| {
                    script
                        .strip_suffix('p')
                        .is_some_and(|range| range.chars().all(|c| c.is_ascii_digit() || c == ','))
                })
                && args.iter().skip(2).all(|arg| !arg.starts_with('-'))
        }
        "git" => match first {
            "status" | "log" | "diff" | "show" | "ls-files" | "rev-parse" | "grep" => {
                args.iter().all(|a| {
                    !a.starts_with('-')
                        || matches!(
                            a.as_str(),
                            "--" | "-p"
                                | "-s"
                                | "-b"
                                | "-u"
                                | "-n"
                                | "--stat"
                                | "--short"
                                | "--cached"
                                | "--staged"
                                | "--oneline"
                                | "--name-only"
                                | "--name-status"
                                | "--no-color"
                                | "--check"
                                | "--porcelain"
                        )
                        || a.strip_prefix("-n")
                            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
                })
            }
            // No branch changes, remote operations, aliases or global git flags.
            "add" | "commit" => engineer,
            _ => false,
        },
        // Permit ordinary validation, not general-purpose launchers (npm
        // exec, cargo run, make --eval, etc.). Project test code is trusted.
        "cargo" => engineer && matches!(first, "build" | "check" | "clippy" | "fmt" | "test"),
        "go" => engineer && matches!(first, "build" | "test" | "vet" | "fmt"),
        "npm" | "pnpm" | "yarn" | "bun" => {
            let script = if first == "run" {
                args.get(1).map(String::as_str).unwrap_or("")
            } else {
                first
            };
            engineer
                && matches!(
                    script,
                    "test" | "lint" | "typecheck" | "build" | "check" | "format"
                )
        }
        "make" => {
            engineer && matches!(first, "test" | "check" | "build" | "lint") && args.len() == 1
        }
        "pytest" | "rustfmt" => engineer,
        _ => control(role, &argv),
    }
}

pub(crate) fn inspect(role: Option<&str>, tool: &str, command: Option<&str>) -> Option<VaultRisk> {
    let role = role?;
    let allowed = matches!(role, "lead" | "reviewer" | "engineer")
        && match tool.to_ascii_lowercase().as_str() {
            "read" | "glob" | "grep" | "read_file" | "list_dir" => command.is_none(),
            "bash" | "terminal" | "shell" | "commandexecution" => {
                command.is_some_and(|cmd| allowed_command(role, cmd))
            }
            "write" | "edit" | "write_file" | "apply_patch" | "filechange" => {
                role == "engineer" && command.is_none()
            }
            _ => false,
        };
    (!allowed).then(|| VaultRisk {
        category: "squad".into(),
        rule_key: format!("squad:{role}"),
        reason: format!("小队角色 {role} 无权执行此操作"),
        detail: command.unwrap_or(tool).to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_roles_have_literal_inspection_and_scoped_control() {
        for role in ["lead", "reviewer"] {
            for tool in ["Read", "Glob", "Grep"] {
                assert!(inspect(Some(role), tool, None).is_none());
            }
            for tool in [
                "Write",
                "Edit",
                "apply_patch",
                "fileChange",
                "Agent",
                "mcp__exec",
                "Bash",
            ] {
                assert!(inspect(Some(role), tool, None).is_some());
            }
            for cmd in [
                "cat src/lib.rs",
                "rg -n 'fn main' src",
                "sed -n '1,30p' main.rs",
                "git diff --stat",
                "/bin/zsh -lc 'kerb-ctl diff t1'",
            ] {
                assert!(allowed_command(role, cmd), "{cmd}");
            }
            for cmd in [
                "touch x",
                "cat f > x",
                "rg --pre=cmd x",
                "sed -n '1w out' x",
                "git diff --output=out",
                "kerb-ctl diff x; touch y",
                "kerb-ctl diff $(touch y)",
                "kerb-ctl diff `id`",
                "kerb-ctl diff x\nrm y",
                "kerb-ctl diff x | tee y",
                "./kerb-ctl diff x",
                "kerb-ctl debrief x",
                "bash -c 'cat x && touch y'",
            ] {
                assert!(!allowed_command(role, cmd), "{cmd}");
            }
        }
        let spawn = "kerb-ctl spawn --title 'test' --prompt 'inspect a & b'";
        assert!(allowed_command(
            "lead",
            r#"kerb-ctl plan lead '[{"title":"A","prompt":"read src/"}]'"#
        ));
        assert!(allowed_command("lead", spawn));
        assert!(!allowed_command("reviewer", spawn));
        assert!(!allowed_command("engineer", spawn));
    }

    #[test]
    fn engineer_cannot_integrate_or_switch_any_branch() {
        for cmd in [
            "git merge topic",
            "git push",
            "git checkout main",
            "git switch master",
            "git switch trunk",
            "git -C . push",
            "git 'pu'sh",
            "git pull",
            "/usr/bin/git push",
            "env git push",
            "cargo test && git push",
            "pnpm exec git push",
            "npm exec -- git merge topic",
            "/bin/bash -lc 'git switch main'",
        ] {
            assert!(
                inspect(Some("engineer"), "terminal", Some(cmd)).is_some(),
                "{cmd}"
            );
            assert!(inspect(None, "terminal", Some(cmd)).is_none());
        }
        assert!(inspect(Some("engineer"), "Edit", None).is_none());
        assert!(allowed_command("engineer", "cargo test --lib"));
        assert!(inspect(Some("unknown"), "Read", None).is_some());
    }
}
