use std::iter;

use crate::sample::Rng;

const BASE_58: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
const HALF_LENGTH: usize = 11;

pub fn uuid(rng: &mut Rng) -> String {
    format!(
        "{}-{}-4{}-a{}-{}",
        rng.hex(8),
        rng.hex(4),
        rng.hex(3),
        rng.hex(3),
        rng.hex(12)
    )
}

pub fn message(rng: &mut Rng) -> String {
    api("msg", rng)
}

pub fn request(rng: &mut Rng) -> String {
    api("req", rng)
}

pub fn tool_call(rng: &mut Rng) -> String {
    api("toolu", rng)
}

fn api(kind: &str, rng: &mut Rng) -> String {
    format!("{kind}_01{}{}", half(rng), half(rng))
}

fn half(rng: &mut Rng) -> String {
    let rest = iter::successors(Some(rng.bits()), |rest| Some(rest / 58));
    let digits = rest.filter_map(|rest| BASE_58.get((rest % 58) as usize));
    digits.take(HALF_LENGTH).copied().map(char::from).collect()
}

pub fn checkpoint(rng: &mut Rng, position: u64, modified: i64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(48);
    bytes.extend_from_slice(&position.to_le_bytes());
    bytes.extend_from_slice(&modified.to_le_bytes());
    for _ in 0..4 {
        bytes.extend_from_slice(&rng.bits().to_le_bytes());
    }
    bytes
}
