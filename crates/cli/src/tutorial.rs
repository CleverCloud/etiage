//! `etiage tutorial`: why etiage exists and how to use it.

/// The tutorial, printed as-is on standard output.
pub fn tutorial_text() -> &'static str {
    "\
etiage — disk-space watchdog for this Mac

WHY
  Your disk fills up silently: rustc incremental caches, target/ dirs,
  DerivedData, tool caches. etiage watches free space every 30 s, computes
  how fast it fills and the time until full, then alerts you (macOS
  notification) and your agents (MCP tools + hook) before it is too late.

  etiage NEVER deletes anything. It inventories what is recoverable and flags
  what may be risky to touch (build in progress, referenced by a launchd
  service, uncommitted or unpushed work). Deleting is always your decision.

LEVELS (worst of: free space, time until full)
  ok         more than 300 GiB free, or more than 12 h left
  attention  under 300 GiB, or under 12 h
  alerte     under 150 GiB, or under 3 h
  critique   under 50 GiB, or under 45 min
  An alert fires on every level rise; reminders only when things worsen.

SETUP (once)
  etiage installer            # ~/.local/bin, LaunchAgent, and the MCP server
                              # by calling the harness CLIs (user scope)
  then paste by hand the Claude Code hook it prints:
    run \"etiage hook claude-code\" on SessionStart and UserPromptSubmit
  CLI: 127.0.0.1:47114. MCP: http://127.0.0.1:47113/mcp.
  Optional config: ~/Library/Application Support/etiage/config.json

DAILY USE
  etiage status                 # one line; exit code 0 ok, 1 attention,
                                # 2 alerte, 3 critique, 4 daemon unreachable
  etiage inventory [--force]    # what is recoverable, read-only, with obstacles
  etiage history --since 24h    # samples (--json for raw data)
  etiage acknowledge --for 4h   # silence reminders for the current level
  etiage tutorial               # this text

FOR AGENTS (MCP server, http://127.0.0.1:47113/mcp)
  disk_state                    # level, free space, fill rates, time until
                                # full, largest known items
  disk_recoverable              # inventory; refresh:true re-measures it
                                # (at most one refresh per 15 min)
  disk_history                  # aggregated samples (hours, default 24)
  resource etiage://state       # same as disk_state, with change push

WHEN ALERTED
  1. disk_state          — how bad is it, how much time is left
  2. disk_recoverable    — candidates, biggest first, with their obstacles
  3. leave alone anything that has an obstacle, unless you know better
  4. delete yourself what you choose — etiage only reports, never deletes
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tutorial_explains_why_etiage_exists_and_how_to_use_it() {
        let text = tutorial_text();
        assert!(text.contains("NEVER deletes"), "{text}");
        assert!(text.contains("watches"), "{text}");
        assert!(text.contains("etiage status"), "{text}");
        assert!(text.contains("etiage inventory"), "{text}");
        assert!(text.contains("etiage history"), "{text}");
        assert!(text.contains("etiage acknowledge --for"), "{text}");
        assert!(text.contains("disk_state"), "{text}");
        assert!(text.contains("disk_recoverable"), "{text}");
        assert!(text.contains("disk_history"), "{text}");
        assert!(text.contains("etiage://state"), "{text}");
        assert!(text.contains("etiage installer"), "{text}");
        assert!(text.contains("harness CLI"), "{text}");
        assert!(text.contains("etiage hook claude-code"), "{text}");
        assert!(text.contains("paste by hand"), "{text}");
        assert!(text.contains("127.0.0.1:47114"), "{text}");
        assert!(text.contains("127.0.0.1:47113"), "{text}");
        // The four levels, as `status` prints them.
        for level in ["ok", "attention", "alerte", "critique"] {
            assert!(text.contains(level), "{level} missing from {text}");
        }
    }
}
