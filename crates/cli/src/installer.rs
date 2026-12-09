//! `etiage installer [--dry-run]`: installs the binary and the LaunchAgent,
//! loads the agent, registers the MCP server by calling the harness CLIs,
//! then prints the Claude Code hook to paste by hand.
//!
//! The CLIs go through mcp-install. etiage does not write the harness
//! configuration files, which other sessions share. The hook has no
//! install command.

use std::path::{Path, PathBuf};
use std::process::Command;

use mcp_install::{Error, Harness, Installer, Outcome, Runner, Server};

/// Public identity of the LaunchAgent.
///
/// launchd finds the agent by this string. A personal name would tie each
/// install to one machine instead of the published project.
pub const LABEL: &str = "com.clever-cloud.etiage";
/// MCP port declared to the harnesses. Kept in sync with the daemon default.
pub const PORT_MCP: u16 = 47_113;

/// Harnesses that receive the local HTTP server.
///
/// Closed list, Amazon Q included: its CLI refuses HTTP, and that refusal
/// must show up in the report. `Harness` is `non_exhaustive`, so a harness
/// added later to mcp-install is not wired in by itself.
const HARNESSES: &[Harness] = &[
    Harness::ClaudeCode,
    Harness::Codex,
    Harness::Pi,
    Harness::Grok,
    Harness::OpenCode,
    Harness::Vibe,
    Harness::Gemini,
    Harness::Cline,
    Harness::Amp,
    Harness::AmazonQ,
];

/// LaunchAgent plist. The program is always `~/.local/bin/etiage`, never a
/// `target/` directory: launchd must not follow a build tree.
pub fn render_plist(home: &Path, data_dir: &Path) -> String {
    let binary = home.join(".local/bin/etiage");
    let log = data_dir.join("daemon.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>daemon</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardOutPath</key>
  <string>{}</string>
  <key>StandardErrorPath</key>
  <string>{}</string>
</dict>
</plist>
"#,
        binary.display(),
        log.display(),
        log.display()
    )
}

/// Copies the current binary to `~/.local/bin/etiage` and writes the plist.
/// Returns the plist path.
pub fn install_files(home: &Path, binary: &Path, data_dir: &Path) -> Result<PathBuf, String> {
    let bin_dir = home.join(".local/bin");
    std::fs::create_dir_all(&bin_dir).map_err(|error| error.to_string())?;
    let bin = bin_dir.join("etiage");
    std::fs::copy(binary, &bin).map_err(|error| format!("copying the binary: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
            .map_err(|error| error.to_string())?;
    }
    let agents = home.join("Library/LaunchAgents");
    std::fs::create_dir_all(&agents).map_err(|error| error.to_string())?;
    let plist = agents.join(format!("{LABEL}.plist"));
    std::fs::write(&plist, render_plist(home, data_dir))
        .map_err(|error| format!("writing the plist: {error}"))?;
    Ok(plist)
}

/// Loads the agent with launchctl. bootout runs first so a second install
/// replaces the loaded job; its failure is ignored when nothing was loaded.
pub fn load_agent(plist: &Path, uid: u32) -> Result<(), String> {
    let domain = format!("gui/{uid}");
    let _ = Command::new("launchctl")
        .args(["bootout", &domain, plist.to_str().unwrap_or("")])
        .status();
    let status = Command::new("launchctl")
        .args(["bootstrap", &domain, plist.to_str().unwrap_or("")])
        .status()
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("launchctl bootstrap returned {status}"))
    }
}

/// The Claude Code hook, to paste by hand.
///
/// mcp-install can register a server. No harness CLI installs this hook.
pub fn hook_block() -> String {
    "\
Claude Code hook, to paste by hand into ~/.claude/settings.json (SessionStart and UserPromptSubmit).
No harness CLI installs this hook:

   \"hooks\": {
     \"SessionStart\": [
       { \"matcher\": \"\", \"hooks\": [ { \"type\": \"command\", \"command\": \"etiage hook claude-code\" } ] }
     ],
     \"UserPromptSubmit\": [
       { \"matcher\": \"\", \"hooks\": [ { \"type\": \"command\", \"command\": \"etiage hook claude-code\" } ] }
     ]
   }
"
    .to_string()
}

fn mcp_server() -> Result<Server, String> {
    Server::http("etiage", format!("http://127.0.0.1:{PORT_MCP}/mcp"))
        .map_err(|error| error.to_string())
}

fn command_line(command: &mcp_install::Invocation) -> String {
    std::iter::once(command.program.as_str())
        .chain(command.args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

fn outcome_text(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Installed => "registered",
        Outcome::Replaced => "replaced",
        Outcome::AlreadyInstalled => "already registered",
        // An install never removes anything. A future variant stays visible
        // without us inventing a meaning for it.
        _ => "done",
    }
}

/// Registers the server with each harness in [`HARNESSES`].
///
/// `dry_run` does not call the runner: only the planned commands are printed.
/// A missing or failed harness does not stop the others. The failure stays
/// in the text. Returning `Err` after the files are in place would imply
/// the install did nothing, while the daemon is already there.
fn register_mcp<R: Runner>(dry_run: bool, runner: &Installer<R>, server: &Server) -> String {
    let mut out = String::new();
    if dry_run {
        out.push_str(&format!(
            "[dry-run] would register the MCP server etiage (http://127.0.0.1:{PORT_MCP}/mcp):\n"
        ));
    } else {
        out.push_str(&format!(
            "MCP server etiage (http://127.0.0.1:{PORT_MCP}/mcp):\n"
        ));
    }
    for harness in HARNESSES {
        let text = match runner.install_command(*harness, server) {
            Err(error @ Error::Unsupported { .. }) => {
                format!("{harness}: does not accept this server ({error})")
            }
            Err(error) => format!("{harness}: {error}"),
            Ok(command) if dry_run => command_line(&command),
            Ok(_) => match runner.install(*harness, server) {
                Ok(outcome) => format!("{harness}: {}", outcome_text(outcome)),
                Err(Error::ProgramNotFound { .. }) => format!("{harness}: absent"),
                Err(error @ Error::Unsupported { .. }) => {
                    format!("{harness}: does not accept this server ({error})")
                }
                Err(error) => format!("{harness}: failed: {error}"),
            },
        };
        if dry_run {
            out.push_str(&format!("[dry-run] {text}\n"));
        } else {
            out.push_str(&format!("{text}\n"));
        }
    }
    out
}

/// Installs etiage. `dry_run` prints what would happen and touches nothing.
/// `load` runs launchctl (tests pass false). `runner` calls the harness CLIs;
/// tests pass one that records commands instead of launching them.
pub fn installer<R: Runner>(
    dry_run: bool,
    load: bool,
    home: &Path,
    binary: &Path,
    data_dir: &Path,
    uid: u32,
    runner: &Installer<R>,
) -> Result<String, String> {
    let server = mcp_server()?;
    let plist = home
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"));
    let bin = home.join(".local/bin/etiage");
    let mut out = String::new();
    if dry_run {
        out += &format!(
            "[dry-run] would copy {} to {}\n[dry-run] would write the plist {}\n[dry-run] would load agent {LABEL} (launchctl bootstrap gui/{uid})\n",
            binary.display(),
            bin.display(),
            plist.display(),
        );
        out += &register_mcp(true, runner, &server);
        out += &hook_block();
        return Ok(out);
    }
    let plist = install_files(home, binary, data_dir)?;
    out += &format!(
        "binary installed: {}\nplist written: {}\n",
        bin.display(),
        plist.display()
    );
    if load {
        load_agent(&plist, uid)?;
        out += &format!("agent {LABEL} loaded (launchctl bootstrap gui/{uid})\n");
    }
    out += &register_mcp(false, runner, &server);
    out += &hook_block();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn tmp() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("etiage-install-{}-{}", std::process::id(), n))
    }

    fn prepare() -> (PathBuf, PathBuf) {
        let dir = tmp();
        let binary = dir.join("etiage-binary");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&binary, "binary").unwrap();
        (dir, binary)
    }

    fn with_runner<R: Runner>(runner: R) -> Installer<R> {
        Installer::with_runner(runner).scope(mcp_install::Scope::User)
    }

    /// Panics if a command is launched: dry-run must not run anything.
    struct Forbidden;

    impl Runner for Forbidden {
        fn run(
            &self,
            invocation: &mcp_install::Invocation,
        ) -> mcp_install::Result<mcp_install::Output> {
            panic!("dry-run launched {invocation:?}");
        }
    }

    /// Answers without a process. A ProcessRunner would write the real
    /// configuration of the machine running the tests.
    #[derive(Clone)]
    struct Script {
        calls: Arc<Mutex<Vec<Vec<String>>>>,
        policy: Policy,
    }

    #[derive(Clone, Copy)]
    enum Policy {
        ByHarness,
        GrokMissing,
        ClaudeFails,
        AllMissing,
    }

    impl Script {
        fn new(policy: Policy) -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                policy,
            }
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().expect("script").clone()
        }
    }

    impl Runner for Script {
        fn run(
            &self,
            invocation: &mcp_install::Invocation,
        ) -> mcp_install::Result<mcp_install::Output> {
            let mut line = vec![invocation.program.clone()];
            line.extend(invocation.args.iter().cloned());
            self.calls.lock().expect("script").push(line);
            let added = mcp_install::Output {
                status: 0,
                stdout: "Added".to_owned(),
                stderr: String::new(),
            };
            match self.policy {
                Policy::AllMissing => Err(Error::ProgramNotFound {
                    program: invocation.program.clone(),
                }),
                Policy::GrokMissing if invocation.program == "grok" => {
                    Err(Error::ProgramNotFound {
                        program: "grok".to_owned(),
                    })
                }
                Policy::ClaudeFails if invocation.program == "claude" => Ok(mcp_install::Output {
                    status: 2,
                    stdout: String::new(),
                    stderr: "nope".to_owned(),
                }),
                Policy::ByHarness if invocation.program == "claude" => Ok(mcp_install::Output {
                    status: 1,
                    stdout: String::new(),
                    stderr: "MCP server etiage already exists in user config".to_owned(),
                }),
                Policy::ByHarness
                    if invocation.program == "codex"
                        && invocation.args.get(1).map(String::as_str) == Some("get") =>
                {
                    Ok(mcp_install::Output {
                        status: 1,
                        stdout: String::new(),
                        stderr: "No MCP server named 'etiage' found.".to_owned(),
                    })
                }
                Policy::ByHarness if invocation.program == "pi" => Ok(mcp_install::Output {
                    status: 0,
                    stdout: "Replaced user MCP server \"etiage\".".to_owned(),
                    stderr: String::new(),
                }),
                _ => Ok(added),
            }
        }
    }

    #[test]
    fn the_plist_points_at_the_local_bin_binary() {
        let dir = tmp();
        let plist = render_plist(&dir, &dir.join("Library/Application Support/etiage"));
        assert!(plist.contains("<string>com.clever-cloud.etiage</string>"));
        assert!(plist.contains(&format!(
            "<string>{}/.local/bin/etiage</string>",
            dir.display()
        )));
        assert!(plist.contains("<string>daemon</string>"));
        assert!(plist.contains("daemon.log"));
        assert!(!plist.contains("target"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("<key>KeepAlive</key>"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dry_run_does_not_touch_the_disk() {
        let (dir, binary) = prepare();
        let out = installer(
            true,
            false,
            &dir,
            &binary,
            &dir.join("data"),
            501,
            &with_runner(Forbidden),
        )
        .unwrap();
        assert!(out.contains("[dry-run]"));
        assert!(out.contains("etiage hook claude-code"));
        assert!(!dir.join(".local/bin/etiage").exists());
        assert!(!dir.join("Library/LaunchAgents").exists());
        assert!(!dir.join(".claude").exists());
        assert!(!dir.join(".codex").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dry_run_prints_each_install_command_without_running_it() {
        let (dir, binary) = prepare();
        let runner = with_runner(Forbidden);
        let server = mcp_server().unwrap();
        let out = installer(true, false, &dir, &binary, &dir.join("data"), 501, &runner).unwrap();
        for harness in HARNESSES {
            match runner.install_command(*harness, &server) {
                Ok(command) => {
                    let line = command_line(&command);
                    assert!(
                        out.contains(&format!("[dry-run] {line}")),
                        "{line} missing from {out}"
                    );
                }
                Err(Error::Unsupported { .. }) => {
                    assert!(
                        out.contains(&format!("{harness}: does not accept")),
                        "{harness} missing from {out}"
                    );
                }
                Err(error) => panic!("{harness}: {error}"),
            }
        }
        assert!(out.contains("etiage hook claude-code"), "{out}");
        assert!(!dir.join(".claude").exists());
        assert!(!dir.join(".codex").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn install_places_the_binary_and_plist_without_writing_harness_dirs() {
        let (dir, binary) = prepare();
        let data = dir.join("data");
        let out = installer(
            false,
            false,
            &dir,
            &binary,
            &data,
            501,
            &with_runner(Script::new(Policy::AllMissing)),
        )
        .unwrap();
        assert!(dir.join(".local/bin/etiage").exists());
        assert!(
            dir.join("Library/LaunchAgents/com.clever-cloud.etiage.plist")
                .exists()
        );
        assert!(out.contains("claude: absent"), "{out}");
        assert!(!dir.join(".claude").exists());
        assert!(!dir.join(".codex").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn install_registers_the_server_in_call_order_without_writing_harness_files() {
        let (dir, binary) = prepare();
        let script = Script::new(Policy::ByHarness);
        let runner = with_runner(script.clone());
        let server = mcp_server().unwrap();
        let out = installer(false, false, &dir, &binary, &dir.join("data"), 501, &runner).unwrap();
        let calls = script.calls();
        let programs: Vec<&str> = calls.iter().map(|line| line[0].as_str()).collect();
        assert_eq!(
            programs,
            [
                "claude", "codex", "codex", "pi", "grok", "opencode", "vibe", "gemini", "cline",
                "amp"
            ]
        );
        let claude = runner
            .install_command(Harness::ClaudeCode, &server)
            .unwrap();
        assert_eq!(calls[0][0], claude.program);
        assert_eq!(&calls[0][1..], claude.args.as_slice());
        assert_eq!(calls[1][2], "get");
        let codex = runner.install_command(Harness::Codex, &server).unwrap();
        assert_eq!(&calls[2][1..], codex.args.as_slice());
        assert!(calls.iter().all(|line| line[0] != "q"), "{calls:?}");
        assert!(out.contains("claude: already registered"), "{out}");
        assert!(out.contains("codex: registered"), "{out}");
        assert!(out.contains("pi: replaced"), "{out}");
        assert!(out.contains("q: does not accept"), "{out}");
        assert!(!dir.join(".claude").exists());
        assert!(!dir.join(".codex").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_harness_leaves_the_binary_and_the_plist() {
        let (dir, binary) = prepare();
        let script = Script::new(Policy::GrokMissing);
        let out = installer(
            false,
            false,
            &dir,
            &binary,
            &dir.join("data"),
            501,
            &with_runner(script.clone()),
        )
        .unwrap();
        assert!(out.contains("grok: absent"), "{out}");
        assert!(out.contains("claude: registered"), "{out}");
        assert!(script.calls().iter().any(|line| line[0] == "opencode"));
        assert!(dir.join(".local/bin/etiage").exists());
        assert!(
            dir.join("Library/LaunchAgents/com.clever-cloud.etiage.plist")
                .exists()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_failed_command_stays_in_the_report() {
        let (dir, binary) = prepare();
        let script = Script::new(Policy::ClaudeFails);
        let out = installer(
            false,
            false,
            &dir,
            &binary,
            &dir.join("data"),
            501,
            &with_runner(script.clone()),
        )
        .unwrap();
        assert!(out.contains("claude: failed"), "{out}");
        assert!(out.contains("nope"), "{out}");
        assert!(script.calls().iter().any(|line| line[0] == "pi"));
        assert!(dir.join(".local/bin/etiage").exists());
        assert!(
            dir.join("Library/LaunchAgents/com.clever-cloud.etiage.plist")
                .exists()
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
