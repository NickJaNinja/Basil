# Terrain and survey data

- Status: Draft
- Owner: Jack
- Links: [vision](../../vision.md), [ADR 0003](../../decisions/0003-f64-core-camera-relative-f32.md)

## Goal

Put the building's site into the 4D scene: the existing ground, survey control and site
features, in real-world coordinates, so the model, the schedule and the land agree. A building
placed from survey data lands where the surveyor says it does, and the ground can change over
time like any other element (cut and fill).

## Research

What already exists:

- The core is f64, and survey scale is pinned: CAM-017 checks the camera up to 10^7 m from the
  origin, and REN-003 checks rendering at a 5×10^6 m offset.
- The viewer's **Local/UTM** toggle moves the whole project to UTM-scale coordinates.
- Geometry is boxes only (`Geometry::Box` in `crates/basil-core/src/scene.rs`). Terrain needs a
  surface type, such as a triangulated mesh.

Inputs to choose from (not decided):

| Source | Typical format | Notes |
|---|---|---|
| Topographic survey | LandXML surfaces (TIN) | Exported by civil and survey tools |
| Elevation rasters | GeoTIFF DEM | Large: needs tiling or decimation in the browser |
| Laser scans | LAS/LAZ, E57 point clouds | Very large: likely a separate rendering path |
| Building placement | IFC georeferencing (`IfcMapConversion`, `IfcProjectedCRS`) | Ties the model to the site's coordinate system |

## Steps

Left for the owner to write once the first input is chosen.

## Risks and open questions

- Which input do our first users actually have? That decides what comes first.
- Which coordinate reference systems, and where does reprojection happen? Parsing and I/O can't
  go in `basil-core` (rule 2 in AGENTS.md), so likely a new crate.
- How does terrain take part in 4D: existing and proposed grade as two lifespans, or a surface
  that changes over time?
- How large a surface must the browser handle, and what level of detail does that need?
- Which new invariants pin it down, for example a bound on the round-trip error of a survey
  point?
