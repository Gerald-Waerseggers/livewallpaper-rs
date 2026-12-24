//! Random numbers, and noise that changes smoothly from place to place.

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

/// Mixes the numbers of a corner until nothing can be seen of them.
fn hash(corner: [i32; 3]) -> u32 {
    let [x, y, z] = corner.map(|part| part as u32);
    let mut mixed = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ z.wrapping_mul(0xcb1a_b31f);
    mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x2c1b_3c6d);
    mixed = (mixed ^ (mixed >> 12)).wrapping_mul(0x297a_2d39);
    mixed ^ (mixed >> 15)
}

/// Simplex noise along a line, from about -1 to 1.
pub fn line(x: f32) -> f32 {
    let start = x.floor();
    let corner = |number: i32, distance: f32| {
        let hash = hash([number, 0, 0]);
        let slope = (1 + (hash & 7)) as f32 * if hash & 8 == 0 { 1.0 } else { -1.0 };
        (1.0 - distance * distance).max(0.0).powi(4) * slope * distance
    };
    let (number, distance) = (start as i32, x - start);
    0.395 * (corner(number, distance) + corner(number.wrapping_add(1), distance - 1.0))
}

/// Simplex noise in space, from about -1 to 1. (The way it is computed comes from Ken Perlin and Stefan Gustavson.)
pub fn space([x, y, z]: [f32; 3]) -> f32 {
    const SKEW: f32 = 1.0 / 3.0;
    const UNSKEW: f32 = 1.0 / 6.0;
    // Space is divided into cubes that are pressed together along their diagonal, and each cube into six pieces with
    // four corners.
    let skew = (x + y + z) * SKEW;
    let cube = [x + skew, y + skew, z + skew].map(f32::floor);
    let unskew = (cube[0] + cube[1] + cube[2]) * UNSKEW;
    let first = [x - cube[0] + unskew, y - cube[1] + unskew, z - cube[2] + unskew];
    let [a, b, c] = first;
    let (second, third) = match (a >= b, b >= c, a >= c) {
        (true, true, _) => ([1, 0, 0], [1, 1, 0]),
        (true, false, true) => ([1, 0, 0], [1, 0, 1]),
        (true, false, false) => ([0, 0, 1], [1, 0, 1]),
        (false, false, _) => ([0, 0, 1], [0, 1, 1]),
        (false, true, false) => ([0, 1, 0], [0, 1, 1]),
        (false, true, true) => ([0, 1, 0], [1, 1, 0]),
    };
    let cube = cube.map(|part| part as i32);
    let corner = |step: [i32; 3], number: f32| {
        let from: [f32; 3] = std::array::from_fn(|axis| first[axis] - step[axis] as f32 + number * UNSKEW);
        let near = 0.6 - from.iter().map(|part| part * part).sum::<f32>();
        if near <= 0.0 {
            return 0.0;
        }
        let [x, y, z] = from;
        // The slope goes to the middle of one of the twelve edges of a cube.
        let (one, other) = match hash(std::array::from_fn(|axis| cube[axis].wrapping_add(step[axis]))) % 12 {
            edge @ 0..4 => (edge, (x, y)),
            edge @ 4..8 => (edge, (x, z)),
            edge => (edge, (y, z)),
        };
        let slope = if one & 1 == 0 { other.0 } else { -other.0 } + if one & 2 == 0 { other.1 } else { -other.1 };
        near.powi(4) * slope
    };
    32.0 * (corner([0; 3], 0.0) + corner(second, 1.0) + corner(third, 2.0) + corner([1; 3], 3.0))
}

/// Adds up finer and finer noise, each half as strong as the one before.
pub fn layers(octaves: usize, noise: impl Fn(f32) -> f32) -> f32 {
    let (mut sum, mut whole, mut strength, mut detail) = (0.0, 0.0, 1.0, 1.0);
    for _ in 0..octaves.clamp(1, 8) {
        sum += noise(detail) * strength;
        whole += strength;
        strength *= 0.5;
        detail *= 2.0;
    }
    sum / whole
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

    #[test]
    fn is_smooth() {
        let mut largest = 0.0_f32;
        for step in 0..20000 {
            let at = |step: i32| step as f32 * 0.01 - 100.0;
            let (now, next) = (at(step), at(step + 1));
            let place = |x: f32| [x, x * 0.7 - 3.0, 5.0 - x * 0.31];
            for (now, next) in [(line(now), line(next)), (space(place(now)), space(place(next)))] {
                assert!((now - next).abs() < 0.08, "{now} and {next} at step {step}");
                largest = largest.max(now.abs());
            }
        }
        assert!((0.6..1.1).contains(&largest), "{largest}");
        assert_eq!(line(3.0), 0.0);
    }

    #[test]
    fn has_layers() {
        assert_eq!(layers(1, |detail| detail), 1.0);
        assert_eq!(layers(2, |detail| detail), (1.0 + 1.0) / 1.5);
    }
}
