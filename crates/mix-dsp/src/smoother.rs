/// Per-sample one-pole exponential smoother to eliminate parameter zipper noise.
#[derive(Debug, Clone, Copy)]
pub struct OnePoleSmoother {
    current: f64,
    target: f64,
    coeff: f64,
}

impl OnePoleSmoother {
    pub fn new(initial: f64, time_ms: f64, sample_rate: u32) -> Self {
        let tau = (time_ms * 0.001).max(1e-6);
        let coeff = (-1.0 / (tau * sample_rate as f64)).exp();
        Self { current: initial, target: initial, coeff }
    }

    pub fn set_target(&mut self, target: f64) {
        self.target = target;
    }

    pub fn snap(&mut self, value: f64) {
        self.current = value;
        self.target = value;
    }

    /// Advances the smoother by one sample and returns the smoothed value.
    #[allow(clippy::should_implement_trait)]
    #[inline]
    pub fn next(&mut self) -> f64 {
        self.current = self.target + self.coeff * (self.current - self.target);
        self.current
    }

    pub fn current(&self) -> f64 {
        self.current
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    #[inline]
    pub fn is_idle_zero(&self) -> bool {
        self.current < 1e-6 && self.target < 1e-6
    }

    #[inline]
    pub fn is_settled_near(&self, value: f64, eps: f64) -> bool {
        (self.current - value).abs() < eps && (self.target - value).abs() < eps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoother_converges_and_snaps() {
        let mut s = OnePoleSmoother::new(0.0, 5.0, 48_000);
        assert_eq!(s.current(), 0.0);
        s.set_target(1.0);
        for _ in 0..4800 {
            s.next();
        }
        assert!((s.current() - 1.0).abs() < 1e-6);
        s.snap(0.25);
        assert_eq!(s.current(), 0.25);
    }
}
