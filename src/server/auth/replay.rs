//! The proofs that were accepted, so that none is accepted twice.
//!
//! A proof is remembered for as long as its time is in the window, and none is forgotten before that: a full cache refuses new proofs. It is kept in memory, so after a restart the window alone limits a replay.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use crate::agent_auth::{CLOCK_WINDOW, NONCE_BYTES};

pub type Nonce = [u8; NONCE_BYTES];

/// Why a proof is not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Its time is outside the window.
    Stale,
    /// It was accepted before.
    Repeated,
    /// There is no room to remember it.
    Full,
}

/// Whether a proof made at `timestamp` is in the window at `now`, both in Unix seconds.
pub fn is_fresh(timestamp: i64, now: i64) -> bool {
    now.abs_diff(timestamp) <= CLOCK_WINDOW.unsigned_abs()
}

#[derive(Debug, Default)]
struct Accepted {
    /// The key's fingerprint and the nonce of each proof.
    proofs: HashSet<(String, Nonce)>,
    /// The same by the last second at which each is in the window.
    by_end: BTreeMap<i64, Vec<(String, Nonce)>>,
    /// How many each key has.
    by_key: HashMap<String, usize>,
}

impl Accepted {
    fn forget_until(&mut self, now: i64) {
        while let Some(end) = self.by_end.first_entry().filter(|end| *end.key() < now) {
            for proof in end.remove() {
                if let Some(count) = self.by_key.get_mut(&proof.0) {
                    *count -= 1;
                    if *count == 0 {
                        self.by_key.remove(&proof.0);
                    }
                }
                self.proofs.remove(&proof);
            }
        }
    }
}

/// One cache of accepted proofs, with room of its own.
#[derive(Debug)]
pub struct Replays {
    most: usize,
    most_per_key: usize,
    accepted: Mutex<Accepted>,
}

impl Replays {
    /// Room for `most` proofs, of which one key may have `most_per_key`.
    pub fn new(most: usize, most_per_key: usize) -> Replays {
        Replays { most, most_per_key, accepted: Mutex::default() }
    }

    /// Accepts the proof with this nonce that the key with this fingerprint made at `timestamp`, once. `now` reads the clock while no other proof is looked at.
    pub fn accept(&self, fingerprint: &str, nonce: Nonce, timestamp: i64, now: impl FnOnce() -> i64) -> Result<(), Refusal> {
        let mut accepted = self.accepted.lock().unwrap_or_else(PoisonError::into_inner);
        let now = now();
        if !is_fresh(timestamp, now) {
            return Err(Refusal::Stale);
        }
        accepted.forget_until(now);
        let proof = (fingerprint.to_owned(), nonce);
        if accepted.proofs.contains(&proof) {
            return Err(Refusal::Repeated);
        }
        let of_key = accepted.by_key.get(fingerprint).copied().unwrap_or_default();
        if accepted.proofs.len() >= self.most || of_key >= self.most_per_key {
            return Err(Refusal::Full);
        }
        accepted.by_key.insert(fingerprint.to_owned(), of_key + 1);
        accepted.by_end.entry(timestamp + CLOCK_WINDOW).or_default().push(proof.clone());
        accepted.proofs.insert(proof);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nonce(number: u8) -> Nonce {
        [number; NONCE_BYTES]
    }

    #[test]
    fn a_proof_is_accepted_once_within_a_minute_either_way() {
        let replays = Replays::new(10, 10);
        let accept = |number, timestamp, now| replays.accept("a", nonce(number), timestamp, || now);
        assert_eq!(accept(1, 1000, 1061), Err(Refusal::Stale));
        assert_eq!(accept(1, 1000, 939), Err(Refusal::Stale));
        assert_eq!(accept(1, 1000, 940), Ok(()));
        for now in [940, 1000, 1060] {
            assert_eq!(accept(1, 1000, now), Err(Refusal::Repeated), "at {now}");
        }
        // Another time makes no other proof of the same nonce, until the first is out of the window.
        assert_eq!(accept(1, 1050, 1060), Err(Refusal::Repeated));
        assert_eq!(accept(1, 1050, 1061), Ok(()));
        assert_eq!(accept(2, 1000, 1060), Ok(()));
        assert_eq!(replays.accept("b", nonce(1), 1050, || 1061), Ok(()), "another key has nonces of its own");
    }

    #[test]
    fn a_full_cache_refuses_new_proofs_and_still_knows_the_old_ones() {
        let replays = Replays::new(3, 2);
        let accept = |key: &str, number, timestamp, now| replays.accept(key, nonce(number), timestamp, || now);
        assert_eq!([accept("a", 1, 100, 100), accept("a", 2, 110, 110)], [Ok(()), Ok(())]);
        assert_eq!(accept("a", 3, 110, 110), Err(Refusal::Full), "its key has no more room");
        assert_eq!(accept("a", 1, 100, 110), Err(Refusal::Repeated));
        assert_eq!(accept("b", 1, 110, 110), Ok(()), "another key has");
        assert_eq!(accept("c", 1, 110, 110), Err(Refusal::Full), "nobody has");
        assert_eq!(accept("c", 1, 110, 160), Err(Refusal::Full), "the first is still in its window");
        assert_eq!(accept("c", 1, 110, 161), Ok(()));
        // What went away takes no room of its key either, and leaves nothing behind.
        assert_eq!(accept("a", 4, 200, 200), Ok(()));
        let accepted = replays.accepted.lock().unwrap();
        assert_eq!((accepted.proofs.len(), accepted.by_end.len(), accepted.by_key.len()), (1, 1, 1));
    }
}
