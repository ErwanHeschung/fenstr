//! Optional audio visualizer (`audio_visualizer yes`): bars behind the terminal text
//! that move with the sound the computer plays. `capture` and `spectrum` have no GPUI types.

pub mod capture;
#[cfg(test)]
mod eval;
mod meter;
pub mod spectrum;
pub mod visualizer;
