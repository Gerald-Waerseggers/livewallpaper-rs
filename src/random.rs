//! Random numbers.

use std::hash::{BuildHasher, Hasher, RandomState};

/// Makes random numbers with very little work (xorshift64*).
#[derive(Clone, Debug)]
pub struct Random(u64);

impl Default for Random {
    fn default() -> Self {
        // The standard library gives other numbers to every hasher.
        Self::new(RandomState::new().build_hasher().finish())
    }
}

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn next(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as u32
    }

    /// A number from 0 to 1, without the 1 itself.
    pub fn part(&mut self) -> f32 {
        (self.next() >> 8) as f32 / 16_777_216.0
    }

    pub fn between(&mut self, min: f32, max: f32) -> f32 {
        min + self.part() * (max - min)
    }

    /// Another source of random numbers.
    pub fn split(&mut self) -> Self {
        Self::new(u64::from(self.next()) << 32 | u64::from(self.next()))
    }

    /// A whole number that is smaller than `count`, or 0.
    pub fn below(&mut self, count: usize) -> usize {
        ((u64::from(self.next()) * count as u64) >> 32) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_random_but_not_too_much() {
        let mut random = Random::new(7);
        let numbers: Vec<f32> = (0..10000).map(|_| random.part()).collect();
        assert!(numbers.iter().all(|number| (0.0..1.0).contains(number)));
        let mean = numbers.iter().sum::<f32>() / numbers.len() as f32;
        assert!((mean - 0.5).abs() < 0.02, "{mean}");
        let mut counts = [0; 4];
        (0..4000).for_each(|_| counts[random.below(4)] += 1);
        assert!(counts.iter().all(|&count| (850..1150).contains(&count)), "{counts:?}");
        assert_eq!(random.below(0), 0);
        assert_ne!(Random::default().next(), Random::default().next());
    }
}
