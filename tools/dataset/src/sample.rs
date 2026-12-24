use rand_xoshiro::{
    Xoshiro256PlusPlus,
    rand_core::{Rng as _, SeedableRng},
};

/// Points of a quantile function, as (share of values below, value), rising in both.
pub type Curve = &'static [(f64, f64)];

/// Draws that are the same on every platform: integer arithmetic, IEEE basic operations and `libm`.
pub struct Rng(Xoshiro256PlusPlus);

impl Rng {
    pub fn new(seed: u64, stream: u64, index: u64) -> Self {
        let mixed = mix(mix(seed).wrapping_add(stream)).wrapping_add(index);
        Self(Xoshiro256PlusPlus::seed_from_u64(mix(mixed)))
    }

    /// In `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.0.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    pub fn bits(&mut self) -> u64 {
        self.0.next_u64()
    }

    /// In `[0, bound)`, or 0 if the bound is 0.
    pub fn below(&mut self, bound: usize) -> usize {
        ((self.unit() * bound as f64) as usize).min(bound.saturating_sub(1))
    }

    /// Favours low numbers.
    pub fn skewed_below(&mut self, bound: usize) -> usize {
        let unit = self.unit();
        ((unit * unit * bound as f64) as usize).min(bound.saturating_sub(1))
    }

    pub fn between(&mut self, low: u64, high: u64) -> u64 {
        low + self.below((high - low) as usize + 1) as u64
    }

    pub fn chance(&mut self, probability: f64) -> bool {
        self.unit() < probability
    }

    pub fn weighted<'a, T>(&mut self, choices: &'a [(T, f64)]) -> Option<&'a T> {
        let mut left = self.unit() * choices.iter().map(|(_, weight)| weight).sum::<f64>();
        choices
            .iter()
            .find(|(_, weight)| {
                left -= weight;
                left < 0.0
            })
            .or_else(|| choices.last())
            .map(|(value, _)| value)
    }

    pub fn pick(&mut self, choices: &[&'static str]) -> &'static str {
        choices.get(self.below(choices.len())).copied().unwrap_or_default()
    }

    pub fn draw(&mut self, curve: Curve) -> u64 {
        let unit = self.unit();
        quantile(curve, unit)
    }

    /// Log-uniform in `[low, high)`, both above zero.
    pub fn spread(&mut self, low: f64, high: f64) -> f64 {
        let unit = self.unit();
        interpolate(low, high, unit)
    }

    pub fn hex(&mut self, digits: usize) -> String {
        let mut text = String::with_capacity(digits + 16);
        while text.len() < digits {
            text.push_str(&format!("{:016x}", self.bits()));
        }
        text.truncate(digits);
        text
    }
}

fn mix(value: u64) -> u64 {
    let mut value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

fn interpolate(low: f64, high: f64, share: f64) -> f64 {
    if low > 0.0 && high > 0.0 {
        libm::exp(libm::log(low) + share * (libm::log(high) - libm::log(low)))
    } else {
        low + share * (high - low)
    }
}

/// Interpolates on a logarithmic scale between the points, which suits heavy tails.
pub fn quantile(curve: Curve, unit: f64) -> u64 {
    let mut previous = (0.0, curve.first().map_or(0.0, |point| point.1));
    for &(share, value) in curve {
        if unit <= share {
            let within = if share > previous.0 {
                (unit - previous.0) / (share - previous.0)
            } else {
                1.0
            };
            return libm::round(interpolate(previous.1, value, within)) as u64;
        }
        previous = (share, value);
    }
    libm::round(previous.1) as u64
}
