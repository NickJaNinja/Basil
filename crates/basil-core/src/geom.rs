//! Basic world-space geometry: bounding boxes and rays (f64).

use crate::coords::{Vec3, is_finite_vec};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Axis-aligned bounding box in world space.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS)]
pub struct Aabb {
    #[ts(type = "[number, number, number]")]
    pub min: Vec3,
    #[ts(type = "[number, number, number]")]
    pub max: Vec3,
}

impl Aabb {
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Aabb { min, max }
    }

    pub fn from_center_size(center: Vec3, size: Vec3) -> Self {
        let h = size * 0.5;
        Aabb {
            min: center - h,
            max: center + h,
        }
    }

    /// Finite, with `min <= max` on every axis. A zero-size box (a point) is valid.
    pub fn is_valid(&self) -> bool {
        is_finite_vec(self.min) && is_finite_vec(self.max) && self.min.cmple(self.max).all()
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    /// Radius of the bounding sphere centered at [`Aabb::center`].
    pub fn radius(&self) -> f64 {
        self.size().length() * 0.5
    }

    pub fn corners(&self) -> [Vec3; 8] {
        let (a, b) = (self.min, self.max);
        [
            Vec3::new(a.x, a.y, a.z),
            Vec3::new(b.x, a.y, a.z),
            Vec3::new(a.x, b.y, a.z),
            Vec3::new(b.x, b.y, a.z),
            Vec3::new(a.x, a.y, b.z),
            Vec3::new(b.x, a.y, b.z),
            Vec3::new(a.x, b.y, b.z),
            Vec3::new(b.x, b.y, b.z),
        ]
    }

    #[must_use]
    pub fn union(&self, other: &Aabb) -> Aabb {
        Aabb {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    #[must_use]
    pub fn translated(&self, offset: Vec3) -> Aabb {
        Aabb {
            min: self.min + offset,
            max: self.max + offset,
        }
    }

    /// Slab test. Returns the distance along the ray to the first hit with `t >= 0`.
    pub fn intersect_ray(&self, ray: &Ray) -> Option<f64> {
        let inv = ray.dir.recip();
        let t1 = (self.min - ray.origin) * inv;
        let t2 = (self.max - ray.origin) * inv;
        let tmin = t1.min(t2);
        let tmax = t1.max(t2);
        // NaN-safe reductions (0 * inf on axis-parallel rays): NaNs are ignored by f64::max/min.
        let enter = tmin.x.max(tmin.y).max(tmin.z);
        let exit = tmax.x.min(tmax.y).min(tmax.z);
        if exit < 0.0 || enter > exit {
            return None;
        }
        Some(if enter >= 0.0 { enter } else { exit })
    }
}

/// A half-line `origin + t·dir` for `t >= 0`. `dir` is unit length.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS)]
pub struct Ray {
    #[ts(type = "[number, number, number]")]
    pub origin: Vec3,
    #[ts(type = "[number, number, number]")]
    pub dir: Vec3,
}

impl Ray {
    pub fn new(origin: Vec3, dir: Vec3) -> Self {
        Ray {
            origin,
            dir: dir.normalize(),
        }
    }

    pub fn at(&self, t: f64) -> Vec3 {
        self.origin + self.dir * t
    }

    /// Distance to the horizontal plane `z = height`, if hit in front of the origin.
    pub fn intersect_plane_z(&self, height: f64) -> Option<f64> {
        if self.dir.z.abs() < 1e-12 {
            return None;
        }
        let t = (height - self.origin.z) / self.dir.z;
        (t >= 0.0 && t.is_finite()).then_some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_hits_box_front_face() {
        let b = Aabb::from_center_size(Vec3::ZERO, Vec3::splat(2.0));
        let r = Ray::new(Vec3::new(-10.0, 0.0, 0.0), Vec3::X);
        assert_eq!(b.intersect_ray(&r), Some(9.0));
    }

    #[test]
    fn ray_inside_box_hits_exit() {
        let b = Aabb::from_center_size(Vec3::ZERO, Vec3::splat(2.0));
        let r = Ray::new(Vec3::ZERO, Vec3::X);
        assert_eq!(b.intersect_ray(&r), Some(1.0));
    }

    #[test]
    fn ray_misses_box_behind() {
        let b = Aabb::from_center_size(Vec3::ZERO, Vec3::splat(2.0));
        let r = Ray::new(Vec3::new(10.0, 0.0, 0.0), Vec3::X);
        assert_eq!(b.intersect_ray(&r), None);
    }

    #[test]
    fn ground_plane() {
        let r = Ray::new(Vec3::new(0.0, 0.0, 10.0), Vec3::new(1.0, 0.0, -1.0));
        let t = r.intersect_plane_z(0.0).unwrap();
        assert!((r.at(t) - Vec3::new(10.0, 0.0, 0.0)).length() < 1e-12);
        let up = Ray::new(Vec3::new(0.0, 0.0, 10.0), Vec3::Z);
        assert_eq!(up.intersect_plane_z(0.0), None);
    }

    #[test]
    fn validity() {
        assert!(Aabb::new(Vec3::ONE, Vec3::ONE).is_valid());
        assert!(!Aabb::new(Vec3::ONE, Vec3::ZERO).is_valid());
        assert!(!Aabb::new(Vec3::splat(f64::NAN), Vec3::ONE).is_valid());
    }
}
