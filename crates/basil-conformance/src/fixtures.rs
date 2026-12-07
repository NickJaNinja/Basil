//! Language-neutral fixtures: JSON command/input sequences with expected camera observations.
//!
//! The same files are replayed here (native Rust) and in the browser through the real WASM
//! build and its JS API (`crates/basil-wasm/tests/web.rs`), so every layer is held to the same behavior.
//! Expectations are regenerated with `BASIL_BLESS=1`; review the diff when you do.

#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "conformance checks run inside tests: a panic is a failed check, like assert!"
)]

use basil_core::{
    CameraCommand, CameraModel, CameraObservation, Command, Engine, InputEvent, Viewport,
};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Initial {
    pub viewport: Viewport,
    pub fov_y: f64,
    pub eye: DVec3,
    pub target: DVec3,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Command(Command),
    Input(InputEvent),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Expected {
    pub eye: DVec3,
    pub pivot: DVec3,
    pub forward: DVec3,
    pub right: DVec3,
    pub up: DVec3,
}

impl From<&CameraObservation> for Expected {
    fn from(o: &CameraObservation) -> Self {
        Expected {
            eye: o.eye,
            pivot: o.pivot,
            forward: o.forward,
            right: o.right,
            up: o.up,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fixture {
    pub id: String,
    pub description: String,
    /// Invariant IDs this fixture illustrates.
    pub invariants: Vec<String>,
    /// Initial camera, set explicitly so fixtures never depend on a model's default state.
    pub initial: Initial,
    pub steps: Vec<Step>,
    /// Maximum allowed |Δ| per component.
    pub tolerance: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<Expected>,
}

impl Fixture {
    /// Commands that establish [`Fixture::initial`].
    pub fn initial_commands(&self) -> Vec<Command> {
        let i = &self.initial;
        vec![
            Command::SetViewport {
                width: i.viewport.width,
                height: i.viewport.height,
            },
            Command::Camera {
                command: CameraCommand::SetFov { fov: i.fov_y },
            },
            Command::Camera {
                command: CameraCommand::LookAt {
                    eye: i.eye,
                    target: i.target,
                },
            },
        ]
    }

    /// Replay on an engine, returning the final observation.
    pub fn replay<M: CameraModel>(
        &self,
        engine: &mut Engine<M>,
    ) -> Result<CameraObservation, String> {
        for c in self.initial_commands() {
            engine
                .dispatch(&c)
                .map_err(|e| format!("initial {c:?}: {e}"))?;
        }
        for (i, step) in self.steps.iter().enumerate() {
            let r = match step {
                Step::Command(c) => engine.dispatch(c),
                Step::Input(ev) => engine.handle_input(ev),
            };
            r.map_err(|e| format!("step {i} {step:?}: {e}"))?;
        }
        Ok(engine.observe())
    }

    /// Compare an observation with the expectation.
    pub fn compare(&self, o: &CameraObservation) -> Result<(), String> {
        let exp = self
            .expect
            .as_ref()
            .ok_or("fixture has no `expect`; run with BASIL_BLESS=1 to record it")?;
        let got = Expected::from(o);
        let pairs = [
            ("eye", exp.eye, got.eye),
            ("pivot", exp.pivot, got.pivot),
            ("forward", exp.forward, got.forward),
            ("right", exp.right, got.right),
            ("up", exp.up, got.up),
        ];
        for (name, e, g) in pairs {
            let d = (e - g).abs().max_element();
            if d.is_nan() || d > self.tolerance {
                return Err(format!(
                    "{}: {name} expected {e:?}, got {g:?} (|Δ| = {d:e} > {:e})",
                    self.id, self.tolerance
                ));
            }
        }
        Ok(())
    }
}

/// Every fixture, embedded at compile time: `(file name, JSON)`. Works without a filesystem.
pub const EMBEDDED: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/fixtures.rs"));

/// Parse every embedded fixture.
pub fn embedded() -> Vec<Fixture> {
    EMBEDDED
        .iter()
        .map(|(name, json)| serde_json::from_str(json).unwrap_or_else(|e| panic!("{name}: {e}")))
        .collect()
}

/// `<repo>/conformance/fixtures`.
pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/fixtures")
}

pub fn load_all(dir: &Path) -> Vec<(PathBuf, Fixture)> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            let f: Fixture =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            (p, f)
        })
        .collect()
}
