use std::collections::HashMap;

use mix_types::{BusId, DeckId, FilterMode, MixError};

use crate::buffer::StereoBlock;
use crate::eq::IsolatorEq3;
use crate::filter::{BipolarColorFilter, DjFilter, SweepFilter};
use crate::fx::{StereoPingPongDelay, StereoReverb, StereoShimmerDelay};
use crate::insert_fx::{
    BeatRepeatRoll, Bitcrusher, Saturator, SidechainDuck, StereoChorus, StereoFlanger, StereoPanner, StereoPhaser,
    TempoAutoPan, TempoGate, TempoTremolo,
};
use crate::limiter::{TruePeakLimiter, db_to_lin};
use crate::riser::Riser;
use crate::smoother::OnePoleSmoother;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CrossfaderAssign {
    SideA,
    #[default]
    Thru,
    SideB,
}

#[derive(Debug, Clone)]
pub struct DeckParams {
    pub gain_db: f64,
    pub fader: f64,
    pub eq_low: f64,
    pub eq_mid: f64,
    pub eq_high: f64,
    pub stems: [f64; 4],
    pub filter_mode: FilterMode,
    pub filter_cutoff_hz: f64,
    pub filter_q: f64,
    pub filter_mix: f64,
    pub color_filter: f64,
    pub pan: f64,
    pub gate_mix: f64,
    pub gate_rate_beats: f64,
    pub gate_duty: f64,
    pub crush_mix: f64,
    pub crush_bits: f64,
    pub crush_downsample: usize,
    pub drive_mix: f64,
    pub drive_amount: f64,
    pub flanger_mix: f64,
    pub flanger_rate_hz: f64,
    pub flanger_feedback: f64,
    pub pitch_semitones: f64,
    pub phaser_mix: f64,
    pub phaser_rate_hz: f64,
    pub phaser_feedback: f64,
    pub chorus_mix: f64,
    pub chorus_rate_hz: f64,
    pub chorus_depth_ms: f64,
    pub duck_mix: f64,
    pub duck_rate_beats: f64,
    pub duck_release: f64,
    pub autopan_mix: f64,
    pub autopan_rate_beats: f64,
    pub tremolo_mix: f64,
    pub tremolo_rate_beats: f64,
    pub riser_mix: f64,
    pub riser_res: f64,
    /// A [`crate::RiserStyle`] number.
    pub riser_style: f64,
    /// The tonal styles' starting note, in semitones from A3.
    pub riser_pitch: f64,
    /// Semitones the tonal styles climb by the peak of the build.
    pub riser_range: f64,
    pub lpf_mix: f64,
    pub lpf_res: f64,
    pub hpf_mix: f64,
    pub hpf_res: f64,
    pub roll_active: bool,
    pub roll_beats: f64,
    pub echo_time_beats: Option<f64>,
    pub echo_feedback: Option<f64>,
    pub echo_damping: Option<f64>,
    pub shimmer_beats: Option<f64>,
    pub shimmer_feedback: Option<f64>,
    pub crossfader_assign: CrossfaderAssign,
}

impl Default for DeckParams {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            fader: 1.0,
            eq_low: 1.0,
            eq_mid: 1.0,
            eq_high: 1.0,
            stems: [1.0; 4],
            filter_mode: FilterMode::Bypass,
            filter_cutoff_hz: 1_000.0,
            filter_q: 0.707,
            filter_mix: 1.0,
            color_filter: 0.0,
            pan: 0.0,
            gate_mix: 0.0,
            gate_rate_beats: 0.5,
            gate_duty: 0.5,
            crush_mix: 0.0,
            crush_bits: 6.0,
            crush_downsample: 6,
            drive_mix: 0.0,
            drive_amount: 4.5,
            flanger_mix: 0.0,
            flanger_rate_hz: 0.35,
            flanger_feedback: 0.45,
            pitch_semitones: 0.0,
            phaser_mix: 0.0,
            phaser_rate_hz: 0.40,
            phaser_feedback: 0.45,
            chorus_mix: 0.0,
            chorus_rate_hz: 0.80,
            chorus_depth_ms: 4.5,
            duck_mix: 0.0,
            duck_rate_beats: 1.0,
            duck_release: 0.55,
            autopan_mix: 0.0,
            autopan_rate_beats: 2.0,
            tremolo_mix: 0.0,
            tremolo_rate_beats: 0.5,
            riser_mix: 0.0,
            riser_res: 2.2,
            riser_style: 0.0,
            riser_pitch: 0.0,
            riser_range: 24.0,
            lpf_mix: 0.0,
            lpf_res: 1.0,
            hpf_mix: 0.0,
            hpf_res: 1.0,
            roll_active: false,
            roll_beats: 0.5,
            echo_time_beats: None,
            echo_feedback: None,
            echo_damping: None,
            shimmer_beats: None,
            shimmer_feedback: None,
            crossfader_assign: CrossfaderAssign::Thru,
        }
    }
}

/// Per-deck DSP channel strip.
pub struct DeckChannel {
    pub id: DeckId,
    pub eq: IsolatorEq3,
    pub filter: DjFilter,
    pub color_filter: BipolarColorFilter,
    pub lpf: SweepFilter,
    pub hpf: SweepFilter,
    pub roll: BeatRepeatRoll,
    pub gate: TempoGate,
    pub crusher: Bitcrusher,
    pub saturator: Saturator,
    pub flanger: StereoFlanger,
    pub phaser: StereoPhaser,
    pub chorus: StereoChorus,
    pub duck: SidechainDuck,
    pub autopan: TempoAutoPan,
    pub tremolo: TempoTremolo,
    pub riser: Riser,
    pub panner: StereoPanner,
    pub params: DeckParams,
    gain_smoother: OnePoleSmoother,
    fader_smoother: OnePoleSmoother,
    pub sends: HashMap<BusId, f64>,
    send_smoothers: HashMap<BusId, OnePoleSmoother>,
    pub work_block: StereoBlock,
}

impl DeckChannel {
    pub fn new(id: DeckId, sample_rate: u32, block_size: usize) -> Self {
        let mut send_smoothers = HashMap::new();
        for bus in ["echo", "reverb", "shimmer"] {
            send_smoothers.insert(bus.to_string(), OnePoleSmoother::new(0.0, 8.0, sample_rate));
        }
        Self {
            id,
            eq: IsolatorEq3::new(sample_rate),
            filter: DjFilter::new(sample_rate),
            color_filter: BipolarColorFilter::new(sample_rate),
            lpf: SweepFilter::low_pass(sample_rate),
            hpf: SweepFilter::high_pass(sample_rate),
            roll: BeatRepeatRoll::new(sample_rate),
            gate: TempoGate::new(sample_rate),
            crusher: Bitcrusher::new(sample_rate),
            saturator: Saturator::new(sample_rate),
            flanger: StereoFlanger::new(sample_rate),
            phaser: StereoPhaser::new(sample_rate),
            chorus: StereoChorus::new(sample_rate),
            duck: SidechainDuck::new(sample_rate),
            autopan: TempoAutoPan::new(sample_rate),
            tremolo: TempoTremolo::new(sample_rate),
            riser: Riser::new(sample_rate),
            panner: StereoPanner::new(sample_rate),
            params: DeckParams::default(),
            gain_smoother: OnePoleSmoother::new(1.0, 8.0, sample_rate),
            fader_smoother: OnePoleSmoother::new(1.0, 8.0, sample_rate),
            sends: HashMap::new(),
            send_smoothers,
            work_block: StereoBlock::new(block_size),
        }
    }

    pub fn process_in_place(&mut self, crossfader_gain: f64, bpm: f64, block_start_beat: f64) {
        self.roll.set_params(self.params.roll_active, self.params.roll_beats, bpm);
        self.roll.process(&mut self.work_block);

        self.eq.set_gains(self.params.eq_low, self.params.eq_mid, self.params.eq_high);
        self.eq.process(&mut self.work_block);

        self.filter.set_params(
            self.params.filter_mode,
            self.params.filter_cutoff_hz,
            self.params.filter_q,
            self.params.filter_mix,
        );
        self.filter.process(&mut self.work_block);

        self.color_filter.set_color(self.params.color_filter);
        self.color_filter.process(&mut self.work_block);

        self.lpf.set_params(self.params.lpf_mix, self.params.lpf_res);
        self.lpf.process(&mut self.work_block);

        self.hpf.set_params(self.params.hpf_mix, self.params.hpf_res);
        self.hpf.process(&mut self.work_block);

        self.saturator.set_params(self.params.drive_mix, self.params.drive_amount);
        self.saturator.process(&mut self.work_block);

        self.crusher.set_params(self.params.crush_mix, self.params.crush_bits, self.params.crush_downsample);
        self.crusher.process(&mut self.work_block);

        self.chorus.set_params(self.params.chorus_mix, self.params.chorus_rate_hz, self.params.chorus_depth_ms);
        self.chorus.process(&mut self.work_block);

        self.flanger.set_params(self.params.flanger_mix, self.params.flanger_rate_hz, self.params.flanger_feedback);
        self.flanger.process(&mut self.work_block);

        self.phaser.set_params(self.params.phaser_mix, self.params.phaser_rate_hz, self.params.phaser_feedback);
        self.phaser.process(&mut self.work_block);

        self.gate.set_params(self.params.gate_mix, self.params.gate_rate_beats, self.params.gate_duty);
        self.gate.process(&mut self.work_block, bpm);

        self.tremolo.set_params(self.params.tremolo_mix, self.params.tremolo_rate_beats);
        self.tremolo.process(&mut self.work_block, bpm, block_start_beat);

        self.duck.set_params(self.params.duck_mix, self.params.duck_rate_beats, self.params.duck_release);
        self.duck.process(&mut self.work_block, bpm, block_start_beat);

        self.panner.set_pan(self.params.pan);
        self.panner.process(&mut self.work_block);

        self.autopan.set_params(self.params.autopan_mix, self.params.autopan_rate_beats);
        self.autopan.process(&mut self.work_block, bpm, block_start_beat);

        self.riser.set_params(
            self.params.riser_mix,
            self.params.riser_res,
            self.params.riser_style,
            self.params.riser_pitch,
            self.params.riser_range,
        );
        self.riser.process(&mut self.work_block, bpm, block_start_beat);

        self.gain_smoother.set_target(db_to_lin(self.params.gain_db));
        self.fader_smoother.set_target(self.params.fader.clamp(0.0, 1.0) * crossfader_gain);

        for (l, r) in self.work_block.left.iter_mut().zip(self.work_block.right.iter_mut()) {
            let g = self.gain_smoother.next() * self.fader_smoother.next();
            *l *= g;
            *r *= g;
        }
    }

    pub fn reset(&mut self) {
        self.eq.reset();
        self.filter.reset();
        self.color_filter.reset();
        self.lpf.reset();
        self.hpf.reset();
        self.roll.reset();
        self.gate.reset();
        self.crusher.reset();
        self.saturator.reset();
        self.flanger.reset();
        self.phaser.reset();
        self.chorus.reset();
        self.duck.reset();
        self.autopan.reset();
        self.tremolo.reset();
        self.riser.reset();
        self.work_block.clear();
        for s in self.send_smoothers.values_mut() {
            s.snap(0.0);
        }
    }

    pub fn snap_send(&mut self, bus_id: &str, level: f64) {
        self.sends.insert(bus_id.to_string(), level);
        if let Some(s) = self.send_smoothers.get_mut(bus_id) {
            s.snap(level.max(0.0));
        }
    }
}

pub enum FxProcessor {
    Echo(StereoPingPongDelay),
    Reverb(StereoReverb),
    Shimmer(StereoShimmerDelay),
}

pub struct FxBus {
    pub id: BusId,
    pub processor: FxProcessor,
    pub return_gain: f64,
    pub accum_block: StereoBlock,
    had_input: bool,
    tail_active: bool,
    silent_blocks: usize,
    holdoff_blocks: usize,
}

impl FxBus {
    pub fn new_echo(id: BusId, sample_rate: u32, block_size: usize) -> Self {
        let holdoff_blocks = (sample_rate as usize * 4) / block_size.max(1) + 4;
        Self {
            id,
            processor: FxProcessor::Echo(StereoPingPongDelay::new(sample_rate, 4.0)),
            return_gain: 1.0,
            accum_block: StereoBlock::new(block_size),
            had_input: false,
            tail_active: false,
            silent_blocks: 0,
            holdoff_blocks,
        }
    }

    pub fn new_shimmer(id: BusId, sample_rate: u32, block_size: usize) -> Self {
        let holdoff_blocks = (sample_rate as usize * 4) / block_size.max(1) + 4;
        Self {
            id,
            processor: FxProcessor::Shimmer(StereoShimmerDelay::new(sample_rate, 4.0)),
            return_gain: 1.0,
            accum_block: StereoBlock::new(block_size),
            had_input: false,
            tail_active: false,
            silent_blocks: 0,
            holdoff_blocks,
        }
    }

    pub fn new_reverb(id: BusId, sample_rate: u32, block_size: usize) -> Self {
        let holdoff_blocks = (sample_rate as usize * 4) / block_size.max(1) + 4;
        Self {
            id,
            processor: FxProcessor::Reverb(StereoReverb::new(sample_rate)),
            return_gain: 1.0,
            accum_block: StereoBlock::new(block_size),
            had_input: false,
            tail_active: false,
            silent_blocks: 0,
            holdoff_blocks,
        }
    }

    pub fn process_into(&mut self, master: &mut StereoBlock) {
        if !self.had_input && !self.tail_active {
            return;
        }
        if self.had_input {
            self.tail_active = true;
            self.silent_blocks = 0;
        }
        self.had_input = false;
        match &mut self.processor {
            FxProcessor::Echo(delay) => delay.process_wet(&mut self.accum_block),
            FxProcessor::Reverb(rev) => rev.process_wet(&mut self.accum_block),
            FxProcessor::Shimmer(shim) => shim.process_wet(&mut self.accum_block),
        }
        let peak = self
            .accum_block
            .left
            .iter()
            .chain(&self.accum_block.right)
            .fold(0.0_f64, |acc, &s| acc.max(s.abs()));
        if peak > 1e-7 {
            self.silent_blocks = 0;
            master.accumulate_scaled(&self.accum_block, self.return_gain);
        } else {
            self.silent_blocks += 1;
            if self.silent_blocks >= self.holdoff_blocks {
                self.tail_active = false;
                match &mut self.processor {
                    FxProcessor::Echo(delay) => delay.reset(),
                    FxProcessor::Reverb(rev) => rev.reset(),
                    FxProcessor::Shimmer(shim) => shim.reset(),
                }
            }
        }
        self.accum_block.clear();
    }
}

/// N-deck / N-bus pull-based mixer graph with `f64` summing and lookahead true-peak limiting.
pub struct AudioGraph {
    pub sample_rate: u32,
    pub block_size: usize,
    pub decks: HashMap<DeckId, DeckChannel>,
    pub deck_echoes: HashMap<DeckId, FxBus>,
    pub deck_shimmers: HashMap<DeckId, FxBus>,
    pub fx_buses: HashMap<BusId, FxBus>,
    pub crossfader: f64, // -1.0 (Side A) .. 0.0 (Center) .. +1.0 (Side B)
    pub bpm: f64,
    pub block_start_beat: f64,
    pub echo_beats: f64,
    pub echo_feedback: f64,
    pub echo_damping: f64,
    pub reverb_size: f64,
    pub reverb_damping: f64,
    pub shimmer_beats: f64,
    pub shimmer_feedback: f64,
    pub master_block: StereoBlock,
    pub limiter: TruePeakLimiter,
}

impl AudioGraph {
    pub fn new(sample_rate: u32, block_size: usize, deck_ids: &[DeckId], ceiling_dbtp: f64) -> Result<Self, MixError> {
        let mut decks = HashMap::new();
        let mut deck_echoes = HashMap::new();
        let mut deck_shimmers = HashMap::new();
        for id in deck_ids {
            decks.insert(id.clone(), DeckChannel::new(id.clone(), sample_rate, block_size));
            deck_echoes.insert(id.clone(), FxBus::new_echo(format!("echo:{id}"), sample_rate, block_size));
            deck_shimmers.insert(id.clone(), FxBus::new_shimmer(format!("shimmer:{id}"), sample_rate, block_size));
        }

        let mut fx_buses = HashMap::new();
        fx_buses.insert("echo".to_string(), FxBus::new_echo("echo".to_string(), sample_rate, block_size));
        fx_buses.insert("reverb".to_string(), FxBus::new_reverb("reverb".to_string(), sample_rate, block_size));
        fx_buses.insert("shimmer".to_string(), FxBus::new_shimmer("shimmer".to_string(), sample_rate, block_size));

        Ok(Self {
            sample_rate,
            block_size,
            decks,
            deck_echoes,
            deck_shimmers,
            fx_buses,
            crossfader: 0.0,
            bpm: 124.0,
            block_start_beat: 0.0,
            echo_beats: 0.75,
            echo_feedback: 0.45,
            echo_damping: 0.35,
            reverb_size: 0.89,
            reverb_damping: 0.24,
            shimmer_beats: 0.5,
            shimmer_feedback: 0.65,
            master_block: StereoBlock::new(block_size),
            limiter: TruePeakLimiter::new(sample_rate, ceiling_dbtp),
        })
    }

    /// Equal-power crossfader law for Side A / Side B.
    fn crossfader_gain(&self, assign: CrossfaderAssign) -> f64 {
        let x = ((self.crossfader + 1.0) * 0.5).clamp(0.0, 1.0); // 0.0 = A, 1.0 = B
        match assign {
            CrossfaderAssign::Thru => 1.0,
            CrossfaderAssign::SideA => (x * std::f64::consts::FRAC_PI_2).cos(),
            CrossfaderAssign::SideB => (x * std::f64::consts::FRAC_PI_2).sin(),
        }
    }

    /// Processes decks and FX buses into `self.master_block` without running the master limiter yet.
    pub fn process_mix_only(&mut self) {
        self.master_block.clear();

        let xf_a = self.crossfader_gain(CrossfaderAssign::SideA);
        let xf_b = self.crossfader_gain(CrossfaderAssign::SideB);

        let bpm = self.bpm;
        let block_start_beat = self.block_start_beat;
        let default_echo_beats = self.echo_beats;
        let echo_fb = self.echo_feedback;
        let echo_damp = self.echo_damping;
        let default_shimmer_beats = self.shimmer_beats;
        let default_shimmer_fb = self.shimmer_feedback;

        for (deck_id, deck) in &mut self.decks {
            let xf = match deck.params.crossfader_assign {
                CrossfaderAssign::SideA => xf_a,
                CrossfaderAssign::SideB => xf_b,
                CrossfaderAssign::Thru => 1.0,
            };
            deck.process_in_place(xf, bpm, block_start_beat);

            let deck_echo_beats = deck.params.echo_time_beats.unwrap_or(default_echo_beats);
            let deck_echo_fb = deck.params.echo_feedback.unwrap_or(echo_fb);
            let deck_echo_damp = deck.params.echo_damping.unwrap_or(echo_damp);
            if let Some(echo_bus) = self.deck_echoes.get_mut(deck_id)
                && let FxProcessor::Echo(delay) = &mut echo_bus.processor
            {
                delay.set_tempo_synced(bpm, deck_echo_beats, deck_echo_fb, deck_echo_damp);
            }

            let deck_shim_beats = deck.params.shimmer_beats.unwrap_or(default_shimmer_beats);
            let deck_shim_fb = deck.params.shimmer_feedback.unwrap_or(default_shimmer_fb);
            if let Some(shim_bus) = self.deck_shimmers.get_mut(deck_id)
                && let FxProcessor::Shimmer(shim) = &mut shim_bus.processor
            {
                shim.set_tempo_synced(bpm, deck_shim_beats, deck_shim_fb);
            }

            // Accumulate post-fader sends into FX buses with per-sample smoothing
            for (bus_id, &send_level) in &deck.sends {
                let target = send_level.max(0.0);
                if let Some(smoother) = deck.send_smoothers.get_mut(bus_id) {
                    smoother.set_target(target);
                } else {
                    let mut s = OnePoleSmoother::new(0.0, 8.0, self.sample_rate);
                    s.set_target(target);
                    deck.send_smoothers.insert(bus_id.clone(), s);
                }
            }
            for (bus_id, smoother) in &mut deck.send_smoothers {
                let target = deck.sends.get(bus_id).copied().unwrap_or(0.0).max(0.0);
                smoother.set_target(target);
                if target <= 1e-6 && smoother.current() <= 1e-6 {
                    smoother.snap(0.0);
                    continue;
                }
                if bus_id == "echo" {
                    if let Some(echo_bus) = self.deck_echoes.get_mut(deck_id) {
                        echo_bus.had_input = true;
                        echo_bus.accum_block.accumulate_smoothed(&deck.work_block, smoother);
                    }
                } else if bus_id == "shimmer" {
                    if let Some(shim_bus) = self.deck_shimmers.get_mut(deck_id) {
                        shim_bus.had_input = true;
                        shim_bus.accum_block.accumulate_smoothed(&deck.work_block, smoother);
                    }
                } else if let Some(bus) = self.fx_buses.get_mut(bus_id) {
                    bus.had_input = true;
                    bus.accum_block.accumulate_smoothed(&deck.work_block, smoother);
                }
            }

            self.master_block.accumulate_scaled(&deck.work_block, 1.0);
        }

        if let Some(rev_bus) = self.fx_buses.get_mut("reverb")
            && let FxProcessor::Reverb(rev) = &mut rev_bus.processor
        {
            rev.set_params(self.reverb_size, self.reverb_damping);
        }

        for echo_bus in self.deck_echoes.values_mut() {
            echo_bus.process_into(&mut self.master_block);
        }

        for shim_bus in self.deck_shimmers.values_mut() {
            shim_bus.process_into(&mut self.master_block);
        }

        for bus in self.fx_buses.values_mut() {
            bus.process_into(&mut self.master_block);
        }
    }

    /// Runs the lookahead true-peak limiter over `self.master_block`.
    pub fn limit_master(&mut self) {
        self.limiter.process(&mut self.master_block);
    }

    /// Processes one block: each deck's `work_block` should be populated before calling.
    /// Outputs final limited stereo `f64` audio in `self.master_block`.
    pub fn process_block(&mut self) {
        self.process_mix_only();
        self.limit_master();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_graph_sums_decks_and_crossfader_laws() {
        let decks = vec!["A".to_string(), "B".to_string()];
        let mut graph = AudioGraph::new(48_000, 512, &decks, -1.0).expect("graph");

        // Warm up smoothers & test Side A solo via crossfader = -1.0
        graph.crossfader = -1.0;
        graph.decks.get_mut("A").unwrap().params.crossfader_assign = CrossfaderAssign::SideA;
        graph.decks.get_mut("B").unwrap().params.crossfader_assign = CrossfaderAssign::SideB;

        for _ in 0..8 {
            graph.decks.get_mut("A").unwrap().work_block.left.fill(0.4);
            graph.decks.get_mut("A").unwrap().work_block.right.fill(0.4);
            graph.decks.get_mut("B").unwrap().work_block.left.fill(0.8);
            graph.decks.get_mut("B").unwrap().work_block.right.fill(0.8);
            graph.process_block();
        }

        let avg = graph.master_block.left.iter().sum::<f64>() / 512.0;
        assert!((avg - 0.4).abs() < 0.05, "expected ~0.4 from Deck A only, got {avg}");
    }

    #[test]
    fn independent_deck_echo_timing_and_reverb_tails() {
        let decks = vec!["A".to_string(), "B".to_string()];
        let mut graph = AudioGraph::new(48_000, 1000, &decks, -1.0).expect("graph");
        graph.bpm = 120.0; // 24_000 samples per beat
        graph.crossfader = 0.0;

        // Deck A uses 0.25 beat echo (6_000 samples); Deck B uses 0.5 beat echo (12_000 samples).
        let deck_a = graph.decks.get_mut("A").unwrap();
        deck_a.params.crossfader_assign = CrossfaderAssign::Thru;
        deck_a.params.echo_time_beats = Some(0.25);
        deck_a.snap_send("echo", 1.0);
        deck_a.work_block.left[0] = 0.5;
        deck_a.work_block.right[0] = 0.5;

        graph.decks.get_mut("B").unwrap().params.echo_time_beats = Some(0.5);

        let mut max_per_block = Vec::new();
        for blk in 0..15 {
            if blk > 0 {
                graph.decks.get_mut("A").unwrap().work_block.clear();
            }
            graph.decks.get_mut("B").unwrap().work_block.clear();
            graph.process_block();
            let peak = graph
                .master_block
                .left
                .iter()
                .chain(graph.master_block.right.iter())
                .fold(0.0_f64, |m, &x| m.max(x.abs()));
            max_per_block.push(peak);
        }

        // At 6000 samples (block 6), Deck A's quarter-beat ping-pong echo arrives.
        assert!(max_per_block[6] > 0.05, "expected Deck A echo in block 6, peaks={max_per_block:?}");

        // Reverb send on Deck B produces a tail after input stops.
        let mut graph = AudioGraph::new(48_000, 1000, &decks, -1.0).expect("graph");
        let deck_b = graph.decks.get_mut("B").unwrap();
        deck_b.params.crossfader_assign = CrossfaderAssign::Thru;
        deck_b.sends.insert("reverb".into(), 1.0);
        deck_b.work_block.left.fill(0.4);
        deck_b.work_block.right.fill(0.4);
        graph.process_block();

        let mut reverb_tail = 0.0_f64;
        for _ in 0..4 {
            graph.decks.get_mut("B").unwrap().work_block.clear();
            graph.process_block();
            for &s in &graph.master_block.left {
                reverb_tail = reverb_tail.max(s.abs());
            }
        }
        assert!(reverb_tail > 0.01, "expected reverb tail after dry signal stopped, got {reverb_tail}");
    }

    #[test]
    fn idle_fx_and_buses_bypass_cleanly_and_wake_on_send() {
        let decks = vec!["A".to_string()];
        let mut graph = AudioGraph::new(48_000, 512, &decks, 0.0).expect("graph");
        graph.decks.get_mut("A").unwrap().params.crossfader_assign = CrossfaderAssign::Thru;

        // Idle graph leaves all FX buses bypassed.
        for i in 0..4 {
            let d = graph.decks.get_mut("A").unwrap();
            for j in 0..512 {
                let s = 0.25 * ((i * 512 + j) as f64 * 0.05).sin();
                d.work_block.left[j] = s;
                d.work_block.right[j] = s;
            }
            graph.process_mix_only();
            assert!(!graph.deck_echoes["A"].tail_active);
            assert!(!graph.deck_shimmers["A"].tail_active);
            assert!(!graph.fx_buses["reverb"].tail_active);
        }

        // Sending to shimmer wakes the bus cleanly, then after draining it goes idle again.
        let d = graph.decks.get_mut("A").unwrap();
        d.snap_send("shimmer", 0.5);
        d.work_block.left.fill(0.3);
        d.work_block.right.fill(0.3);
        graph.process_mix_only();
        assert!(graph.deck_shimmers["A"].tail_active);

        let d = graph.decks.get_mut("A").unwrap();
        d.snap_send("shimmer", 0.0);
        for _ in 0..2500 {
            let d = graph.decks.get_mut("A").unwrap();
            d.work_block.clear();
            graph.process_mix_only();
        }
        assert!(!graph.deck_shimmers["A"].tail_active);

        // Idle insert FX leave samples bit-identical.
        let mut ref_block = StereoBlock::new(256);
        for (i, (l, r)) in ref_block.left.iter_mut().zip(&mut ref_block.right).enumerate() {
            let s = 0.4 * (i as f64 * 0.1).sin();
            *l = s;
            *r = -s;
        }
        let mut blk = ref_block.clone();
        crate::insert_fx::StereoFlanger::new(48_000).process(&mut blk);
        crate::insert_fx::StereoPhaser::new(48_000).process(&mut blk);
        crate::insert_fx::StereoChorus::new(48_000).process(&mut blk);
        crate::insert_fx::StereoPanner::new(48_000).process(&mut blk);
        crate::insert_fx::TempoGate::new(48_000).process(&mut blk, 124.0);
        crate::insert_fx::Bitcrusher::new(48_000).process(&mut blk);
        crate::insert_fx::Saturator::new(48_000).process(&mut blk);
        crate::insert_fx::SidechainDuck::new(48_000).process(&mut blk, 124.0, 0.0);
        crate::insert_fx::TempoAutoPan::new(48_000).process(&mut blk, 124.0, 0.0);
        crate::insert_fx::TempoTremolo::new(48_000).process(&mut blk, 124.0, 0.0);
        assert_eq!(blk.left, ref_block.left);
        assert_eq!(blk.right, ref_block.right);
    }
}
