//! Public checks that already passed in this process, so that authority read again from the store
//! is not proven again from the same bytes.
//!
//! Only the outcome of a pure function of its inputs is kept, and only a pass: a failed check runs
//! again. An entry is a keyed BLAKE3 digest over the check's kind and every input with its length,
//! so any other byte, key or signature is another entry. Nothing secret goes in. What the check
//! does not decide (who may sign, revocation, expiry, canonical form) stays with its callers.

use std::{
    collections::HashSet,
    sync::{LazyLock, Mutex, PoisonError},
};

/// How many passes one generation holds. A full one replaces the generation before it, so at most
/// twice as many are kept; one that is gone is only checked again.
const GENERATION: usize = 4096;

/// Which pure check passed.
#[derive(Clone, Copy)]
pub(crate) enum Check {
    /// A strict Ed25519 verification of key, message and signature.
    Ed25519Strict,
    /// An X25519 public key HPKE accepts.
    HpkeKey,
}

impl Check {
    const fn tag(self) -> u8 {
        match self {
            Self::Ed25519Strict => 1,
            Self::HpkeKey => 2,
        }
    }
}

#[derive(Default)]
struct Passed {
    recent: HashSet<[u8; 32]>,
    before: HashSet<[u8; 32]>,
}

impl Passed {
    /// Whether `digest` passed; one from the generation before moves to the recent one.
    fn holds(&mut self, digest: &[u8; 32]) -> bool {
        if self.recent.contains(digest) {
            return true;
        }
        if self.before.contains(digest) {
            self.keep(*digest);
            return true;
        }
        false
    }

    fn keep(&mut self, digest: [u8; 32]) {
        if self.recent.len() >= GENERATION {
            self.before = std::mem::take(&mut self.recent);
        }
        self.recent.insert(digest);
    }
}

static PASSED: LazyLock<Mutex<Passed>> = LazyLock::new(Mutex::default);

fn digest(check: Check, inputs: &[&[u8]]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("hub.crypto.passed-public-checks.v1");
    hash.update(&[check.tag()]);
    for input in inputs {
        hash.update(&(input.len() as u64).to_le_bytes());
        hash.update(input);
    }
    *hash.finalize().as_bytes()
}

/// Runs `verify`, a pure function of exactly `inputs`, unless it passed for them before.
pub(crate) fn once<E>(
    check: Check,
    inputs: &[&[u8]],
    verify: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    let digest = digest(check, inputs);
    // No caller's code runs under the lock, so a poisoned one still holds whole digests.
    if PASSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .holds(&digest)
    {
        return Ok(());
    }
    verify()?;
    PASSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .keep(digest);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_pass_is_reused_for_exactly_its_inputs_and_a_failure_never() {
        let runs = Cell::new(0);
        let run = |check, inputs: &[&[u8]], passes: bool| {
            once(check, inputs, || {
                runs.set(runs.get() + 1);
                if passes { Ok(()) } else { Err("refused") }
            })
        };
        let inputs: [&[u8]; 2] = [b"checked-tests key", b"message"];
        assert!(run(Check::Ed25519Strict, &inputs, false).is_err());
        assert!(run(Check::Ed25519Strict, &inputs, false).is_err());
        assert_eq!(runs.get(), 2, "a failure is checked again");
        assert!(run(Check::Ed25519Strict, &inputs, true).is_ok());
        assert!(run(Check::Ed25519Strict, &inputs, false).is_ok());
        assert_eq!(runs.get(), 3, "a pass is not");
        for other in [
            [b"checked-tests key".as_slice(), b"messagf".as_slice()],
            [b"checked-tests kez".as_slice(), b"message".as_slice()],
            [b"checked-tests keym".as_slice(), b"essage".as_slice()],
        ] {
            assert!(run(Check::Ed25519Strict, &other, false).is_err());
        }
        assert!(run(Check::HpkeKey, &inputs, false).is_err());
        assert_eq!(runs.get(), 7);
    }

    #[test]
    fn a_used_pass_outlives_a_full_generation_and_an_unused_one_goes() {
        let mut passed = Passed::default();
        let entry = |n: usize| {
            let mut digest = [0; 32];
            digest[..8].copy_from_slice(&(n as u64).to_le_bytes());
            digest
        };
        passed.keep(entry(0));
        passed.keep(entry(1));
        for n in 2..=GENERATION {
            passed.keep(entry(n));
        }
        assert!(passed.holds(&entry(0)));
        for n in GENERATION + 1..3 * GENERATION {
            passed.keep(entry(n));
            assert!(passed.recent.len() + passed.before.len() <= 2 * GENERATION);
            assert!(n % 512 != 0 || passed.holds(&entry(0)));
        }
        assert!(passed.holds(&entry(0)));
        assert!(!passed.holds(&entry(1)));
    }
}
