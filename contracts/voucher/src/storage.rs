use sci_common as common;
use soroban_sdk::{contracttype, Address, BytesN, Env, TryFromVal, Val, Vec};

use crate::{DEFAULT_DISPUTE_WINDOW_BOUNDS, DEFAULT_MAX_ATTESTATIONS_PER_DAY};

use crate::types::{
    Config, DataKey, Exposure, Voucher, VoucherError, VoucherOptions, VoucherStatus,
};

/// How a voucher is laid out in storage.
///
/// `Voucher` is a named struct, which the host encodes as an XDR map: every
/// field is stored with its name as a symbol key, so thirteen field names ride
/// along in every voucher entry and are paid for in rent for its whole life.
/// This tuple struct is encoded as an XDR vec — values only, in order — and
/// leaves out the id, which is already in the entry's key. The public API
/// still takes and returns `Voucher`; only the bytes at rest change.
///
/// Field order is part of the storage format: never reorder, only append.
///
/// Not in the contract spec: it is `pub(crate)` and never crosses the
/// contract boundary, which is what soroban-sdk 29 keys the spec off.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StoredVoucher(
    Address,         // 0  funder
    BytesN<32>,      // 1  beneficiary_ref
    Address,         // 2  provider
    u32,             // 3  service_code
    i128,            // 4  amount
    VoucherStatus,   // 5  status
    u64,             // 6  created_at
    u64,             // 7  expires_at
    u64,             // 8  claimed_at
    u64,             // 9  attested_at
    u64,             // 10 dispute_deadline
    Option<Address>, // 11 attester
    u32,             // 12 updated_ledger
    u64,             // 13 disputed_at
    u32,             // 14 response_code
    u32,             // 15 outcome_code
    Option<Address>, // 16 co_funder
    i128,            // 17 co_funder_share
);

/// Older positional layouts, kept only so a voucher written by an earlier
/// deployment still decodes. New writes always use `StoredVoucher`; a read
/// falls back to the longest version whose field count matches and defaults
/// the fields that version predates to `0`.
///
/// The layouts are a strict prefix chain, appended in the order the fields
/// were added to the protocol:
///   V1 (12) → V2 (13, `+updated_ledger`) → V3 (14, `+disputed_at`) →
///   V4 (15, `+response_code`) → V5 (16, `+outcome_code`) →
///   StoredVoucher (18, `+co_funder, +co_funder_share`).
#[contracttype]
#[derive(Clone)]
pub(crate) struct StoredVoucherV1(
    pub(crate) Address,
    pub(crate) BytesN<32>,
    pub(crate) Address,
    pub(crate) u32,
    pub(crate) i128,
    pub(crate) VoucherStatus,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,             // dispute_deadline
    pub(crate) Option<Address>, // attester
);

#[contracttype]
#[derive(Clone)]
pub(crate) struct StoredVoucherV2(
    pub(crate) Address,
    pub(crate) BytesN<32>,
    pub(crate) Address,
    pub(crate) u32,
    pub(crate) i128,
    pub(crate) VoucherStatus,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) Option<Address>,
    pub(crate) u32, // updated_ledger
);

#[contracttype]
#[derive(Clone)]
pub(crate) struct StoredVoucherV3(
    pub(crate) Address,
    pub(crate) BytesN<32>,
    pub(crate) Address,
    pub(crate) u32,
    pub(crate) i128,
    pub(crate) VoucherStatus,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) Option<Address>,
    pub(crate) u32, // updated_ledger
    pub(crate) u64, // disputed_at
);

#[contracttype]
#[derive(Clone)]
pub(crate) struct StoredVoucherV4(
    pub(crate) Address,
    pub(crate) BytesN<32>,
    pub(crate) Address,
    pub(crate) u32,
    pub(crate) i128,
    pub(crate) VoucherStatus,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) Option<Address>,
    pub(crate) u32, // updated_ledger
    pub(crate) u64, // disputed_at
    pub(crate) u32, // response_code
);

#[contracttype]
#[derive(Clone)]
pub(crate) struct StoredVoucherV5(
    pub(crate) Address,
    pub(crate) BytesN<32>,
    pub(crate) Address,
    pub(crate) u32,
    pub(crate) i128,
    pub(crate) VoucherStatus,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) u64,
    pub(crate) Option<Address>,
    pub(crate) u32, // updated_ledger
    pub(crate) u64, // disputed_at
    pub(crate) u32, // response_code
    pub(crate) u32, // outcome_code
);

impl StoredVoucher {
    pub(crate) fn from_voucher(v: &Voucher) -> Self {
        StoredVoucher(
            v.funder.clone(),
            v.beneficiary_ref.clone(),
            v.provider.clone(),
            v.service_code,
            v.amount,
            v.status,
            v.created_at,
            v.expires_at,
            v.claimed_at,
            v.attested_at,
            v.dispute_deadline,
            v.attester.clone(),
            v.updated_ledger,
            v.disputed_at,
            v.response_code,
            v.outcome_code,
            v.co_funder.clone(),
            v.co_funder_share,
        )
    }

    pub(crate) fn into_voucher(self, id: u64) -> Voucher {
        Voucher {
            id,
            funder: self.0,
            beneficiary_ref: self.1,
            provider: self.2,
            service_code: self.3,
            amount: self.4,
            status: self.5,
            created_at: self.6,
            expires_at: self.7,
            claimed_at: self.8,
            attested_at: self.9,
            dispute_deadline: self.10,
            attester: self.11,
            updated_ledger: self.12,
            disputed_at: self.13,
            response_code: self.14,
            outcome_code: self.15,
            co_funder: self.16,
            co_funder_share: self.17,
        }
    }
}

impl StoredVoucherV5 {
    pub(crate) fn into_voucher(self, id: u64) -> Voucher {
        Voucher {
            id,
            funder: self.0,
            beneficiary_ref: self.1,
            provider: self.2,
            service_code: self.3,
            amount: self.4,
            status: self.5,
            created_at: self.6,
            expires_at: self.7,
            claimed_at: self.8,
            attested_at: self.9,
            dispute_deadline: self.10,
            attester: self.11,
            updated_ledger: self.12,
            disputed_at: self.13,
            response_code: self.14,
            outcome_code: self.15,
            co_funder: None,
            co_funder_share: 0,
        }
    }
}

impl StoredVoucherV1 {
    pub(crate) fn into_voucher(self, id: u64) -> Voucher {
        Voucher {
            id,
            funder: self.0,
            beneficiary_ref: self.1,
            provider: self.2,
            service_code: self.3,
            amount: self.4,
            status: self.5,
            created_at: self.6,
            expires_at: self.7,
            claimed_at: self.8,
            attested_at: self.9,
            dispute_deadline: self.10,
            attester: self.11,
            updated_ledger: 0,
            disputed_at: 0,
            response_code: 0,
            outcome_code: 0,
            co_funder: None,
            co_funder_share: 0,
        }
    }
}

impl StoredVoucherV2 {
    pub(crate) fn into_voucher(self, id: u64) -> Voucher {
        Voucher {
            id,
            funder: self.0,
            beneficiary_ref: self.1,
            provider: self.2,
            service_code: self.3,
            amount: self.4,
            status: self.5,
            created_at: self.6,
            expires_at: self.7,
            claimed_at: self.8,
            attested_at: self.9,
            dispute_deadline: self.10,
            attester: self.11,
            updated_ledger: self.12,
            disputed_at: 0,
            response_code: 0,
            outcome_code: 0,
            co_funder: None,
            co_funder_share: 0,
        }
    }
}

impl StoredVoucherV3 {
    pub(crate) fn into_voucher(self, id: u64) -> Voucher {
        Voucher {
            id,
            funder: self.0,
            beneficiary_ref: self.1,
            provider: self.2,
            service_code: self.3,
            amount: self.4,
            status: self.5,
            created_at: self.6,
            expires_at: self.7,
            claimed_at: self.8,
            attested_at: self.9,
            dispute_deadline: self.10,
            attester: self.11,
            updated_ledger: self.12,
            disputed_at: self.13,
            response_code: 0,
            outcome_code: 0,
            co_funder: None,
            co_funder_share: 0,
        }
    }
}

impl StoredVoucherV4 {
    pub(crate) fn into_voucher(self, id: u64) -> Voucher {
        Voucher {
            id,
            funder: self.0,
            beneficiary_ref: self.1,
            provider: self.2,
            service_code: self.3,
            amount: self.4,
            status: self.5,
            created_at: self.6,
            expires_at: self.7,
            claimed_at: self.8,
            attested_at: self.9,
            dispute_deadline: self.10,
            attester: self.11,
            updated_ledger: self.12,
            disputed_at: self.13,
            response_code: self.14,
            outcome_code: 0,
            co_funder: None,
            co_funder_share: 0,
        }
    }
}

pub(crate) fn extend_instance(env: &Env) {
    common::extend_instance(env);
}

pub(crate) fn has_config(env: &Env) -> bool {
    env.storage().instance().has(&DataKey::Config)
}

pub(crate) fn read_config(env: &Env) -> Result<Config, VoucherError> {
    env.storage()
        .instance()
        .get(&DataKey::Config)
        .ok_or(VoucherError::NotInitialized)
}

pub(crate) fn write_config(env: &Env, config: &Config) {
    env.storage().instance().set(&DataKey::Config, config);
}

pub(crate) fn read_pending_max_amount(env: &Env) -> Option<(i128, u64)> {
    env.storage().instance().get(&DataKey::PendingMaxAmount)
}

pub(crate) fn write_pending_max_amount(env: &Env, pending: Option<(i128, u64)>) {
    match pending {
        Some(value) => env
            .storage()
            .instance()
            .set(&DataKey::PendingMaxAmount, &value),
        None => env.storage().instance().remove(&DataKey::PendingMaxAmount),
    }
}

/// Returns the next voucher id and advances the counter.
pub(crate) fn bump_next_id(env: &Env) -> u64 {
    let id: u64 = env.storage().instance().get(&DataKey::NextId).unwrap_or(1);
    env.storage().instance().set(&DataKey::NextId, &(id + 1));
    id
}

pub(crate) fn peek_next_id(env: &Env) -> u64 {
    env.storage().instance().get(&DataKey::NextId).unwrap_or(1)
}

/// Reads a voucher without changing its TTL.
///
/// Views that may touch many vouchers use this: a read-only `statuses` call
/// must not charge rent or bump entries it only looks at. `read_voucher`
/// wraps it for the normal single-voucher path.
pub(crate) fn read_voucher_without_extend(env: &Env, id: u64) -> Result<Voucher, VoucherError> {
    let key = DataKey::Voucher(id);
    let raw: Val = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(VoucherError::VoucherNotFound)?;

    // Check the encoded length before converting: unpacking a shorter vec
    // into a longer tuple traps inside the host rather than returning a
    // conversion error, and vouchers from older deployments must still decode.
    let fields = Vec::<Val>::try_from_val(env, &raw).map_err(|_| VoucherError::VoucherNotFound)?;
    if fields.len() as usize == 18 {
        return StoredVoucher::try_from_val(env, &raw)
            .map(|stored| stored.into_voucher(id))
            .map_err(|_| VoucherError::VoucherNotFound);
    }
    if fields.len() as usize == 16 {
        return StoredVoucherV5::try_from_val(env, &raw)
            .map(|old| old.into_voucher(id))
            .map_err(|_| VoucherError::VoucherNotFound);
    }
    if fields.len() as usize == 15 {
        return StoredVoucherV4::try_from_val(env, &raw)
            .map(|old| old.into_voucher(id))
            .map_err(|_| VoucherError::VoucherNotFound);
    }
    if fields.len() as usize == 14 {
        return StoredVoucherV3::try_from_val(env, &raw)
            .map(|old| old.into_voucher(id))
            .map_err(|_| VoucherError::VoucherNotFound);
    }
    if fields.len() as usize == 13 {
        return StoredVoucherV2::try_from_val(env, &raw)
            .map(|old| old.into_voucher(id))
            .map_err(|_| VoucherError::VoucherNotFound);
    }
    if fields.len() as usize == 12 {
        return StoredVoucherV1::try_from_val(env, &raw)
            .map(|old| old.into_voucher(id))
            .map_err(|_| VoucherError::VoucherNotFound);
    }
    Err(VoucherError::VoucherNotFound)
}

pub(crate) fn read_voucher(env: &Env, id: u64) -> Result<Voucher, VoucherError> {
    let voucher = read_voucher_without_extend(env, id)?;
    common::extend_persistent(env, &DataKey::Voucher(id));
    Ok(voucher)
}

/// Writes a voucher and keeps the contract instance alive with it.
///
/// Every state transition goes through here, so a contract that is only
/// ever claimed, attested and settled (never funded) for a month still has
/// its config and id counter extended. The write also stamps the current
/// ledger sequence onto the voucher, which is why callers pass it mutably.
pub(crate) fn write_voucher(env: &Env, voucher: &mut Voucher) {
    voucher.updated_ledger = env.ledger().sequence();
    let key = DataKey::Voucher(voucher.id);
    env.storage()
        .persistent()
        .set(&key, &StoredVoucher::from_voucher(voucher));
    common::extend_persistent(env, &key);
    extend_instance(env);
}

/// Total amount currently held in escrow; 0 if nothing has ever been funded.
pub(crate) fn read_open_escrow(env: &Env) -> i128 {
    env.storage()
        .instance()
        .get(&DataKey::OpenEscrow)
        .unwrap_or(0)
}

fn write_open_escrow(env: &Env, total: i128) {
    env.storage().instance().set(&DataKey::OpenEscrow, &total);
    extend_instance(env);
}

/// Adds newly escrowed funds to the running total.
pub(crate) fn increase_open_escrow(env: &Env, amount: i128) -> Result<(), VoucherError> {
    let total = read_open_escrow(env)
        .checked_add(amount)
        .ok_or(VoucherError::MathOverflow)?;
    write_open_escrow(env, total);
    Ok(())
}

/// Removes funds that have left escrow, either to the provider or the funder.
pub(crate) fn decrease_open_escrow(env: &Env, amount: i128) -> Result<(), VoucherError> {
    let total = read_open_escrow(env)
        .checked_sub(amount)
        .ok_or(VoucherError::MathOverflow)?;
    write_open_escrow(env, total);
    Ok(())
}

pub(crate) fn read_attestation_cap(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&DataKey::AttestationCap)
        .unwrap_or(DEFAULT_MAX_ATTESTATIONS_PER_DAY)
}

pub(crate) fn write_attestation_cap(env: &Env, cap: u32) {
    env.storage().instance().set(&DataKey::AttestationCap, &cap);
}

/// Attestations `attester` has made on UTC `day`; 0 if none.
pub(crate) fn read_attestations(env: &Env, attester: &Address, day: u64) -> u32 {
    env.storage()
        .temporary()
        .get(&DataKey::Attestations(attester.clone(), day))
        .unwrap_or(0)
}

pub(crate) fn write_attestations(env: &Env, attester: &Address, day: u64, count: u32) {
    let key = DataKey::Attestations(attester.clone(), day);
    env.storage().temporary().set(&key, &count);
    env.storage()
        .temporary()
        .extend_ttl(&key, common::ATTESTATIONS_TTL, common::ATTESTATIONS_TTL);
}

/// A voucher's options; all off when it was funded without any.
///
/// The entry lives and dies with the voucher, so it is extended whenever it
/// is read, exactly like the voucher itself.
pub(crate) fn read_options(env: &Env, id: u64) -> VoucherOptions {
    let key = DataKey::Options(id);
    match env.storage().persistent().get(&key) {
        Some(options) => {
            common::extend_persistent(env, &key);
            options
        }
        None => VoucherOptions::default(),
    }
}

/// Stores a voucher's options — only when one is set, so the common voucher
/// gets no second entry.
pub(crate) fn write_options(env: &Env, id: u64, options: &VoucherOptions) {
    if *options == VoucherOptions::default() {
        return;
    }
    let key = DataKey::Options(id);
    env.storage().persistent().set(&key, options);
    common::extend_persistent(env, &key);
}

pub(crate) fn read_dispute_window_bounds(env: &Env) -> (u64, u64) {
    env.storage()
        .instance()
        .get(&DataKey::DisputeWindowBounds)
        .unwrap_or(DEFAULT_DISPUTE_WINDOW_BOUNDS)
}

pub(crate) fn write_dispute_window_bounds(env: &Env, bounds: (u64, u64)) {
    env.storage()
        .instance()
        .set(&DataKey::DisputeWindowBounds, &bounds);
}

/// What `provider` currently holds in escrow; empty if nothing.
pub(crate) fn read_exposure(env: &Env, provider: &Address) -> Exposure {
    let key = DataKey::Exposure(provider.clone());
    match env.storage().persistent().get(&key) {
        Some(exposure) => {
            common::extend_persistent(env, &key);
            exposure
        }
        None => Exposure::default(),
    }
}

pub(crate) fn write_exposure(env: &Env, provider: &Address, exposure: &Exposure) {
    let key = DataKey::Exposure(provider.clone());
    env.storage().persistent().set(&key, exposure);
    common::extend_persistent(env, &key);
}

/// The per-clinic escrow cap; 0 (unlimited) when never set.
pub(crate) fn read_escrow_cap(env: &Env) -> i128 {
    env.storage()
        .instance()
        .get(&DataKey::EscrowCap)
        .unwrap_or(0)
}

pub(crate) fn write_escrow_cap(env: &Env, cap: i128) {
    env.storage().instance().set(&DataKey::EscrowCap, &cap);
}

/// Dispute bond in basis points of the voucher amount; 0 when never set.
pub(crate) fn read_dispute_bond_bps(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&DataKey::DisputeBondBps)
        .unwrap_or(0)
}

pub(crate) fn write_dispute_bond_bps(env: &Env, bps: u32) {
    env.storage().instance().set(&DataKey::DisputeBondBps, &bps);
}

/// The bond held for a voucher's open dispute; 0 when none is.
pub(crate) fn read_dispute_bond(env: &Env, id: u64) -> i128 {
    env.storage()
        .persistent()
        .get(&DataKey::DisputeBond(id))
        .unwrap_or(0)
}

pub(crate) fn write_dispute_bond(env: &Env, id: u64, amount: i128) {
    let key = DataKey::DisputeBond(id);
    env.storage().persistent().set(&key, &amount);
    common::extend_persistent(env, &key);
}

pub(crate) fn remove_dispute_bond(env: &Env, id: u64) {
    env.storage().persistent().remove(&DataKey::DisputeBond(id));
}

/// Gross amount already released by partial redemptions of a voucher.
pub(crate) fn read_redeemed(env: &Env, id: u64) -> i128 {
    env.storage()
        .persistent()
        .get(&DataKey::Redeemed(id))
        .unwrap_or(0)
}

pub(crate) fn write_redeemed(env: &Env, id: u64, amount: i128) {
    let key = DataKey::Redeemed(id);
    env.storage().persistent().set(&key, &amount);
    common::extend_persistent(env, &key);
}

/// The value above which a voucher must carry a presence commitment; 0 when
/// there is no protocol-level requirement.
pub(crate) fn read_presence_threshold(env: &Env) -> i128 {
    env.storage()
        .instance()
        .get(&DataKey::PresenceThreshold)
        .unwrap_or(0)
}

pub(crate) fn write_presence_threshold(env: &Env, threshold: i128) {
    env.storage()
        .instance()
        .set(&DataKey::PresenceThreshold, &threshold);
}

#[cfg(test)]
mod storage_coverage {
    use super::*;

    #[test]
    fn write_options_with_default_options_returns_early() {
        let env = Env::default();
        let contract_id = env.register(crate::VoucherEscrow, ());
        env.as_contract(&contract_id, || {
            let id = 1u64;
            let options = VoucherOptions::default();
            write_options(&env, id, &options);
            assert_eq!(read_options(&env, id), VoucherOptions::default());
        });
    }
}
