#![forbid(unsafe_code)]
//! Rivet physics: triangle-mesh collision queries and the arcade kart vehicle.

pub mod trimesh;
pub mod vehicle;

pub use trimesh::{Contact, RayHit, Surface, TriMesh};
pub use vehicle::{
    BodyContact, BoostTier, DriftState, DriveInput, VehicleParams, VehicleState, collide_chassis,
    collide_karts, step, step_graded,
};
