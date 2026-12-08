/// Pre-allocated stereo 64-bit float audio block for zero-allocation DSP processing.
#[derive(Debug, Clone)]
pub struct StereoBlock {
    pub left: Vec<f64>,
    pub right: Vec<f64>,
}

impl StereoBlock {
    pub fn new(frames: usize) -> Self {
        Self { left: vec![0.0; frames], right: vec![0.0; frames] }
    }

    pub fn frames(&self) -> usize {
        self.left.len()
    }

    pub fn clear(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
    }

    pub fn copy_from(&mut self, other: &Self) {
        debug_assert_eq!(self.frames(), other.frames());
        self.left.copy_from_slice(&other.left);
        self.right.copy_from_slice(&other.right);
    }

    pub fn accumulate_scaled(&mut self, other: &Self, gain: f64) {
        debug_assert_eq!(self.frames(), other.frames());
        for ((dl, dr), (sl, sr)) in
            self.left.iter_mut().zip(self.right.iter_mut()).zip(other.left.iter().zip(other.right.iter()))
        {
            *dl += *sl * gain;
            *dr += *sr * gain;
        }
    }

    pub fn accumulate_smoothed(&mut self, other: &Self, smoother: &mut crate::smoother::OnePoleSmoother) {
        debug_assert_eq!(self.frames(), other.frames());
        for ((dl, dr), (sl, sr)) in
            self.left.iter_mut().zip(self.right.iter_mut()).zip(other.left.iter().zip(other.right.iter()))
        {
            let gain = smoother.next();
            *dl += *sl * gain;
            *dr += *sr * gain;
        }
    }

    pub fn apply_gain(&mut self, gain: f64) {
        for (l, r) in self.left.iter_mut().zip(self.right.iter_mut()) {
            *l *= gain;
            *r *= gain;
        }
    }

    pub fn to_interleaved_f32(&self, out: &mut [f32]) {
        debug_assert_eq!(out.len(), self.frames() * 2);
        for (i, (l, r)) in self.left.iter().zip(self.right.iter()).enumerate() {
            out[i * 2] = *l as f32;
            out[i * 2 + 1] = *r as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_block_ops() {
        let mut a = StereoBlock::new(4);
        assert_eq!(a.frames(), 4);
        a.left.fill(0.5);
        a.right.fill(-0.25);

        let mut b = StereoBlock::new(4);
        b.copy_from(&a);
        b.apply_gain(2.0);
        assert!((b.left[0] - 1.0).abs() < 1e-9);
        assert!((b.right[0] + 0.5).abs() < 1e-9);

        a.accumulate_scaled(&b, 0.5);
        assert!((a.left[0] - 1.0).abs() < 1e-9);

        let mut interleaved = vec![0.0_f32; 8];
        a.to_interleaved_f32(&mut interleaved);
        assert!((interleaved[0] - 1.0).abs() < 1e-6);

        a.clear();
        assert_eq!(a.left[0], 0.0);
    }
}
