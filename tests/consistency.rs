//! Source-level consistency checks. They read this repository's own files (no network, no
//! processes, no Git) and guard contracts that span several files and could drift apart silently:
//! release asset names, the draft-only release workflow, the four-feature-module rule, and "WORK
//! never edits Agy's settings and never writes to GitHub".

use std::fs;
use std::path::{Path, PathBuf};

/// `Cargo.toml`, embedded at compile time.
const CARGO: &str = include_str!("../Cargo.toml");
/// The tag-triggered release workflow.
const WORKFLOW: &str = include_str!("../.github/workflows/release.yml");
/// The Windows installer.
const INSTALL_PS1: &str = include_str!("../scripts/install.ps1");
/// The Linux installer.
const INSTALL_SH: &str = include_str!("../scripts/install.sh");
/// The clap definitions (holds the "WORK CLI" text the installers use to recognise the binary).
const CLI_RS: &str = include_str!("../src/cli.rs");

/// Line endings differ between checkouts; compare on LF only.
fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// The repository's `src` directory.
fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Collect every `.rs` file below `dir`, recursively.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every file under `src` with its text. Comments are included, so doc comments must obey the
/// same rules as code (for example no mention of Agy's settings file or of starting `gh`).
fn all_source() -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    rust_files(&src_dir(), &mut files);
    files
        .into_iter()
        .map(|p| {
            let text = fs::read_to_string(&p).unwrap();
            (p, text)
        })
        .collect()
}

#[test]
fn release_asset_names_agree_between_workflow_installers_and_manifest() {
    let workflow = lf(WORKFLOW);
    assert!(INSTALL_PS1.contains("work-x86_64-pc-windows-msvc.zip"));
    assert!(INSTALL_SH.contains("work-x86_64-unknown-linux-musl.tar.gz"));

    assert!(workflow.contains("target: x86_64-pc-windows-msvc"));
    assert!(workflow.contains("archive: zip"));
    assert!(workflow.contains("exe: work.exe"));
    assert!(workflow.contains("target: x86_64-unknown-linux-musl"));
    assert!(workflow.contains("archive: tar.gz"));
    assert!(workflow.contains("exe: work\n"));
    // the workflow names archives work-<target>.<ext> and writes <archive>.sha256 next to them
    assert!(workflow.contains(r#"name="work-${TARGET}""#));
    assert!(workflow.contains(r#"sha256sum "${file}" > "${file}.sha256""#));
    // and both installers download exactly that checksum file
    assert!(INSTALL_PS1.contains("$AssetName.sha256"));
    assert!(INSTALL_SH.contains("$ASSET.sha256"));

    assert!(
        CARGO.contains("[[bin]]\nname = \"work\"")
            || lf(CARGO).contains("[[bin]]\nname = \"work\"")
    );
}

#[test]
fn installers_and_manifest_point_at_the_same_repository_over_https_only() {
    assert!(CARGO.contains(r#"repository = "https://github.com/reportJNG/git-gud""#));
    assert!(INSTALL_PS1.contains("$Repo = 'reportJNG/git-gud'"));
    assert!(INSTALL_SH.contains(r#"REPO="reportJNG/git-gud""#));
    assert!(INSTALL_PS1.contains("https://github.com/$Repo/releases"));
    assert!(INSTALL_SH.contains("https://github.com/$REPO/releases"));
    assert!(!INSTALL_PS1.contains("http://"));
    assert!(!INSTALL_SH.contains("http://"));
    assert!(INSTALL_SH.contains("--proto '=https'"));
    assert!(INSTALL_SH.contains("--https-only"));
}

#[test]
fn installers_recognise_their_own_binary_by_text_the_binary_really_contains() {
    // the marker is part of the --help description, so it is inside every WORK CLI executable
    assert!(CLI_RS.contains("WORK CLI"));
    assert!(INSTALL_PS1.contains("$Marker = 'WORK CLI'"));
    assert!(INSTALL_SH.contains(r#"MARKER="WORK CLI""#));
}

#[test]
fn the_release_workflow_only_builds_and_creates_a_draft() {
    let w = lf(WORKFLOW);
    assert!(w.contains("on:\n  push:\n    tags:\n      - \"v*\"\n"));
    for trigger in [
        "pull_request",
        "workflow_dispatch",
        "schedule:",
        "branches:",
        "workflow_run",
    ] {
        assert!(!w.contains(trigger), "unexpected trigger {trigger}");
    }
    assert!(w.contains("--draft"));
    assert!(w.contains("--verify-tag"));
    for publishing in [
        "--draft=false",
        "gh release edit",
        "--latest",
        "git tag",
        "git push",
        "prerelease=false",
    ] {
        assert!(
            !w.contains(publishing),
            "the workflow must never publish: {publishing}"
        );
    }
    // read-only by default; exactly one job may write (the one creating the draft)
    assert!(w.contains("permissions:\n  contents: read\n"));
    assert_eq!(w.matches("contents: write").count(), 1);
    // no tests, lint or format jobs
    for job in ["cargo test", "cargo clippy", "cargo fmt"] {
        assert!(!w.contains(job));
    }
}

#[test]
fn every_action_in_the_release_workflow_is_pinned_to_a_full_commit_sha() {
    let w = lf(WORKFLOW);
    let uses: Vec<&str> = w.lines().filter(|l| l.contains("uses: ")).collect();
    assert!(
        uses.len() >= 3,
        "expected the checkout and artifact actions"
    );
    for line in uses {
        let after_at = line
            .split('@')
            .nth(1)
            .unwrap_or_else(|| panic!("no @ in {line}"));
        let sha: String = after_at.chars().take(40).collect();
        assert_eq!(sha.len(), 40, "{line}");
        assert!(sha.chars().all(|c| c.is_ascii_hexdigit()), "{line}");
        assert!(
            line.contains(" # v"),
            "pinned action needs a version comment: {line}"
        );
    }
}

#[test]
fn only_the_five_feature_modules_live_in_the_commands_directory() {
    let mut names: Vec<String> = fs::read_dir(src_dir().join("commands"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "agent.rs",
            "mod.rs",
            "project_setup.rs",
            "rebase.rs",
            "ship.rs",
            "workspace.rs"
        ]
    );

    let declared = fs::read_to_string(src_dir().join("commands").join("mod.rs")).unwrap();
    let modules: Vec<&str> = declared
        .lines()
        .filter_map(|l| l.strip_prefix("pub mod "))
        .map(|l| l.trim_end_matches(';'))
        .collect();
    assert_eq!(
        modules,
        ["agent", "project_setup", "rebase", "ship", "workspace"]
    );
}

/// The code lines of a source file: everything that is not a `//`, `///` or `//!` comment.
fn code_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| !l.trim_start().starts_with("//"))
}

#[test]
fn work_never_touches_other_tools_settings_and_never_writes_to_github() {
    // built from pieces so this test file never contains the words it forbids
    let old_agent = ["a", "gy"].concat();
    let old_vendor = ["antigrav", "ity"].concat();
    for (path, text) in all_source() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let lower = text.to_lowercase();
        assert!(
            !lower.contains(&old_agent),
            "{name} still mentions the removed agent integration"
        );
        assert!(
            !lower.contains(&old_vendor),
            "{name} still mentions the removed agent integration"
        );
        for forbidden in [".gemini", "settings.json", ".claude/", ".claude\\"] {
            assert!(!text.contains(forbidden), "{name} mentions {forbidden}");
        }
        // the one place that may start the GitHub CLI is the read-only PR lookup
        if name != "github.rs" {
            assert!(!text.contains("which(\"gh\")"), "{name} starts gh");
            assert!(!text.contains("Command::new(\"gh\")"), "{name} starts gh");
        }
    }
}

#[test]
fn the_three_claude_workflows_reach_claude_only_through_the_shared_runner() {
    for (path, text) in all_source() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let parent = path
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        if name == "agent.rs" || name == "rebase.rs" || name == "project_setup.rs" {
            assert!(
                text.contains("claude_runner::run("),
                "{name} must use the shared runner"
            );
            assert!(
                !text.contains("std::process"),
                "{name} must not start processes itself"
            );
        }
        // only the runner knows the CLI's flags and builds its command line
        if name != "claude_runner.rs" {
            for flag in ["--output-format", "--permission-mode", "--allowedTools"] {
                assert!(
                    !code_lines(&text).any(|l| l.contains(flag)),
                    "{parent}/{name} builds Claude arguments"
                );
            }
        }
    }
}

#[test]
fn no_fallback_model_and_no_permission_bypass_is_ever_passed_to_claude() {
    for (path, text) in all_source() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        for flag in [
            "--fallback-model",
            "--dangerously-skip-permissions",
            "bypassPermissions",
        ] {
            // comments may explain the rule; tests may assert its absence
            let in_code = code_lines(&text).any(|l| l.contains(flag) && !l.contains("assert"));
            assert!(!in_code, "{name} uses {flag}");
        }
    }
}

#[test]
fn git_never_force_pushes_except_with_a_pinned_lease() {
    let git_rs = fs::read_to_string(src_dir().join("services").join("git.rs")).unwrap();
    for line in code_lines(&git_rs) {
        if (line.contains("\"--force") || line.contains("\"-f\"")) && !line.contains("assert") {
            assert!(
                line.contains("force-with-lease"),
                "force option in git.rs: {line}"
            );
        }
    }
    let ship = fs::read_to_string(src_dir().join("commands").join("ship.rs")).unwrap();
    for forbidden in ["--force", "--no-verify", "reset --hard", "\"stash\""] {
        assert!(
            !code_lines(&ship).any(|l| l.contains(forbidden)),
            "ship.rs uses {forbidden}"
        );
    }
}
