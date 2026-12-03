//! Property tests without a dependency: a small generator of cases, and a runner that names the
//! case that failed. `SEED=7 cargo test name` runs that one case again.

pub struct Rng(u64);

impl Rng {
    /// xorshift64*: plenty for picking test cases.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// 0 to `n` - 1; 0 when there is nothing to choose from.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() >> 33) as usize % n.max(1)
    }

    /// `low` to `high`, both included.
    pub fn range(&mut self, low: i32, high: i32) -> i32 {
        low + self.below((high - low + 1) as usize) as i32
    }

    pub fn flip(&mut self) -> bool {
        self.below(2) == 1
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        items.get(self.below(items.len())).copied()
    }
}

/// Runs `property` on `cases` generated cases. It fails by panicking, and the seed of the case is then printed.
pub fn check(cases: u64, property: impl Fn(&mut Rng)) {
    struct Named(u64);
    impl Drop for Named {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("the property does not hold for SEED={}", self.0);
            }
        }
    }
    let only: Option<u64> = std::env::var("SEED").ok().and_then(|seed| seed.parse().ok());
    for seed in only.map_or(1..=cases, |seed| seed..=seed) {
        let _named = Named(seed);
        property(&mut Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1));
    }
}
