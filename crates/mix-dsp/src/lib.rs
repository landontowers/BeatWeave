pub mod buffer;
pub mod eq;
pub mod filter;
pub mod fx;
pub mod graph;
pub mod insert_fx;
pub mod limiter;
pub mod loudness;
pub mod resampler;
pub mod riser;
pub mod rubberband;
pub mod smoother;

pub use buffer::StereoBlock;
pub use eq::IsolatorEq3;
pub use filter::{BipolarColorFilter, DjFilter, SweepFilter};
pub use fx::{StereoPingPongDelay, StereoReverb};
pub use graph::{AudioGraph, CrossfaderAssign, DeckChannel, DeckParams, FxBus, FxProcessor};
pub use insert_fx::{BeatRepeatRoll, Bitcrusher, Saturator, StereoFlanger, StereoPanner, TempoGate};
pub use limiter::{TruePeakLimiter, db_to_lin};
pub use loudness::measure_integrated_lufs;
pub use resampler::{StreamResampler, VinylResampler, resample_stereo, resample_stereo_f32_cancellable};
pub use riser::{Riser, RiserStyle};
pub use rubberband::RubberBandStretcher;
pub use smoother::OnePoleSmoother;

/// Zeroes subnormals and non-finite values in IIR/feedback state so decaying tails neither stall
/// x86-64 CPUs with denormal traps nor poison filters with NaNs.
#[inline]
pub fn flush_denormal(x: f64) -> f64 {
    if !x.is_finite() || x.abs() < 1e-24 { 0.0 } else { x }
}
