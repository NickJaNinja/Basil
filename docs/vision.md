# Vision

Basil helps architects get from a design draft to the start of construction faster. We estimate
that stretch takes 3 to 6 months today. That is our working number, not a measurement, and much
of the time goes to coordination that software can take over.

## Who it is for

Architects first, and the VDC and BIM coordinators who work with them. An architect should be
able to see the building in place on its site, in sequence, and change it without waiting on a
specialist tool or another round of exports.

## Principles

1. **AI-native, hands optional.** You describe what you want and a model does the work: lay
   out, sequence, check, revise. Nothing has to be done by hand, and anything can be.
   A model acts through the same `Command`s and `Action`s as the UI, so the same invariants
   check its changes, undo reverts them, and they can be replayed
   ([ADR 0007](decisions/0007-ai-acts-through-commands.md), proposed).
2. **Bring your own model.** Basil does not require any one model provider. It describes its
   commands as tools, with schemas generated from the Rust types, so any model that can call
   tools can drive it, hosted or local.
3. **The site is part of the model.** A building sits on land, so survey data and terrain
   belong in the same 4D scene as the building ([plan](plans/active/terrain-and-survey.md)).
   The f64 core already holds survey-scale coordinates: CAM-017 and REN-003 check that
   precision holds 10^7 m from the origin.
4. **Time is first-class.** Every element has a lifespan and install logic, so the model and
   the schedule cannot disagree.
5. **The spec is executable.** Invariants and fixtures pin the behavior, so people and agents
   can change the code quickly without breaking it.

## Where the months go

These are questions to answer before choosing what to build next, not findings:

- How much of the time is coordination: clash rounds, RFIs, and model and schedule updates?
- How much is waiting on approvals and permits, which software can prepare for but not shorten?
- How much comes from surprises on site that better survey data would have shown earlier?

## Inspiration

[SolidCraft](https://github.com/tangency-labs/solidcraft) is an open-source parametric CAD app
in Rust. Everything a user can do in it is a command with JSON parameters
([Hackaday](https://hackaday.com/2026/10/17/solidcraft-is-parametric-automation-friendly-cad-for-desktop-and-browser/)),
and its desktop app, browser app, headless CLI and MCP server all run the same commands. Basil
has the first half already: serializable commands and actions, JSON fixtures and a typed
JavaScript API. The [agent command surface](plans/active/agent-command-surface.md) plan is the
second half.
