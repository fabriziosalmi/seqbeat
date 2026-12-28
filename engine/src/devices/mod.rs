//! Built-in devices (one instrument and the stock audio effects) and plugin hosting.

#[cfg(target_os = "macos")]
pub mod au;
pub mod autofilter;
pub mod compressor;
pub mod crusher;
pub mod delay;
pub mod drive;
pub mod drumbuss;
pub mod drumsynth;
pub mod eq3;
pub mod eq8;
pub mod filter;
pub mod limiter;
pub mod mbd;
pub mod reverb;
pub mod saturator;
pub mod utility;
