use crate::{BODY_SIZE, Rng};

const CHOICES: usize = 16;

pub fn pick_spawn(
    spawns: &[(i32, i32)],
    seed: u64,
    safe_distance: i32,
    distance_to_danger: impl Fn((i32, i32)) -> i32,
) -> (i32, i32) {
    let count = spawns.len();
    let stride = count.div_ceil(CHOICES);
    let first = Rng::new(seed).below(count as i32) as usize;

    let mut best = (spawns[first], -1);
    for choice in 0..count.min(CHOICES) {
        let spawn = spawns[(first + choice * stride) % count];
        let distance = distance_to_danger(spawn);
        if distance >= safe_distance {
            return spawn;
        }
        if distance > best.1 {
            best = (spawn, distance);
        }
    }
    if best.1 >= BODY_SIZE {
        return best.0;
    }
    spawns
        .iter()
        .copied()
        .find(|&spawn| distance_to_danger(spawn) >= BODY_SIZE)
        .unwrap_or(best.0)
}
