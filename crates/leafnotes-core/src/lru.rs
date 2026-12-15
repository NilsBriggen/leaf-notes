//! A least-recently-used cache with a **memory cap** (a number of bytes, not of entries).
//!
//! Pictures, PDF tiles and ink tiles differ a hundredfold in size, so counting entries would
//! either waste memory or evict too soon. Every value reports its [`Weighted::weight`] in bytes;
//! the cache keeps the sum at or under its capacity by dropping the least recently used entries.
//!
//! Two ways in:
//! - [`LruCache::insert`] is strict: the total never exceeds the capacity, and a value that is
//!   larger than the whole cache is refused (handed back).
//! - [`LruCache::insert_unbounded`] stores without evicting; the owner then calls
//!   [`LruCache::trim_where`] to evict only what it considers safe to lose (the pictures on
//!   screen right now are not).
use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

/// The memory a cached value holds, in bytes.
pub trait Weighted {
    fn weight(&self) -> usize;
}

struct Slot<V> {
    value: V,
    weight: usize,
    /// Position in the recency order (larger = more recently used).
    tick: u64,
}

/// What the cache has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LruStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    /// Values refused because they were larger than the whole cache.
    pub rejected: u64,
}

pub struct LruCache<K, V> {
    map: HashMap<K, Slot<V>>,
    /// Recency order: oldest tick first.
    order: BTreeMap<u64, K>,
    bytes: usize,
    capacity: usize,
    tick: u64,
    stats: LruStats,
}

impl<K: Hash + Eq + Clone, V: Weighted> LruCache<K, V> {
    pub fn new(capacity_bytes: usize) -> Self {
        Self { map: HashMap::new(), order: BTreeMap::new(), bytes: 0, capacity: capacity_bytes, tick: 0, stats: LruStats::default() }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Bytes held right now.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn stats(&self) -> LruStats {
        self.stats
    }

    pub fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }

    /// Look at a value without making it recent.
    pub fn peek(&self, k: &K) -> Option<&V> {
        self.map.get(k).map(|s| &s.value)
    }

    /// The value, now the most recently used.
    pub fn get(&mut self, k: &K) -> Option<&V> {
        self.get_mut(k).map(|v| &*v)
    }

    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        self.tick += 1;
        let tick = self.tick;
        match self.map.get_mut(k) {
            Some(s) => {
                self.order.remove(&s.tick);
                s.tick = tick;
                self.order.insert(tick, k.clone());
                self.stats.hits += 1;
                Some(&mut s.value)
            }
            None => {
                self.stats.misses += 1;
                None
            }
        }
    }

    /// Store a value as the most recent one, evicting the least recent entries until it fits.
    /// A value heavier than the whole capacity is not stored and comes back as `Err`. Replacing
    /// a key frees the old value's bytes first.
    pub fn insert(&mut self, k: K, v: V) -> Result<(), V> {
        let w = v.weight();
        if w > self.capacity {
            self.stats.rejected += 1;
            // an older value under this key would now be stale: don't keep serving it
            self.remove(&k);
            return Err(v);
        }
        self.insert_unbounded(k, v);
        self.evict_down_to(self.capacity, |_, _| true);
        Ok(())
    }

    /// Store a value as the most recent one without evicting anything (the total may exceed the
    /// capacity until [`trim_where`](Self::trim_where) runs).
    pub fn insert_unbounded(&mut self, k: K, v: V) {
        self.remove(&k);
        self.tick += 1;
        let weight = v.weight();
        self.order.insert(self.tick, k.clone());
        self.bytes += weight;
        self.map.insert(k, Slot { value: v, weight, tick: self.tick });
    }

    pub fn remove(&mut self, k: &K) -> Option<V> {
        let s = self.map.remove(k)?;
        self.order.remove(&s.tick);
        self.bytes = self.bytes.saturating_sub(s.weight);
        Some(s.value)
    }

    /// Evict least-recently-used entries while the total is over the capacity, skipping entries
    /// `evictable` says to keep. Returns how many were evicted. Stops (over the cap) when only
    /// protected entries remain.
    pub fn trim_where(&mut self, evictable: impl Fn(&K, &V) -> bool) -> usize {
        self.evict_down_to(self.capacity, evictable)
    }

    /// Change the capacity; a smaller one evicts at once.
    pub fn set_capacity(&mut self, capacity_bytes: usize) -> usize {
        self.capacity = capacity_bytes;
        self.evict_down_to(capacity_bytes, |_, _| true)
    }

    /// Drop every entry the predicate rejects (not counted as evictions: this is invalidation).
    /// Returns how many were dropped.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) -> usize {
        let doomed: Vec<K> = self.map.iter().filter(|(k, s)| !keep(k, &s.value)).map(|(k, _)| k.clone()).collect();
        for k in &doomed {
            self.remove(k);
        }
        doomed.len()
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.bytes = 0;
    }

    /// Evict the entries with the highest `score` first (`None`: this entry is protected) until
    /// the total is at or under `limit`. The score also gets the entry's *age*: how many cache
    /// operations ago it was last used (0 = the newest). Stops over the limit when only protected
    /// entries remain. Returns how many were evicted.
    pub fn trim_scored(&mut self, limit: usize, score: impl Fn(&K, &V, u64) -> Option<f64>) -> usize {
        if self.bytes <= limit {
            return 0;
        }
        let now = self.tick;
        let mut scored: Vec<(f64, K)> =
            self.map.iter().filter_map(|(k, s)| score(k, &s.value, now.saturating_sub(s.tick)).filter(|x| !x.is_nan()).map(|x| (x, k.clone()))).collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut n = 0;
        for (_, k) in scored {
            if self.bytes <= limit {
                break;
            }
            self.remove(&k);
            self.stats.evictions += 1;
            n += 1;
        }
        n
    }

    /// Bytes of the entries `pred` says yes to.
    pub fn bytes_where(&self, pred: impl Fn(&K, &V) -> bool) -> usize {
        self.map.iter().filter(|(k, s)| pred(k, &s.value)).map(|(_, s)| s.weight).sum()
    }

    fn evict_down_to(&mut self, limit: usize, evictable: impl Fn(&K, &V) -> bool) -> usize {
        if self.bytes <= limit {
            return 0;
        }
        let mut victims: Vec<K> = vec![];
        let mut freed = 0usize;
        for k in self.order.values() {
            if self.bytes.saturating_sub(freed) <= limit {
                break;
            }
            if let Some(s) = self.map.get(k) {
                if evictable(k, &s.value) {
                    freed += s.weight;
                    victims.push(k.clone());
                }
            }
        }
        for k in &victims {
            self.remove(k);
            self.stats.evictions += 1;
        }
        victims.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value that weighs exactly what it says.
    #[derive(Debug, PartialEq)]
    struct Blob(usize);
    impl Weighted for Blob {
        fn weight(&self) -> usize {
            self.0
        }
    }

    fn cache(cap: usize) -> LruCache<&'static str, Blob> {
        LruCache::new(cap)
    }

    #[test]
    fn evicts_the_least_recently_used_first() {
        let mut c = cache(30);
        c.insert("a", Blob(10)).expect("fits");
        c.insert("b", Blob(10)).expect("fits");
        c.insert("c", Blob(10)).expect("fits");
        assert_eq!((c.len(), c.bytes()), (3, 30));
        // touching "a" makes "b" the oldest
        assert!(c.get(&"a").is_some());
        c.insert("d", Blob(10)).expect("fits after evicting");
        assert!(!c.contains(&"b"), "b was least recently used");
        assert!(c.contains(&"a") && c.contains(&"c") && c.contains(&"d"));
        assert_eq!(c.stats().evictions, 1);
    }

    #[test]
    fn peek_does_not_refresh() {
        let mut c = cache(20);
        c.insert("a", Blob(10)).expect("fits");
        c.insert("b", Blob(10)).expect("fits");
        assert!(c.peek(&"a").is_some());
        c.insert("c", Blob(10)).expect("fits");
        assert!(!c.contains(&"a"), "peek left a the oldest");
    }

    #[test]
    fn one_big_value_evicts_several_small_ones() {
        let mut c = cache(100);
        for (i, k) in ["a", "b", "c", "d"].into_iter().enumerate() {
            c.insert(k, Blob(20 + i)).expect("fits");
        }
        c.insert("big", Blob(70)).expect("fits after evicting");
        assert!(c.bytes() <= 100, "cap held: {}", c.bytes());
        assert!(c.contains(&"big"));
        assert!(!c.contains(&"a") && !c.contains(&"b"));
    }

    #[test]
    fn the_total_never_exceeds_the_cap_under_a_long_run() {
        let mut c: LruCache<u32, Blob> = LruCache::new(1000);
        let mut seed = 7u32;
        for i in 0..5000u32 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let size = 1 + (seed >> 8) as usize % 300;
            let key = (seed >> 3) % 64;
            let _ = c.insert(key, Blob(size));
            if i % 3 == 0 {
                c.get(&((seed >> 5) % 64));
            }
            assert!(c.bytes() <= 1000, "cap exceeded at step {i}: {}", c.bytes());
        }
        // the byte count is the sum of what is actually held
        let sum: usize = (0..64u32).filter_map(|k| c.peek(&k)).map(|b| b.0).sum();
        assert_eq!(sum, c.bytes());
    }

    #[test]
    fn a_value_bigger_than_the_cache_is_refused_and_leaves_no_stale_copy() {
        let mut c = cache(50);
        c.insert("a", Blob(10)).expect("fits");
        c.insert("b", Blob(20)).expect("fits");
        let back = c.insert("a", Blob(51));
        assert_eq!(back, Err(Blob(51)));
        assert!(!c.contains(&"a"), "the old, now outdated, value is gone");
        assert!(c.contains(&"b"), "other entries are untouched");
        assert_eq!((c.bytes(), c.stats().rejected), (20, 1));
    }

    #[test]
    fn replacing_a_key_frees_the_old_weight() {
        let mut c = cache(100);
        c.insert("a", Blob(60)).expect("fits");
        c.insert("a", Blob(30)).expect("fits");
        assert_eq!((c.len(), c.bytes()), (1, 30));
    }

    #[test]
    fn shrinking_the_capacity_evicts_at_once() {
        let mut c = cache(100);
        for k in ["a", "b", "c", "d"] {
            c.insert(k, Blob(25)).expect("fits");
        }
        assert_eq!(c.set_capacity(60), 2);
        assert_eq!(c.bytes(), 50);
        assert!(c.contains(&"c") && c.contains(&"d"));
        // growing back does not bring anything back, and fits again
        c.set_capacity(100);
        c.insert("e", Blob(50)).expect("fits");
        assert_eq!(c.bytes(), 100);
    }

    #[test]
    fn trim_where_spares_protected_entries_even_over_the_cap() {
        let mut c = cache(40);
        for k in ["a", "b", "c"] {
            c.insert_unbounded(k, Blob(30));
        }
        assert_eq!(c.bytes(), 90, "unbounded insert evicts nothing");
        // "a" (oldest) is on screen: the trim skips it and takes b, then c is enough
        let n = c.trim_where(|k, _| *k != "a");
        assert_eq!(n, 2);
        assert!(c.contains(&"a"));
        assert_eq!(c.bytes(), 30);
        // only protected entries left: nothing more to take
        c.insert_unbounded("d", Blob(30));
        assert_eq!(c.trim_where(|_, _| false), 0);
        assert_eq!(c.bytes(), 60);
    }

    #[test]
    fn retain_invalidates_without_counting_evictions() {
        let mut c: LruCache<(u32, u32), Blob> = LruCache::new(1000);
        for page in 0..3 {
            for tile in 0..4 {
                c.insert((page, tile), Blob(10)).expect("fits");
            }
        }
        assert_eq!(c.retain(|(page, _), _| *page != 1), 4);
        assert_eq!((c.len(), c.bytes(), c.stats().evictions), (8, 80, 0));
    }

    #[test]
    fn counts_hits_and_misses() {
        let mut c = cache(10);
        c.insert("a", Blob(5)).expect("fits");
        assert!(c.get(&"a").is_some());
        assert!(c.get(&"zz").is_none());
        let s = c.stats();
        assert_eq!((s.hits, s.misses), (1, 1));
    }
}
