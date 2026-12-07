//! The invariant registry: the single source of truth for what "a valid Basil
//! implementation" means. `docs/invariants.md` is generated from this list, and
//! `tests/docs_in_sync.rs` fails if it drifts.

/// One behavioral rule every implementation must satisfy.
#[derive(Clone, Copy, Debug)]
pub struct Invariant {
    pub id: &'static str,
    pub title: &'static str,
    pub rationale: &'static str,
    /// Where the check lives.
    pub suite: Suite,
    /// Name of the generated or hand-written test function.
    pub test: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suite {
    /// `camera_conformance!(model)`: any `CameraModel`.
    Camera,
    /// `engine_conformance!(model)`: the engine reducer, 4D, and input mapping.
    Engine,
    /// `basil-render/tests/render_invariants.rs`: any `Renderer` backend.
    Render,
    /// `basil-session/tests/`: interaction and annotation behavior shared by every host.
    Session,
}

impl Suite {
    fn label(self) -> &'static str {
        match self {
            Suite::Camera => "`camera_conformance!`",
            Suite::Engine => "`engine_conformance!`",
            Suite::Render => "`basil-render` render_invariants",
            Suite::Session => "`basil-session` tests",
        }
    }
}

macro_rules! inv {
    ($id:literal, $suite:ident, $test:literal, $title:literal, $why:literal) => {
        Invariant {
            id: $id,
            title: $title,
            rationale: $why,
            suite: Suite::$suite,
            test: $test,
        }
    };
}

pub const INVARIANTS: &[Invariant] = &[
    inv!(
        "CAM-001",
        Camera,
        "cam_001_yaw_orbit_preserves_height",
        "A yaw orbit keeps the camera at a constant height: it moves only in a plane parallel to XY.",
        "Turntable navigation in a Z-up world. Spinning around a building must never raise or lower the viewer."
    ),
    inv!(
        "CAM-002",
        Camera,
        "cam_002_orbit_preserves_pivot_distance",
        "Orbiting preserves the eye's distance to the pivot.",
        "Orbit is a rotation about the pivot, never a zoom."
    ),
    inv!(
        "CAM-003",
        Camera,
        "cam_003_orbit_never_moves_pivot",
        "Orbiting never moves the pivot.",
        "The pivot is the user's anchor; only explicit commands relocate it."
    ),
    inv!(
        "CAM-004",
        Camera,
        "cam_004_orbit_keeps_pivot_screen_position",
        "Orbiting keeps the pivot at the same camera-space (and screen) position.",
        "When the pivot is off-center (picked by double-click), the picked point stays under the cursor."
    ),
    inv!(
        "CAM-005",
        Camera,
        "cam_005_no_roll",
        "After any command sequence the camera basis is orthonormal and right-handed, and `right` is horizontal (no roll).",
        "Roll disorients users and has no meaning in building navigation."
    ),
    inv!(
        "CAM-006",
        Camera,
        "cam_006_pitch_limited_never_flips",
        "|pitch| never exceeds the model's pitch limit, and the camera never turns upside down (up.z > 0).",
        "Passing over the pole flips the controls and the horizon."
    ),
    inv!(
        "CAM-007",
        Camera,
        "cam_007_orbit_reversible",
        "An unclamped orbit followed by its inverse returns to the start, and a full 2π yaw is the identity.",
        "Navigation must be predictable and undoable by reversing the gesture."
    ),
    inv!(
        "CAM-008",
        Camera,
        "cam_008_pan_translates_in_view_plane",
        "Pan moves the eye and pivot by the same vector, perpendicular to the view direction, without changing orientation.",
        "Panning slides the view; it never rotates or zooms."
    ),
    inv!(
        "CAM-009",
        Camera,
        "cam_009_pan_is_screen_accurate",
        "Pan is screen-accurate: a point at pivot depth moves on screen by exactly the dragged pixels.",
        "Content stays glued to the cursor while dragging."
    ),
    inv!(
        "CAM-010",
        Camera,
        "cam_010_dolly_scales_distance",
        "Dolly scales the pivot distance by the factor within [min, max], never crosses the pivot, and keeps orientation and the pivot's screen position.",
        "Zoom-to-cursor works by making the cursor point the pivot and then dollying."
    ),
    inv!(
        "CAM-011",
        Camera,
        "cam_011_translate_exact",
        "Translate moves the eye and pivot by exactly the requested delta in its frame, without changing orientation. A Horizontal-frame move with z = 0 preserves height.",
        "Keyboard and API movement along any axis must be exact and composable."
    ),
    inv!(
        "CAM-012",
        Camera,
        "cam_012_set_pivot_never_moves_camera",
        "SetPivot moves only the pivot; the camera pose is unchanged.",
        "Choosing an orbit point must not jolt the view."
    ),
    inv!(
        "CAM-013",
        Camera,
        "cam_013_frame_fits_bounds",
        "After Frame(bounds), all 8 corners of the bounds project inside the view (NDC x, y in [-1, 1], depth in [0, 1]) and the pivot is at the bounds center.",
        "\"Zoom extents\" must actually show everything."
    ),
    inv!(
        "CAM-014",
        Camera,
        "cam_014_invalid_input_rejected",
        "Invalid commands (NaN/∞, factor <= 0, FOV out of range, inverted bounds, degenerate look-at, bad viewport) are rejected with an error and leave the state unchanged. Valid sequences keep every observable finite.",
        "One bad input from a plugin must never corrupt the camera."
    ),
    inv!(
        "CAM-015",
        Camera,
        "cam_015_deterministic",
        "The same command sequence always produces bit-identical observations.",
        "Enables replay, collaboration, and fixture-based migration checks."
    ),
    inv!(
        "CAM-016",
        Camera,
        "cam_016_frame_rate_independent",
        "Continuous keyboard motion is frame-rate independent: N ticks of dt/N match one tick of dt, including walking while turning.",
        "Movement speed must not depend on the display's refresh rate."
    ),
    inv!(
        "CAM-017",
        Camera,
        "cam_017_survey_scale_precision",
        "CAM-001–004, 008, 010–012 and 019 still hold at survey-scale offsets (up to 10^7 m from the origin).",
        "Real projects use state-plane/UTM coordinates; precision must not collapse far from the origin."
    ),
    inv!(
        "CAM-018",
        Camera,
        "cam_018_serialization_round_trip",
        "Camera state and commands round-trip through JSON losslessly.",
        "Saved viewpoints, logs, and the wire protocol must not change behavior."
    ),
    inv!(
        "PRJ-001",
        Camera,
        "prj_001_rigid_view_and_depth_range",
        "The view matrix is a rigid transform (orthonormal, det +1, forward → -Z), and points between the near and far planes map to depth [0, 1].",
        "Renderers rely on standard view/projection conventions (RH view, wgpu depth range)."
    ),
    inv!(
        "TIME-001",
        Engine,
        "time_001_visibility_follows_lifespan",
        "An entity is visible at time t if and only if its lifespan contains t (start <= t < end).",
        "4D schedule playback must show exactly what exists at each moment."
    ),
    inv!(
        "TIME-002",
        Engine,
        "time_002_time_is_pure",
        "Changing time never alters the camera or the geometry, and the visible set depends only on the current time, not on the path taken to reach it.",
        "Scrubbing the timeline back and forth must be side-effect free."
    ),
    inv!(
        "ENG-001",
        Engine,
        "eng_001_noop_emits_nothing",
        "A command that changes nothing emits no events and requests no redraw.",
        "Render-on-demand: an idle viewer costs no GPU time or battery."
    ),
    inv!(
        "INP-001",
        Engine,
        "inp_001_zero_input_is_noop",
        "A zero-delta drag or zero wheel produces no state change.",
        "Sensor noise and synthetic events must not nudge the camera."
    ),
    inv!(
        "SCH-001",
        Engine,
        "sch_001_links_drive_dates",
        "After any edit, every entity installs no earlier than each dated predecessor plus the link's lag: linking, unlinking and redating push dates later as needed.",
        "Install logic drives the 4D schedule, like a P6 or MS Project network: what must come first does."
    ),
    inv!(
        "SCH-002",
        Engine,
        "sch_002_links_never_form_a_cycle",
        "Install links never form a cycle: a link that would loop back is rejected and changes nothing (nor does any other rejected edit).",
        "A cyclic sequence can't be built or scheduled."
    ),
    inv!(
        "SCH-003",
        Engine,
        "sch_003_rescheduling_is_minimal",
        "Rescheduling is minimal: every start is exactly the later of the requested date and what its predecessors require; nothing moves earlier or further than needed, and a pushed entity keeps its duration.",
        "Automatic rescheduling must be predictable: it never invents slack or loses a removal date."
    ),
    inv!(
        "SCH-004",
        Engine,
        "sch_004_installation_order_follows_links",
        "Installation order lists every entity after all of its predecessors (then by date).",
        "Placement numbers must agree with the logic, even for entities installed the same day."
    ),
    inv!(
        "SCH-005",
        Engine,
        "sch_005_removal_removes_links",
        "Removing an element removes it and every install link to it; nothing else changes (no dates move) and the logic still holds.",
        "Deleting (or undoing an insert) must not leave dangling links or quietly reschedule other work."
    ),
    inv!(
        "GRP-001",
        Engine,
        "grp_001_groups_form_a_forest",
        "Groups always form a forest (no group inside itself, no missing parents; edits that would break this are rejected), and removing a group keeps its entities and child groups, moving them up one level.",
        "Grouping is organization, never data loss."
    ),
    inv!(
        "SNP-001",
        Engine,
        "snp_001_snaps_meet_their_target",
        "While an element is moved, whenever one of its snap points (corners, edge midpoints, face centers) comes within 10 px of another element's on screen, it snaps: the two points meet along every direction the handle allows, the element moves in no other direction, and the snap never drags it more than 20 px across the screen.",
        "Snapping is how elements are placed exactly in a 3D view; it has to be predictable, complete and never yank the element somewhere unexpected."
    ),
    inv!(
        "SNP-002",
        Engine,
        "snp_002_otherwise_moves_round_to_the_grid",
        "With no snap point in reach, a move rounds to the 0.1 m grid along the handle's directions, by at most half a step, and moves nowhere else.",
        "Free-hand moves still land on clean dimensions."
    ),
    inv!(
        "SCL-001",
        Engine,
        "scl_001_scaling_moves_one_face",
        "Scaling moves one face: dragging a face handle changes only that dimension (never below 1 cm), while the opposite face, the rotation and the other two dimensions stay exactly as they were. With snapping, the face lands flush with the plane of a target in reach, or the dimension is a whole number of 0.1 m steps.",
        "Stretching a beam to meet a column must not pull its other end away from the column it already meets."
    ),
    inv!(
        "SYS-001",
        Engine,
        "sys_001_systems_are_unique_and_valid",
        "Building systems always have non-blank, trimmed names, unique ignoring case, and colors within 0..1. Adding a system with a known name recolors it and keeps its spelling and place; new systems are appended in order; invalid input is rejected and changes nothing; elements are never touched.",
        "Systems are shared vocabulary across a project: \"hvac\" and \"HVAC\" must not split it, and adding one must not quietly rename the system of existing work."
    ),
    inv!(
        "VIS-001",
        Engine,
        "vis_001_hidden_entities_are_view_state",
        "Hiding entities changes no scene data; for picking and framing, hidden entities behave exactly as if they weren't there; showing them again restores everything.",
        "Hiding is how people declutter a model to work on it; it must never alter or lose the model."
    ),
    inv!(
        "GRP-002",
        Session,
        "grp_002_group_box_contains_its_members",
        "Selecting a group draws a box around its members (nested groups included): it contains every corner of every member and is tight, padded by at most 0.5 m, at any coordinates.",
        "The box shows exactly what a group captures, no more and no less."
    ),
    inv!(
        "BLU-001",
        Session,
        "blu_001_blueprint_draws_and_lists_every_member",
        "A group's blueprint draws every member in plan, front and side elevation, lists each in its component schedule, and marks the selected element in all four places.",
        "The schematic must be a complete, faithful record of the group, cross-referenced to the model."
    ),
    inv!(
        "REN-001",
        Render,
        "ren_001_empty_frame_is_blank_paper",
        "A frame with no geometry and no grid is blank paper: every pixel is within the paper grain (±12 levels) of the paper color, and the grain averages out to it.",
        "Baseline sanity for any backend; the drawing surface itself must never read as content."
    ),
    inv!(
        "REN-002",
        Render,
        "ren_002_entity_at_pivot_covers_center",
        "An entity centered on the look-at target covers the center pixel.",
        "The camera and renderer agree on projection conventions."
    ),
    inv!(
        "REN-003",
        Render,
        "ren_003_translation_invariant",
        "In every view mode, the same scene and camera rendered at a 5×10^6 m offset are pixel-identical (within tolerance) to rendering at the origin.",
        "Camera-relative rendering: no jitter or precision loss at survey coordinates."
    ),
    inv!(
        "REN-004",
        Render,
        "ren_004_lifespan_respected",
        "In wireframe and render modes, an entity outside its lifespan at the current time leaves no trace in the frame (inspect mode ghosts it instead: REN-009).",
        "4D playback correctness at the pixel level."
    ),
    inv!(
        "REN-005",
        Render,
        "ren_005_resize_any_size",
        "Rendering works after a resize to any size >= 1x1, and the output matches the requested size.",
        "Hosts resize arbitrarily (split panes, mobile rotation)."
    ),
    inv!(
        "REN-006",
        Render,
        "ren_006_highlight_changes_only_that_entity",
        "Highlighting an entity recolors that entity (a magenta marker wash and ink) and leaves every other pixel unchanged.",
        "Selection must be unambiguous: what the panel selects is exactly what lights up."
    ),
    inv!(
        "REN-007",
        Render,
        "ren_007_wireframe_draws_edges_not_faces",
        "Wireframe mode draws box edges and not faces: face interiors show exactly what is behind them.",
        "X-ray views reveal hidden services behind structure."
    ),
    inv!(
        "REN-008",
        Render,
        "ren_008_wireframe_fill_colors_by_property",
        "With wireframe face coloring on, faces are filled translucently in the color mapped from the entity's property (for example its building system).",
        "Coordination reviews read systems by color: cold water blue, hot water red, waste brown."
    ),
    inv!(
        "REN-009",
        Render,
        "ren_009_inspect_ghosts_inactive_entities",
        "Inspect mode draws entities that don't exist at the current time as faint ghosts (dashed outlines, the lightest wash): visible, but clearly fainter than when they exist.",
        "Everything stays visible and hoverable while 4D status stays unambiguous."
    ),
    inv!(
        "REN-010",
        Render,
        "ren_010_render_mode_casts_sun_shadows",
        "Render mode casts sun shadows (a darker, hatched wash): ground in an object's shadow is darker than the same ground without the object.",
        "Lighting must convey form and placement, not just color."
    ),
    inv!(
        "REN-011",
        Render,
        "ren_011_rotation_is_rendered",
        "Rendering honors entity rotation: a rotated element covers its rotated footprint, not its original one.",
        "What you see must match the edited model."
    ),
    inv!(
        "REN-012",
        Render,
        "ren_012_overlay_draws_on_top",
        "Overlays (tool handles, snap markers) are drawn on top of the scene in every view mode, even when geometry is in front of them; within a flat overlay layer the nearest shape is drawn last, whatever order it was given in.",
        "Edit handles must always be grabbable, and a handle in front must look in front."
    ),
    inv!(
        "REN-013",
        Render,
        "ren_013_pixel_layouts_agree",
        "An offscreen renderer created with the BGRA pixel layout reads back the same image as the RGBA layout, with only the red and blue bytes swapped.",
        "Native hosts (the gpui desktop app) take BGRA frames; they must see exactly what the browser and the tests see."
    ),
    inv!(
        "REN-018",
        Render,
        "ren_018_colorings_apply_in_every_mode",
        "A coloring (by building system, by install status, or any property) colors entities in every view mode, not just wireframe; status coloring follows the current time.",
        "How the model is colored is a question of what you're reviewing (systems, progress), not of how it's drawn."
    ),
    inv!(
        "REN-017",
        Render,
        "ren_017_glass_hides_nothing_behind_it",
        "See-through entities (appearance opacity below 1, such as glazing) are drawn translucent over everything opaque: what is behind them stays visible (tinted), they are visible themselves, and they cast no shadow.",
        "A window that hides the room behind it misrepresents the model, and makes the elements behind it impossible to review."
    ),
    inv!(
        "REN-016",
        Render,
        "ren_016_hidden_entities_leave_no_trace",
        "In every view mode, a hidden entity leaves no trace in the frame: it is identical to the frame without that entity.",
        "Hidden must mean hidden: no ghost, outline or shadow left behind."
    ),
    inv!(
        "REN-014",
        Render,
        "ren_014_annotations_draw_on_top",
        "Annotation lines (dimension strings) are drawn on top of the scene in every view mode, in the annotation ink.",
        "Dimensions must stay readable over the geometry they measure."
    ),
    inv!(
        "REN-015",
        Render,
        "ren_015_hidden_lines",
        "Outlines hidden behind other geometry are removed in inspect and render modes, and drawn dashed and fainter in wireframe mode; visible outlines are drawn in solid ink in every mode.",
        "Hidden-line drawings are how construction is read: what is in front, what is behind, and what is concealed."
    ),
    inv!(
        "DIM-001",
        Session,
        "dim_001_dimensions_measure_the_entity",
        "Hovering an element dimensions it: each dimension measures one of the element's own axes exactly (width, depth or height), along an edge of the element, labeled with that length.",
        "Dimensions are read as facts about the model; they must equal its geometry at any orientation and at survey coordinates."
    ),
    inv!(
        "DIM-002",
        Session,
        "dim_002_dimension_strings_sit_outside_the_entity",
        "Dimension strings sit outside the element, offset square to the measured edge by a constant distance on screen, so they never cover what they measure.",
        "Annotations must stay legible at any zoom without hiding the work."
    ),
    inv!(
        "DIM-003",
        Session,
        "dim_003_dimensions_follow_hover_and_edits",
        "Dimensions appear for the hovered element in every view mode and disappear when the pointer leaves; while the gizmo edits the selection, its dimensions update live.",
        "Sizing an element by eye needs the numbers while dragging."
    ),
];

/// Render the registry as the Markdown document checked in at `docs/invariants.md`.
pub fn render_markdown() -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    out.push_str(
        "<!-- Generated from crates/basil-conformance/src/registry.rs. Do not edit by hand. -->\n",
    );
    out.push_str("<!-- Regenerate with: BASIL_BLESS=1 cargo test -p basil-conformance --test docs_in_sync -->\n\n");
    out.push_str("# Basil invariants\n\n");
    out.push_str(
        "These rules define a valid Basil implementation. **A migration (refactor, new camera model, \
new renderer backend, rewrite) is valid if and only if every invariant below still passes**, \
along with the replayed fixtures in `conformance/fixtures/`.\n\n\
- Camera invariants are checked by `camera_conformance!(YourModel)`, which runs property-based tests against any `CameraModel`.\n\
- Engine invariants are checked by `engine_conformance!(YourModel)`.\n\
- Render invariants are checked by `crates/basil-render/tests/render_invariants.rs`.\n\
- Session invariants (dimensions, group boxes, blueprints) are checked by `crates/basil-session/tests/`.\n\
- Changing an invariant is a spec change: edit the registry, regenerate this file, and explain why in the PR.\n\n",
    );
    out.push_str("| ID | Rule | Why | Checked by |\n|---|---|---|---|\n");
    for i in INVARIANTS {
        let _ = writeln!(
            out,
            "| **{}** | {} | {} | {} `{}` |",
            i.id,
            i.title,
            i.rationale,
            i.suite.label(),
            i.test
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_and_tests_unique() {
        let ids: HashSet<_> = INVARIANTS.iter().map(|i| i.id).collect();
        let tests: HashSet<_> = INVARIANTS.iter().map(|i| i.test).collect();
        assert_eq!(ids.len(), INVARIANTS.len());
        assert_eq!(tests.len(), INVARIANTS.len());
    }

    #[test]
    fn test_names_start_with_id() {
        for i in INVARIANTS {
            let prefix = i.id.to_lowercase().replace('-', "_");
            assert!(i.test.starts_with(&prefix), "{} -> {}", i.id, i.test);
        }
    }
}
