use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::engine::EngineError;

pub const RNG_ALGORITHM_ID: &str = "xoshiro256**";
pub const RNG_ALGORITHM_VERSION: u32 = 1;

/// A small, portable deterministic generator whose complete state can be saved.
///
/// The xoshiro256** algorithm is suitable for reproducible game mechanics, but
/// is not intended for cryptographic use.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeterministicRng {
    state: [u64; 4],
}

impl DeterministicRng {
    pub fn seeded(seed: u64) -> Self {
        let mut value = seed;
        let mut state = [0; 4];
        for slot in &mut state {
            value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut mixed = value;
            mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            *slot = mixed ^ (mixed >> 31);
        }
        Self { state }
    }

    pub fn from_state(state: [u64; 4]) -> Result<Self, EngineError> {
        if !Self::is_valid_state(&state) {
            return Err(EngineError::validation(
                "RNG_STATE_INVALID",
                "xoshiro256** state cannot be all zeroes",
            ));
        }
        Ok(Self { state })
    }

    pub fn is_valid_state(state: &[u64; 4]) -> bool {
        state.iter().any(|value| *value != 0)
    }

    pub fn state(&self) -> [u64; 4] {
        self.state
    }

    pub fn next_u64(&mut self) -> u64 {
        let result = self.state[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let temporary = self.state[1] << 17;

        self.state[2] ^= self.state[0];
        self.state[3] ^= self.state[1];
        self.state[1] ^= self.state[2];
        self.state[0] ^= self.state[3];
        self.state[2] ^= temporary;
        self.state[3] = self.state[3].rotate_left(45);
        result
    }

    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    pub fn range_u32(&mut self, range: RangeInclusive<u32>) -> u32 {
        let start = *range.start();
        let end = *range.end();
        assert!(start <= end, "random range start must not exceed its end");
        let width = u64::from(end) - u64::from(start) + 1;
        let zone = u64::MAX - (u64::MAX % width);
        loop {
            let value = self.next_u64();
            if value < zone {
                return start + (value % width) as u32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DeterministicRng;

    #[test]
    fn restored_state_continues_the_same_sequence() {
        let mut original = DeterministicRng::seeded(1234);
        for _ in 0..17 {
            original.next_u64();
        }
        let mut restored = DeterministicRng::from_state(original.state()).unwrap();
        assert_eq!(
            (0..20).map(|_| original.next_u64()).collect::<Vec<_>>(),
            (0..20).map(|_| restored.next_u64()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn bounded_values_stay_inside_inclusive_range() {
        let mut rng = DeterministicRng::seeded(99);
        for _ in 0..1000 {
            assert!((4..=9).contains(&rng.range_u32(4..=9)));
        }
    }

    #[test]
    fn rejects_the_invalid_all_zero_state_instead_of_reseeding() {
        assert_eq!(
            DeterministicRng::from_state([0; 4]).unwrap_err().code(),
            "RNG_STATE_INVALID"
        );
    }
}
