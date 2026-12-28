//! seqbeat engine.
//!
//! The audio thread owns an [`engine::Engine`]. The UI owns a [`engine::Controller`]
//! and talks to the engine only through a lock-free command queue; the engine
//! answers through atomics in [`engine::Shared`]. Devices are allocated on the UI
//! thread, moved into the engine through the queue and sent back through a second
//! queue to be freed, so the audio callback never allocates, frees or locks.

pub mod device;
pub mod devices;
pub mod dsp;
pub mod engine;
pub mod ffi;
pub mod host;
pub mod interp;
pub mod limiter;
pub mod pdc;
pub mod truepeak;
pub mod midi;
pub mod onsets;
pub mod stream;
pub mod stretch;
pub mod wav;

pub use device::{DeviceKind, DeviceSlot, ParamInfo, Unit};
pub use engine::*;
