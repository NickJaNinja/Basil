//! Turntable camera: orbit about world +Z and a horizontal axis, with no roll. This is the
//! standard BIM navigation model (Revit, Navisworks).
//!
//! Orientation is stored as `(yaw, pitch)` and the basis is derived from it:
//!
//! ```text
//! forward = (cos p · cos y, cos p · sin y, sin p)
//! right   = (sin y, −cos y, 0)          ← z is exactly 0, so roll is impossible
//! up      = right × forward             ← up.z = cos p > 0, so the camera never flips
//! ```
//!
//! The pivot is stored separately from the view direction, so you can orbit about a point that
//! is not at screen center (for example one picked with a double-click).

use super::{
    CameraCommand, CameraError, CameraLimits, CameraModel, CameraObservation, MoveFrame, Viewport,
    clip_planes, perspective,
};
use crate::coords::{Mat4, Vec3, WORLD_UP, is_finite_vec};
use glam::DVec4;
use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};
use ts_rs::TS;

/// Internal state of [`TurntableCamera`]. Treat it as opaque; observe it through
/// [`CameraObservation`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TurntableState {
    #[ts(type = "[number, number, number]")]
    pub eye: Vec3,
    /// Heading about +Z, radians, normalized to [−π, π).
    pub yaw: f64,
    /// Elevation, radians, within ±`pitch_limit`.
    pub pitch: f64,
    #[ts(type = "[number, number, number]")]
    pub pivot: Vec3,
    /// Vertical field of view, radians.
    pub fov_y: f64,
}

/// Orthonormal camera basis.
#[derive(Clone, Copy, Debug)]
struct Basis {
    forward: Vec3,
    right: Vec3,
    up: Vec3,
}

impl Basis {
    fn from_angles(yaw: f64, pitch: f64) -> Basis {
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        let forward = Vec3::new(cp * cy, cp * sy, sp);
        let right = Vec3::new(sy, -cy, 0.0);
        let up = Vec3::new(-cy * sp, -sy * sp, cp);
        Basis { forward, right, up }
    }

    /// World vector → (right, up, forward) components.
    fn to_local(self, v: Vec3) -> Vec3 {
        Vec3::new(v.dot(self.right), v.dot(self.up), v.dot(self.forward))
    }

    /// (right, up, forward) components → world vector.
    fn to_world(self, l: Vec3) -> Vec3 {
        self.right * l.x + self.up * l.y + self.forward * l.z
    }
}

/// Wrap an angle to [−π, π).
fn wrap_angle(a: f64) -> f64 {
    (a + PI).rem_euclid(TAU) - PI
}

/// The default turntable camera model.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TurntableCamera {
    pub limits: CameraLimits,
}

impl TurntableCamera {
    pub fn new(limits: CameraLimits) -> Self {
        TurntableCamera { limits }
    }

    fn look_at(&self, eye: Vec3, target: Vec3, fov_y: f64) -> Result<TurntableState, CameraError> {
        let dir = target - eye;
        let len = dir.length();
        if len <= 1e-9 * eye.abs().max_element().max(1.0) {
            return Err(CameraError::DegenerateLookAt);
        }
        let yaw = wrap_angle(dir.y.atan2(dir.x));
        let pitch = (dir.z / len)
            .clamp(-1.0, 1.0)
            .asin()
            .clamp(-self.limits.pitch_limit, self.limits.pitch_limit);
        Ok(TurntableState {
            eye,
            yaw,
            pitch,
            pivot: target,
            fov_y,
        })
    }

    fn orbit(&self, s: &TurntableState, dyaw: f64, dpitch: f64) -> TurntableState {
        let lim = self.limits.pitch_limit;
        let pitch = (s.pitch + dpitch).clamp(-lim, lim);
        let yaw = wrap_angle(s.yaw + dyaw);
        if dyaw == 0.0 && pitch == s.pitch {
            return *s;
        }
        // Both steps are rigid rotations about axes through the pivot, so the pivot keeps its
        // camera-space coordinates. Orientation is always re-derived from (yaw, pitch), so
        // repeated orbits never accumulate drift.
        //
        // 1. Yaw about the vertical axis through the pivot. Only the horizontal offset rotates
        //    and z is never touched, so height is preserved bit-for-bit.
        let mut eye = s.eye;
        if dyaw != 0.0 {
            let (sin, cos) = dyaw.sin_cos();
            let rel = s.eye - s.pivot;
            eye.x = s.pivot.x + rel.x * cos - rel.y * sin;
            eye.y = s.pivot.y + rel.x * sin + rel.y * cos;
        }
        // 2. Pitch about the (post-yaw) horizontal right axis through the pivot: express the
        //    pivot in camera space, then rebuild the eye from it in the new basis.
        if pitch != s.pitch {
            let local = Basis::from_angles(yaw, s.pitch).to_local(s.pivot - eye);
            eye = s.pivot - Basis::from_angles(yaw, pitch).to_world(local);
        }
        TurntableState {
            eye,
            yaw,
            pitch,
            ..*s
        }
    }

    /// The mirror image of [`orbit`](Self::orbit): rigid rotations about axes through the
    /// **eye**. The eye stays put and the pivot keeps its camera-space coordinates.
    fn turn(&self, s: &TurntableState, dyaw: f64, dpitch: f64) -> TurntableState {
        let lim = self.limits.pitch_limit;
        let pitch = (s.pitch + dpitch).clamp(-lim, lim);
        let yaw = wrap_angle(s.yaw + dyaw);
        if dyaw == 0.0 && pitch == s.pitch {
            return *s;
        }
        let mut pivot = s.pivot;
        if dyaw != 0.0 {
            // Only the pivot's horizontal offset rotates, so its height is preserved exactly.
            let (sin, cos) = dyaw.sin_cos();
            let rel = s.pivot - s.eye;
            pivot.x = s.eye.x + rel.x * cos - rel.y * sin;
            pivot.y = s.eye.y + rel.x * sin + rel.y * cos;
        }
        if pitch != s.pitch {
            let local = Basis::from_angles(yaw, s.pitch).to_local(pivot - s.eye);
            pivot = s.eye + Basis::from_angles(yaw, pitch).to_world(local);
        }
        TurntableState {
            yaw,
            pitch,
            pivot,
            ..*s
        }
    }

    fn pan(&self, s: &TurntableState, dx: f64, dy: f64, viewport: &Viewport) -> TurntableState {
        if dx == 0.0 && dy == 0.0 {
            return *s;
        }
        let b = Basis::from_angles(s.yaw, s.pitch);
        let to_pivot = s.pivot - s.eye;
        let mut depth = to_pivot.dot(b.forward);
        if depth < self.limits.min_distance {
            depth = to_pivot.length().max(self.limits.min_distance);
        }
        let world_per_px = 2.0 * depth * (s.fov_y * 0.5).tan() / viewport.height;
        // Content follows the cursor, so the camera moves the opposite way (screen y points down).
        let offset = (b.up * dy - b.right * dx) * world_per_px;
        TurntableState {
            eye: s.eye + offset,
            pivot: s.pivot + offset,
            ..*s
        }
    }

    fn dolly(&self, s: &TurntableState, factor: f64) -> TurntableState {
        let rel = s.eye - s.pivot;
        let d = rel.length();
        if factor == 1.0 || d < 1e-12 {
            return *s;
        }
        let target = d * factor;
        // Never pushed outward while dollying in, and never pulled inward while dollying out,
        // even if the current distance is already outside the limits.
        let new_d = if factor < 1.0 {
            target.max(d.min(self.limits.min_distance))
        } else {
            target.min(d.max(self.limits.max_distance))
        };
        if new_d == d {
            return *s;
        }
        TurntableState {
            eye: s.pivot + rel * (new_d / d),
            ..*s
        }
    }

    fn translate(&self, s: &TurntableState, delta: Vec3, frame: MoveFrame) -> TurntableState {
        if delta == Vec3::ZERO {
            return *s;
        }
        let b = Basis::from_angles(s.yaw, s.pitch);
        let world = match frame {
            MoveFrame::World => delta,
            MoveFrame::Camera => b.right * delta.x + b.forward * delta.y + b.up * delta.z,
            MoveFrame::Horizontal => {
                let (sy, cy) = s.yaw.sin_cos();
                let heading = Vec3::new(cy, sy, 0.0);
                b.right * delta.x + heading * delta.y + WORLD_UP * delta.z
            }
        };
        TurntableState {
            eye: s.eye + world,
            pivot: s.pivot + world,
            ..*s
        }
    }

    fn frame(
        &self,
        s: &TurntableState,
        center: Vec3,
        radius: f64,
        viewport: &Viewport,
    ) -> TurntableState {
        let half_v = s.fov_y * 0.5;
        let half_h = (half_v.tan() * viewport.aspect()).atan();
        let half = half_v.min(half_h);
        let d = (radius / half.sin() * 1.05)
            .max(self.limits.min_distance * 20.0)
            .min(self.limits.max_distance);
        let forward = Basis::from_angles(s.yaw, s.pitch).forward;
        TurntableState {
            eye: center - forward * d,
            pivot: center,
            ..*s
        }
    }
}

impl CameraModel for TurntableCamera {
    type State = TurntableState;

    fn initial(&self) -> TurntableState {
        self.look_at(
            Vec3::new(24.0, -32.0, 18.0),
            Vec3::new(0.0, 0.0, 2.0),
            50.0_f64.to_radians(),
        )
        .expect("default look-at is valid")
    }

    fn apply(
        &self,
        s: &TurntableState,
        command: &CameraCommand,
        viewport: &Viewport,
    ) -> Result<TurntableState, CameraError> {
        if !command.is_finite() {
            return Err(CameraError::NonFinite);
        }
        let next = match *command {
            CameraCommand::Orbit { yaw, pitch } => self.orbit(s, yaw, pitch),
            CameraCommand::Turn { yaw, pitch } => self.turn(s, yaw, pitch),
            CameraCommand::Pan { dx, dy } => {
                if !viewport.is_valid() {
                    return Err(CameraError::InvalidViewport);
                }
                self.pan(s, dx, dy, viewport)
            }
            CameraCommand::Dolly { factor } => {
                if factor <= 0.0 {
                    return Err(CameraError::InvalidFactor { factor });
                }
                self.dolly(s, factor)
            }
            CameraCommand::Translate { delta, frame } => self.translate(s, delta, frame),
            CameraCommand::SetPivot { point } => TurntableState { pivot: point, ..*s },
            CameraCommand::Frame { bounds } => {
                if !bounds.is_valid() {
                    return Err(CameraError::InvalidBounds);
                }
                if !viewport.is_valid() {
                    return Err(CameraError::InvalidViewport);
                }
                self.frame(s, bounds.center(), bounds.radius(), viewport)
            }
            CameraCommand::LookAt { eye, target } => self.look_at(eye, target, s.fov_y)?,
            CameraCommand::SetFov { fov } => {
                if !(self.limits.min_fov..=self.limits.max_fov).contains(&fov) {
                    return Err(CameraError::InvalidFov { fov });
                }
                TurntableState { fov_y: fov, ..*s }
            }
        };
        // Defensive: finite inputs can still overflow (for example 1e308 + 1e308).
        if !is_finite_vec(next.eye) || !is_finite_vec(next.pivot) {
            return Err(CameraError::NonFinite);
        }
        Ok(next)
    }

    fn observe(&self, s: &TurntableState, viewport: &Viewport) -> CameraObservation {
        let b = Basis::from_angles(s.yaw, s.pitch);
        let view = Mat4::from_cols(
            DVec4::new(b.right.x, b.up.x, -b.forward.x, 0.0),
            DVec4::new(b.right.y, b.up.y, -b.forward.y, 0.0),
            DVec4::new(b.right.z, b.up.z, -b.forward.z, 0.0),
            DVec4::new(
                -b.right.dot(s.eye),
                -b.up.dot(s.eye),
                b.forward.dot(s.eye),
                1.0,
            ),
        );
        let (near, far) = clip_planes((s.pivot - s.eye).length());
        let aspect = if viewport.is_valid() {
            viewport.aspect()
        } else {
            Viewport::default().aspect()
        };
        CameraObservation {
            eye: s.eye,
            pivot: s.pivot,
            forward: b.forward,
            right: b.right,
            up: b.up,
            fov_y: s.fov_y,
            near,
            far,
            view,
            proj: perspective(s.fov_y, aspect, near, far),
        }
    }

    fn limits(&self) -> CameraLimits {
        self.limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam() -> (TurntableCamera, TurntableState, Viewport) {
        let m = TurntableCamera::default();
        (m, m.initial(), Viewport::default())
    }

    #[test]
    fn initial_looks_at_target() {
        let (m, s, vp) = cam();
        let o = m.observe(&s, &vp);
        let to_target = (o.pivot - o.eye).normalize();
        assert!((to_target - o.forward).length() < 1e-12);
        let ndc = o.project(o.pivot).unwrap();
        assert!(ndc.x.abs() < 1e-9 && ndc.y.abs() < 1e-9);
    }

    #[test]
    fn yaw_orbit_preserves_height_exactly() {
        let (m, s, vp) = cam();
        let n = m
            .apply(
                &s,
                &CameraCommand::Orbit {
                    yaw: 1.234,
                    pitch: 0.0,
                },
                &vp,
            )
            .unwrap();
        assert_eq!(n.eye.z, s.eye.z);
    }

    #[test]
    fn positive_pitch_looks_up_and_lowers_eye() {
        let (m, s, vp) = cam();
        let n = m
            .apply(
                &s,
                &CameraCommand::Orbit {
                    yaw: 0.0,
                    pitch: 0.1,
                },
                &vp,
            )
            .unwrap();
        assert!(n.pitch > s.pitch);
        assert!(n.eye.z < s.eye.z);
    }

    #[test]
    fn turn_keeps_eye_and_swings_pivot() {
        let m = TurntableCamera::default();
        let vp = Viewport::default();
        let s = m
            .apply(
                &m.initial(),
                &CameraCommand::LookAt {
                    eye: Vec3::new(20.0, 0.0, 10.0),
                    target: Vec3::ZERO,
                },
                &vp,
            )
            .unwrap();
        let n = m
            .apply(
                &s,
                &CameraCommand::Turn {
                    yaw: std::f64::consts::FRAC_PI_2,
                    pitch: 0.0,
                },
                &vp,
            )
            .unwrap();
        assert_eq!(n.eye, s.eye);
        // Facing -X, a left turn faces -Y; the pivot swings from (0,0,0) to (20,-20,0).
        assert!(
            (n.pivot - Vec3::new(20.0, -20.0, 0.0)).length() < 1e-12,
            "{:?}",
            n.pivot
        );
        assert_eq!(n.pivot.z, s.pivot.z);
    }

    #[test]
    fn pitch_clamps() {
        let (m, s, vp) = cam();
        let n = m
            .apply(
                &s,
                &CameraCommand::Orbit {
                    yaw: 0.0,
                    pitch: 10.0,
                },
                &vp,
            )
            .unwrap();
        assert_eq!(n.pitch, m.limits.pitch_limit);
    }

    #[test]
    fn view_matrix_matches_glam_look_to() {
        let (m, s, vp) = cam();
        let o = m.observe(&s, &vp);
        let reference = glam::dcamera::rh::view::look_to_mat4(o.eye, o.forward, WORLD_UP);
        assert!(o.view.abs_diff_eq(reference, 1e-9));
    }

    #[test]
    fn rejects_non_finite() {
        let (m, s, vp) = cam();
        let r = m.apply(
            &s,
            &CameraCommand::Orbit {
                yaw: f64::NAN,
                pitch: 0.0,
            },
            &vp,
        );
        assert_eq!(r, Err(CameraError::NonFinite));
    }

    #[test]
    fn wrap_angle_range() {
        for a in [-10.0, -PI, 0.0, PI, 3.5 * PI, 100.0] {
            let w = wrap_angle(a);
            assert!((-PI..PI).contains(&w), "{a} -> {w}");
            assert!(((a - w) / TAU - ((a - w) / TAU).round()).abs() < 1e-9);
        }
    }
}
