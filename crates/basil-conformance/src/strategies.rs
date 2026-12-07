//! proptest strategies for camera setups and command sequences.
//!
//! Setups are built **only through commands** (`SetFov`, `LookAt`, `SetPivot`), so the suite
//! never depends on a model's internal state type.

#![expect(
    clippy::panic,
    reason = "conformance checks run inside tests: a panic is a failed check, like assert!"
)]

use basil_core::geom::Aabb;
use basil_core::{CameraCommand, CameraLimits, CameraModel, MoveFrame, Viewport};
use glam::DVec3;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use std::f64::consts::{PI, TAU};

/// Typical project extent around the setup origin (meters).
pub const LOCAL_EXTENT: f64 = 500.0;
/// Survey-scale offset magnitude for CAM-017 (meters).
pub const SURVEY_OFFSET: f64 = 1.0e7;

/// Number of cases per property. Override with `PROPTEST_CASES`.
fn cases() -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(384)
}

/// Runner for one property.
///
/// The suite is **deterministic by default**: a migration that passes today passes tomorrow.
/// Set `BASIL_PROPTEST_RANDOM=1` to explore new random cases.
pub fn runner() -> TestRunner {
    let config = Config {
        cases: cases(),
        failure_persistence: None,
        max_global_rejects: 65_536,
        ..Config::default()
    };
    if std::env::var_os("BASIL_PROPTEST_RANDOM").is_some() {
        TestRunner::new(config)
    } else {
        TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha))
    }
}

/// Run a property; on failure, panic with proptest's minimized counterexample.
pub fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>)
where
    S::Value: std::fmt::Debug,
{
    if let Err(e) = runner().run(&strategy, test) {
        panic!("{e}");
    }
}

pub fn vec3(range: f64) -> impl Strategy<Value = DVec3> + Clone {
    (-range..range, -range..range, -range..range).prop_map(|(x, y, z)| DVec3::new(x, y, z))
}

/// How a camera is placed before a property runs.
#[derive(Clone, Debug)]
pub struct Setup {
    pub offset: DVec3,
    pub eye: DVec3,
    pub target: DVec3,
    /// Pivot separate from the look-at target (off-center pivot), relative to `offset`.
    pub pivot: Option<DVec3>,
    pub fov: f64,
    pub viewport: Viewport,
}

impl Setup {
    /// Largest absolute coordinate involved, used to scale tolerances.
    pub fn scale(&self) -> f64 {
        let m = |v: DVec3| (self.offset + v).abs().max_element();
        m(self.eye)
            .max(m(self.target))
            .max(self.pivot.map_or(0.0, m))
            .max(1.0)
    }

    pub fn commands(&self) -> Vec<CameraCommand> {
        let mut v = vec![
            CameraCommand::SetFov { fov: self.fov },
            CameraCommand::LookAt {
                eye: self.offset + self.eye,
                target: self.offset + self.target,
            },
        ];
        if let Some(p) = self.pivot {
            v.push(CameraCommand::SetPivot {
                point: self.offset + p,
            });
        }
        v
    }

    /// Build the model state for this setup.
    pub fn build<M: CameraModel>(&self, model: &M) -> M::State {
        self.commands().iter().fold(model.initial(), |s, c| {
            model
                .apply(&s, c, &self.viewport)
                .unwrap_or_else(|e| panic!("setup {c:?} failed: {e}"))
        })
    }
}

pub fn viewport() -> impl Strategy<Value = Viewport> + Clone {
    (200.0..3000.0, 200.0..2000.0).prop_map(|(w, h)| Viewport::new(w, h))
}

fn offset(magnitude: f64) -> BoxedStrategy<DVec3> {
    if magnitude == 0.0 {
        Just(DVec3::ZERO).boxed()
    } else {
        prop_oneof![
            1 => Just(DVec3::splat(magnitude)),
            1 => Just(DVec3::new(-magnitude, magnitude * 0.5, 0.0)),
            3 => vec3(magnitude),
        ]
        .boxed()
    }
}

/// Random camera setup around an origin offset of up to `offset_magnitude` meters.
pub fn setup(offset_magnitude: f64, limits: CameraLimits) -> impl Strategy<Value = Setup> + Clone {
    let fov = limits.min_fov.max(20f64.to_radians())..limits.max_fov.min(100f64.to_radians());
    (
        offset(offset_magnitude),
        vec3(LOCAL_EXTENT),
        vec3(LOCAL_EXTENT),
        proptest::option::of(vec3(50.0)),
        fov,
        viewport(),
    )
        .prop_filter("eye and target must be well separated", |(_, e, t, ..)| {
            (*t - *e).length() > 0.5
        })
        .prop_map(|(offset, eye, target, pivot_off, fov, viewport)| Setup {
            offset,
            eye,
            target,
            pivot: pivot_off.map(|p| target + p),
            fov,
            viewport,
        })
}

pub fn move_frame() -> impl Strategy<Value = MoveFrame> + Clone {
    prop_oneof![
        Just(MoveFrame::World),
        Just(MoveFrame::Camera),
        Just(MoveFrame::Horizontal)
    ]
}

pub fn bounds(origin: DVec3) -> impl Strategy<Value = Aabb> + Clone {
    (vec3(LOCAL_EXTENT), vec3(100.0))
        .prop_map(move |(c, s)| Aabb::from_center_size(origin + c, s.abs() * 2.0))
}

/// Any *valid* camera command, with positions near `origin`.
pub fn camera_command(
    origin: DVec3,
    limits: CameraLimits,
) -> impl Strategy<Value = CameraCommand> + Clone {
    prop_oneof![
        3 => (-TAU..TAU, -PI..PI).prop_map(|(yaw, pitch)| CameraCommand::Orbit { yaw, pitch }),
        2 => (-TAU..TAU, -PI..PI).prop_map(|(yaw, pitch)| CameraCommand::Turn { yaw, pitch }),
        2 => (-2000.0..2000.0, -2000.0..2000.0).prop_map(|(dx, dy)| CameraCommand::Pan { dx, dy }),
        2 => prop_oneof![3 => 0.05..20.0, 1 => 1e-6..0.05, 1 => 20.0..1e6]
            .prop_map(|factor| CameraCommand::Dolly { factor }),
        2 => (vec3(100.0), move_frame()).prop_map(|(delta, frame)| CameraCommand::Translate { delta, frame }),
        1 => vec3(LOCAL_EXTENT).prop_map(move |p| CameraCommand::SetPivot { point: origin + p }),
        1 => bounds(origin).prop_map(|bounds| CameraCommand::Frame { bounds }),
        1 => (vec3(LOCAL_EXTENT), vec3(LOCAL_EXTENT))
            .prop_filter("distinct", |(e, t)| (*t - *e).length() > 0.5)
            .prop_map(move |(e, t)| CameraCommand::LookAt { eye: origin + e, target: origin + t }),
        1 => (limits.min_fov..limits.max_fov).prop_map(|fov| CameraCommand::SetFov { fov }),
    ]
}

pub fn command_sequence(
    origin: DVec3,
    limits: CameraLimits,
) -> impl Strategy<Value = Vec<CameraCommand>> + Clone {
    proptest::collection::vec(camera_command(origin, limits), 1..24)
}

/// Commands that every model must reject.
pub fn invalid_command(limits: CameraLimits) -> impl Strategy<Value = CameraCommand> {
    let bad = prop_oneof![Just(f64::NAN), Just(f64::INFINITY), Just(f64::NEG_INFINITY)];
    let bad_vec = (bad.clone(), 0usize..3).prop_map(|(b, axis)| {
        let mut v = DVec3::ONE;
        v[axis] = b;
        v
    });
    prop_oneof![
        bad.clone()
            .prop_map(|yaw| CameraCommand::Orbit { yaw, pitch: 0.0 }),
        bad.clone()
            .prop_map(|pitch| CameraCommand::Orbit { yaw: 0.0, pitch }),
        bad.clone()
            .prop_map(|dx| CameraCommand::Pan { dx, dy: 1.0 }),
        bad.clone()
            .prop_map(|factor| CameraCommand::Dolly { factor }),
        (-10.0..=0.0f64).prop_map(|factor| CameraCommand::Dolly { factor }),
        (bad_vec.clone(), move_frame())
            .prop_map(|(delta, frame)| CameraCommand::Translate { delta, frame }),
        bad_vec
            .clone()
            .prop_map(|point| CameraCommand::SetPivot { point }),
        bad_vec.clone().prop_map(|eye| CameraCommand::LookAt {
            eye,
            target: DVec3::ZERO
        }),
        vec3(LOCAL_EXTENT).prop_map(|p| CameraCommand::LookAt { eye: p, target: p }),
        bad_vec.prop_map(|max| CameraCommand::Frame {
            bounds: Aabb::new(DVec3::ZERO, max)
        }),
        (vec3(100.0), 0.001..100.0f64, 0usize..3).prop_map(|(c, d, axis)| {
            let mut min = c;
            min[axis] += d;
            CameraCommand::Frame {
                bounds: Aabb::new(min, c),
            }
        }),
        (0.0..limits.min_fov * 0.999).prop_map(|fov| CameraCommand::SetFov { fov }),
        (limits.max_fov * 1.001..10.0).prop_map(|fov| CameraCommand::SetFov { fov }),
        bad.prop_map(|fov| CameraCommand::SetFov { fov }),
    ]
}
