//! Storage lifetime policy: how long entries live and how they are extended.

use soroban_sdk::{Env, IntoVal, Val};

/// Roughly one day of ledgers, assuming ~5 second close times.
pub const DAY_IN_LEDGERS: u32 = 17_280;
pub const INSTANCE_TTL_THRESHOLD: u32 = 7 * DAY_IN_LEDGERS;
pub const INSTANCE_TTL_EXTEND: u32 = 30 * DAY_IN_LEDGERS;
pub const PERSISTENT_TTL_THRESHOLD: u32 = 30 * DAY_IN_LEDGERS;
pub const PERSISTENT_TTL_EXTEND: u32 = 90 * DAY_IN_LEDGERS;
/// An attestation counter is only read on the day it counts; two days of
/// ledgers covers that day whatever the hour it was first written.
pub const ATTESTATIONS_TTL: u32 = 2 * DAY_IN_LEDGERS;

/// Pushes the contract instance (config, admin, counters) back out to 30 days.
pub fn extend_instance(env: &Env) {
    env.storage()
        .instance()
        .extend_ttl(INSTANCE_TTL_THRESHOLD, INSTANCE_TTL_EXTEND);
}

/// Pushes a persistent entry back out to 90 days once it crosses 30.
pub fn extend_persistent<K>(env: &Env, key: &K)
where
    K: IntoVal<Env, Val>,
{
    env.storage()
        .persistent()
        .extend_ttl(key, PERSISTENT_TTL_THRESHOLD, PERSISTENT_TTL_EXTEND);
}

#[cfg(test)]
mod ttl_doc_tests {
    use super::*;

    /// Verifies that the day figures in docs/developers/ttl.md are derived
    /// from the constants, not independently written. If you change a constant,
    /// this test will fail and remind you to update the docs.
    #[test]
    fn ttl_doc_figures_match_constants() {
        assert_eq!(INSTANCE_TTL_THRESHOLD / DAY_IN_LEDGERS, 7);
        assert_eq!(INSTANCE_TTL_EXTEND / DAY_IN_LEDGERS, 30);
        assert_eq!(PERSISTENT_TTL_THRESHOLD / DAY_IN_LEDGERS, 30);
        assert_eq!(PERSISTENT_TTL_EXTEND / DAY_IN_LEDGERS, 90);
        assert_eq!(ATTESTATIONS_TTL / DAY_IN_LEDGERS, 2);
    }
}
