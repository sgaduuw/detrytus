//! The `entropy` CSR's source.
//!
//! Seeded, it is the same stream as the Python core's
//! `random.Random(seed).getrandbits(48)`, so both cores read the same
//! values and can be compared step by step, and a run can be repeated:
//! MT19937 seeded with `init_by_array([seed])`, as CPython seeds from a
//! small non-negative integer, and 48 bits built from two 32-bit
//! outputs, the first as the low word. That stream is predictable from a
//! few of its values, so it is no use for keys.
//!
//! From the host (`Entropy::host`), each read is a word of 27 random
//! trits, every value equally likely, from the host's own random source
//! (`/dev/urandom`), fit for keys: what a program generating them needs.

use std::io::Read;

const N: usize = 624;
const M: usize = 397;

/// 3^27, the number of words.
const WORDS: u64 = 7_625_597_484_987;

pub enum Entropy {
    Seeded(Box<Mt>),
    Host(Option<std::io::BufReader<std::fs::File>>),
}

impl Entropy {
    /// The seeded, repeatable stream.
    pub fn new(seed: u32) -> Self {
        Entropy::Seeded(Box::new(Mt::new(seed)))
    }

    /// The host's random source, opened at the first read.
    pub fn host() -> Self {
        Entropy::Host(None)
    }

    /// The next value the CSR reads.
    pub fn read(&mut self) -> i64 {
        match self {
            Entropy::Seeded(mt) => mt.next48(),
            Entropy::Host(source) => {
                let source = source.get_or_insert_with(|| {
                    let file = std::fs::File::open("/dev/urandom")
                        .expect("the entropy CSR reads the host's /dev/urandom");
                    std::io::BufReader::new(file)
                });
                // 43 random bits until they make a number below 3^27
                // (about 7 tries in 8 do), so that every word is as
                // likely as every other.
                loop {
                    let mut bytes = [0; 8];
                    source.read_exact(&mut bytes).expect("reading the host's /dev/urandom");
                    let n = u64::from_le_bytes(bytes) >> 21;
                    if n < WORDS {
                        return n as i64 - (WORDS as i64 - 1) / 2;
                    }
                }
            }
        }
    }

    /// A seed for another hart's stream: from the seeded stream, or
    /// none, as a hart started from the host's source reads it too.
    pub fn next_seed(&mut self) -> Option<u32> {
        match self {
            Entropy::Seeded(mt) => Some(mt.next48() as u32),
            Entropy::Host(_) => None,
        }
    }
}

/// MT19937, as CPython's `random` (module comment).
pub struct Mt {
    state: [u32; N],
    index: usize,
}

impl Mt {
    pub fn new(seed: u32) -> Self {
        let mut mt = Mt { state: [0; N], index: N };
        mt.init(19_650_218);
        mt.mix_key(&[seed]);
        mt
    }

    fn init(&mut self, s: u32) {
        self.state[0] = s;
        for i in 1..N {
            let prev = self.state[i - 1];
            self.state[i] =
                1_812_433_253u32.wrapping_mul(prev ^ (prev >> 30)).wrapping_add(i as u32);
        }
    }

    fn mix_key(&mut self, key: &[u32]) {
        let mt = &mut self.state;
        let (mut i, mut j) = (1, 0);
        for _ in 0..N.max(key.len()) {
            let prev = mt[i - 1];
            mt[i] = (mt[i] ^ (prev ^ (prev >> 30)).wrapping_mul(1_664_525))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..N - 1 {
            let prev = mt[i - 1];
            mt[i] =
                (mt[i] ^ (prev ^ (prev >> 30)).wrapping_mul(1_566_083_941)).wrapping_sub(i as u32);
            i += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
        }
        mt[0] = 0x8000_0000;
    }

    fn twist(&mut self) {
        let mt = &mut self.state;
        for i in 0..N {
            let y = (mt[i] & 0x8000_0000) | (mt[(i + 1) % N] & 0x7fff_ffff);
            let mag = if y & 1 == 1 { 0x9908_b0df } else { 0 };
            mt[i] = mt[(i + M) % N] ^ (y >> 1) ^ mag;
        }
        self.index = 0;
    }

    fn next_u32(&mut self) -> u32 {
        if self.index >= N {
            self.twist();
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// 48 random bits, as `getrandbits(48)`.
    pub fn next48(&mut self) -> i64 {
        let lo = self.next_u32() as i64;
        let hi = (self.next_u32() >> 16) as i64;
        lo | (hi << 32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_python_random() {
        // random.Random(1).getrandbits(32) twice, then getrandbits(48).
        let mut e = Mt::new(1);
        assert_eq!((e.next_u32(), e.next_u32()), (577_090_037, 2_444_712_010));
        let mut e = Entropy::new(1);
        let got: Vec<i64> = (0..3).map(|_| e.read()).collect();
        assert_eq!(got, vec![160_215_742_132_725, 225_820_135_221_983, 17_762_970_155_972]);
    }

    #[test]
    fn host_words_are_words_and_differ() {
        let mut e = Entropy::host();
        let got: Vec<i64> = (0..64).map(|_| e.read()).collect();
        let half = (WORDS as i64 - 1) / 2;
        assert!(got.iter().all(|w| (-half..=half).contains(w)));
        // 64 equal words from a uniform source would be a miracle.
        assert!(got.iter().any(|&w| w != got[0]));
        assert!(got.iter().any(|&w| w < 0) && got.iter().any(|&w| w > 0));
    }
}
