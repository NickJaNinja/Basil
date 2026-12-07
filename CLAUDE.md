@AGENTS.md

<!--
AGENTS.md holds the instructions for every coding agent; put shared guidance there, not here.
Claude Code reads AGENTS.md on its own only when no CLAUDE.md exists; this import also covers
older versions and machines with a CLAUDE.md in a parent folder. Claude-only notes go below.
-->

## Claude Code

- `.claude/settings.json` formats Rust files after each edit, and before you finish it runs the
  check your uncommitted changes need (`lint`, or `docs-check` for Markdown only). If that check
  fails, fix what it reports when the change is yours; if it isn't, say so.
