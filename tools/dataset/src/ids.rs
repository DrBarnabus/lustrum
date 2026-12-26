use crate::sample::Rng;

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
    format!("msg_01{}", rng.hex(22))
}

pub fn request(rng: &mut Rng) -> String {
    format!("req_01{}", rng.hex(22))
}

pub fn tool_call(rng: &mut Rng) -> String {
    format!("toolu_01{}", rng.hex(22))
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
