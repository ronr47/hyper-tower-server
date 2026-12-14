use std::fs::File;
use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

/// Harvests physical entropy from x86_64 instructions (when available), /dev/urandom, and clock jitter.
pub fn harvest_silicon_seed(salt: u64) -> u64 {
    let mut seed = salt.wrapping_mul(0x9e3779b97f4a7c15);

    if let Ok(nanos) = SystemTime::now().duration_since(UNIX_EPOCH) {
        seed ^= nanos.as_nanos() as u64;
    }

    if let Ok(mut f) = File::open("/dev/urandom") {
        let mut buf = [0u8; 16];
        if f.read_exact(&mut buf).is_ok() {
            let a = u64::from_le_bytes(buf[0..8].try_into().unwrap());
            let b = u64::from_le_bytes(buf[8..16].try_into().unwrap());
            seed ^= a.wrapping_add(b.rotate_left(17));
        }
    }

    #[cfg(target_arch = "x86_64")]
    unsafe {
        let tsc = std::arch::x86_64::_rdtsc();
        seed ^= tsc.rotate_left(23);
        let mut hw_rand: u64 = 0;
        if std::arch::is_x86_feature_detected!("rdrand")
            && std::arch::x86_64::_rdrand64_step(&mut hw_rand) == 1
        {
            seed ^= hw_rand;
        }
    }

    // SplitMix64 avalanche
    seed ^= seed >> 30;
    seed = seed.wrapping_mul(0xbf58476d1ce4e5b9);
    seed ^= seed >> 27;
    seed = seed.wrapping_mul(0x94d049bb133111eb);
    seed ^ (seed >> 31)
}

/// Zero-allocation WyRand generator for inner-loop Monte Carlo sweeps.
pub struct WyRand {
    state: u64,
}

impl WyRand {
    pub fn new(seed: u64) -> Self {
        Self { state: seed | 1 }
    }

    #[inline(always)]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0xa0761d6478bd642f);
        let t = (self.state as u128).wrapping_mul((self.state ^ 0xe7037ed1a0b428db) as u128);
        ((t >> 64) ^ t) as u64
    }

    #[inline(always)]
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64))
    }
}
