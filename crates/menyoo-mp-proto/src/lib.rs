//! `menyoo-mp-proto`: Pure-Rust, zero-external-dependency, `#![no_std]` + `alloc` cross-platform
//! multiplayer wire protocol (`MYCP` v3 + `MYRL` v1) and pure-math synchronization engine.
//!
//! Designed for byte-for-byte wire compatibility across Windows PC, Linux/Proton, and little-endian
//! x86-64 FreeBSD/Prospero C99 clients via `include/menyoo_mp_proto.h`.

#![no_std]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "std")]
pub mod guest_save;
pub mod math_core;
pub mod mycp;
pub mod myrl;
pub mod save_sync;
pub mod sync_math;
pub mod wire;

pub use math_core::{
    DEG_TO_RAD, Quat, RAD_TO_DEG, acosf, asinf, atan2f, cosf, lerp_angle_deg, roundf,
    shortest_angle_delta_deg, sinf, sqrtf, tanf, vec3_add, vec3_dist, vec3_dot, vec3_len,
    vec3_scale, vec3_sub, wrap_angle_deg,
};
#[cfg(feature = "std")]
pub use guest_save::*;
pub use mycp::*;
pub use myrl::*;
pub use save_sync::*;
pub use sync_math::*;
pub use wire::*;
