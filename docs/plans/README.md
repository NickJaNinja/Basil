# Plans

A plan turns a goal into steps an agent or a person can carry out and check. Write one for any
change bigger than a small fix, before the code, in `active/`, from [TEMPLATE.md](TEMPLATE.md).

1. **Draft:** the goal as checks you can observe (name invariant IDs where they apply), the
   research behind it, then numbered steps, each with the files it touches and its test.
2. **Approved:** a person reads the plan and approves it before implementation starts. Changing
   the spec (an invariant, a fixture's expected values) always needs this.
3. **Done:** when the work has merged, set the status and move the file to `done/`. A plan that
   is dropped moves there too, with a line saying why.

Agents work from the plan and update it as they learn: a step that changes, an open question
that gets an answer. `cargo xtask docs-check` checks that every plan has a status line.

## Active

- [Terrain and survey data](active/terrain-and-survey.md): put the building's site into the 4D
  scene (draft)
- [Agent command surface](active/agent-command-surface.md): let any model drive Basil through
  its commands (draft)
