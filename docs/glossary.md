# Glossary

The words Basil's code and docs use, and where each one lives.

| Term | Meaning | In code |
|---|---|---|
| 4D | A 3D model plus time: every element exists over a span of dates, so the model shows the building at any moment of construction | `basil_core::time` |
| Action | An app-level operation (undo, play, set tool, next view mode), serializable so buttons, keys, menus and models all go through one path | `basil_session::Action` |
| Blueprint | An orthographic schematic sheet of a group: plan and front elevation | `basil_session::blueprint` |
| Catalog | Ready-made elements for the Insert tool, each with a typical size, system, material and unit rate, so a placed element arrives priced | `basil_session::catalog` |
| Command | An engine-level state change (camera, time, upsert, remove, link). Every change to the scene is one | `basil_core::engine::Command` |
| Dimension | An element's measured extent, drawn as an architectural dimension string while hovering | `basil_session::annotate` |
| Entity | One element of the model: a name, geometry, a pose, a lifespan, properties and install links | `basil_core::Entity` |
| Event | What the engine reports after a command, such as a camera change; hosts redraw on events | `basil_core::Event` |
| Fixture | A language-neutral JSON sequence of commands with the observations they must produce, replayed natively and in the browser | `conformance/fixtures/` |
| Group | A named, nestable collection of entities and other groups ("Level 2 › Services"). Groups form a forest (GRP-001) | `basil_core::Group` |
| Install logic | The rule that an entity installs no earlier than each predecessor plus its lag; the engine pushes dates later to keep it (SCH-001) | `basil_core::schedule` |
| Invariant | A rule every valid implementation keeps, with an ID such as CAM-001; the spec Basil is built against | `docs/invariants.md` |
| Lag | The minimum time, in seconds, between a predecessor and the entity that follows it | `Predecessor::lag` |
| Lifespan | The half-open interval `[start, end)` during which an entity exists; either end may be open | `basil_core::Lifespan` |
| Observation | What a test or binding is allowed to read, such as the camera's eye, pivot and basis | `CameraObservation` |
| Pivot | The point the camera orbits around; a double-click or a selection moves it | `CameraObservation::pivot` |
| Pose | Where a box entity is and how big: origin, rotation and size. Edit tools change poses | `basil_core::Pose` |
| Predecessor | An install link: the entity carrying it installs after the entity named, at least `lag` later | `basil_core::Predecessor` |
| Session | Everything a person does with a model, independent of platform: selection, gizmos, editing, undo, playback, hover | `basil_session::Session` |
| Snap | While moving an element, its corners, edge midpoints and face centers lock onto another element's when close on screen | `basil_core::snap` |
| Status | Where an entity stands at the current time: not yet installed, in place, or removed | `basil_session::describe::Status` |
| System | A building system (structure, HVAC, cold water) that colors its entities in system views; entities name it in the `system` property | `basil_core::System` |
| Turntable | The camera model: orbiting keeps the eye's height (CAM-001) and never rolls | `basil_core::camera` |
| View mode | How the scene is drawn: Wireframe (pencil lines), Inspect (ink over color washes) or Render (shaded, with sun shadows) | `basil_render::ViewMode` |
