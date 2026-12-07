# 0003. f64 in the core, camera-relative f32 on the GPU

- Status: Accepted
- Date: 2026-12-06 (recorded; in force since the first version)

## Context

Real projects sit at state-plane or UTM coordinates, millions of meters from the origin. GPUs
work in f32, which at 5×10^6 m resolves only to about half a meter, so geometry placed in f32
world coordinates jitters and tears.

## Decision

The core stores and computes everything in f64. `basil-render` converts to f32 relative to the
camera when it builds `FrameData`, so the GPU only ever sees small numbers.

## Consequences

Precision holds at survey scale: CAM-017 checks the camera up to 10^7 m out, and REN-003
checks that a scene rendered at a 5×10^6 m offset matches one at the origin. Anything that
reaches the GPU goes through the camera-relative conversion, never raw world coordinates.
