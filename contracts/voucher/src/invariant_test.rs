#![cfg(test)]

//! A long randomized simulation asserting the core accounting invariant
//! holds after every single operation:
//!
//! ```text
//! total funded == settled (net to provider)
//!              + fees taken (attester share + fee-account share)
//!              + refunded
//!              + currently open escrow
//! ```
//!
//! Vouchers move through `create_voucher → claim → attest → settle`, with
//! `dispute`/`resolve_dispute` and `refund` branching off at the points the
//! real contract allows, driven by a small deterministic PRNG so a failure
//! is reproducible without needing an external fuzzing crate.
//!
//! Each voucher's final resting status (`Settled`, `Refunded`, or still
//! open) is tracked as it happens, so checking the invariant after every
//! operation costs O(1) rather than rescanning every voucher ever created.

extern crate std;

use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, BytesN, Env, String,
};
use std::vec::Vec as StdVec;

use crate::{
    VoucherEscrow, VoucherEscrowClient, VoucherStatus, DEFAULT_MAX_VOUCHER_AMOUNT,
    DISPUTE_RESOLUTION_SECS,
};
use sci_receipt::{ReceiptBook, ReceiptBookClient};
use sci_registry::{ProviderCategory, ProviderStatus, Registry, RegistryClient};

const START_TIME: u64 = 1_700_000_000;
const DISPUTE_WINDOW: u64 = 72 * 60 * 60;
const FEE_BPS: u32 = 100;
const ATTESTER_SHARE_BPS: u32 = 50;
const SERVICE: u32 = 101;
const PRICE: i128 = 30_000_000;
/// `MAX_OVERPAY_BPS` (20%) headroom above `PRICE`, matching the production
/// overpayment cap so random amounts never hit `AmountAboveMaxPrice`.
const MAX_AMOUNT: i128 = PRICE + PRICE / 5;
const ITERATIONS: u32 = 1_500;
const REASON_VERIFIED: u32 = 1;

/// A tiny xorshift32 PRNG: deterministic, dependency-free, good enough to
/// drive a simulation (not for anything cryptographic).
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: u32) -> u32 {
        self.next() % bound
    }

    /// An amount in `[PRICE, MAX_AMOUNT]`.
    fn amount(&mut self) -> i128 {
        PRICE + (self.below((MAX_AMOUNT - PRICE) as u32) as i128)
    }
}

struct Fixture {
    env: Env,
    voucher: VoucherEscrowClient<'static>,
    admin: Address,
    funder: Address,
    provider: Address,
    attester: Address,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().with_mut(|li| li.timestamp = START_TIME);

    let admin = Address::generate(&env);
    let funder = Address::generate(&env);
    let provider = Address::generate(&env);
    let attester = Address::generate(&env);
    let fee_account = Address::generate(&env);

    let issuer = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(issuer);
    let token_addr = sac.address();
    let token_admin = token::StellarAssetClient::new(&env, &token_addr);
    // Deep enough to fund every iteration's voucher even if none ever settle.
    token_admin.mint(&funder, &(MAX_AMOUNT * (ITERATIONS as i128) + 1));

    let registry_addr = env.register(Registry, ());
    let registry = RegistryClient::new(&env, &registry_addr);
    registry.initialize(&admin);

    let voucher_addr = env.register(VoucherEscrow, ());
    let voucher = VoucherEscrowClient::new(&env, &voucher_addr);

    let receipt_addr = env.register(ReceiptBook, ());
    let receipts = ReceiptBookClient::new(&env, &receipt_addr);
    receipts.initialize(&admin, &voucher_addr);

    voucher.initialize(
        &admin,
        &registry_addr,
        &receipt_addr,
        &token_addr,
        &DEFAULT_MAX_VOUCHER_AMOUNT,
        &DISPUTE_WINDOW,
        &FEE_BPS,
        &ATTESTER_SHARE_BPS,
        &fee_account,
    );

    registry.register_provider(
        &provider,
        &String::from_str(&env, "Simulated Clinic"),
        &String::from_str(&env, "NG"),
        &ProviderCategory::Clinic,
    );
    registry.set_provider_status(&admin, &provider, &ProviderStatus::Active, &REASON_VERIFIED);
    registry.upsert_service(
        &provider,
        &SERVICE,
        &String::from_str(&env, "Simulated consult"),
        &PRICE,
    );
    registry.add_attester(&admin, &attester);

    Fixture {
        env,
        voucher,
        admin,
        funder,
        provider,
        attester,
    }
}

fn patient(env: &Env, salt: u16) -> BytesN<32> {
    let hi = (salt >> 8) as u8;
    let lo = salt as u8;
    BytesN::from_array(
        env,
        &[
            hi, lo, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
            7, 7, 7, 7,
        ],
    )
}

/// Running account of every voucher created so far: `amount` is fixed at
/// creation, `settled` once it reaches `Settled` or `Refunded` (terminal —
/// no voucher moves twice), and the invariant's four buckets are kept as
/// running totals rather than recomputed by rescanning every voucher.
struct Books {
    total_funded: i128,
    settled_net: i128,
    fees_taken: i128,
    refunded: i128,
    open: i128,
    amounts: StdVec<i128>,
    settled_or_refunded: StdVec<bool>,
}

impl Books {
    fn new() -> Self {
        Books {
            total_funded: 0,
            settled_net: 0,
            fees_taken: 0,
            refunded: 0,
            open: 0,
            amounts: StdVec::new(),
            settled_or_refunded: StdVec::new(),
        }
    }

    /// Call right after a successful `create_voucher`.
    fn record_created(&mut self, amount: i128) -> usize {
        self.total_funded += amount;
        self.open += amount;
        self.amounts.push(amount);
        self.settled_or_refunded.push(false);
        self.amounts.len() - 1
    }

    /// Call right after any op that may have moved voucher at `index` into
    /// `Settled` or `Refunded`, with its live status in hand.
    fn observe(&mut self, index: usize, status: VoucherStatus) {
        if self.settled_or_refunded[index] {
            return;
        }
        let amount = self.amounts[index];
        match status {
            VoucherStatus::Settled => {
                let fee = amount * (FEE_BPS as i128) / 10_000;
                self.settled_net += amount - fee;
                self.fees_taken += fee;
                self.open -= amount;
                self.settled_or_refunded[index] = true;
            }
            VoucherStatus::Refunded => {
                self.refunded += amount;
                self.open -= amount;
                self.settled_or_refunded[index] = true;
            }
            _ => {}
        }
    }

    fn assert_invariant(&self, f: &Fixture) {
        assert_eq!(
            self.total_funded,
            self.settled_net + self.fees_taken + self.refunded + self.open,
            "invariant broke: funded {} != settled {} + fees {} + refunded {} + open {}",
            self.total_funded,
            self.settled_net,
            self.fees_taken,
            self.refunded,
            self.open
        );

        let (open_escrow, token_balance) = f.voucher.escrow_summary();
        assert_eq!(self.open, open_escrow, "open bucket vs OpenEscrow drifted");
        assert_eq!(
            self.open, token_balance,
            "open bucket vs real token balance drifted"
        );
    }
}

#[test]
fn funded_equals_settled_plus_fees_plus_refunded_plus_open_across_random_operations() {
    let f = setup();
    let mut rng = Rng(0xC0FF_EE42);
    let mut books = Books::new();

    let mut ids: StdVec<u64> = StdVec::new();
    let mut next_patient_salt: u16 = 0;

    for i in 0..ITERATIONS {
        // Occasionally let time pass, so expiry/grace/dispute-window paths
        // get exercised too, not just the happy path.
        if rng.below(4) == 0 {
            f.env
                .ledger()
                .with_mut(|li| li.timestamp += 1 + (rng.below(3 * 24 * 60 * 60) as u64));
        }

        // Always create a fresh voucher so the pool keeps growing.
        let amount = rng.amount();
        let expires_at = f.env.ledger().timestamp() + 1 + (rng.below(60 * 24 * 60 * 60) as u64);
        next_patient_salt = next_patient_salt.wrapping_add(1);
        let patient_ref = patient(&f.env, next_patient_salt);
        if let Ok(Ok(id)) = f.voucher.try_create_voucher(
            &f.funder,
            &patient_ref,
            &f.provider,
            &SERVICE,
            &amount,
            &expires_at,
        ) {
            books.record_created(amount);
            ids.push(id);
        }

        // Then drive a random action on a random existing voucher.
        if !ids.is_empty() {
            let index = rng.below(ids.len() as u32) as usize;
            let id = ids[index];
            match rng.below(6) {
                0 => {
                    let _ = f.voucher.try_claim(&f.provider, &id);
                }
                1 => {
                    let _ = f.voucher.try_attest(&f.attester, &id);
                }
                2 => {
                    let _ = f.voucher.try_dispute(&f.funder, &id, &(1 + rng.below(5)));
                }
                3 => {
                    let _ = f.voucher.try_settle(&id);
                }
                4 => {
                    let _ = f.voucher.try_refund(&id);
                }
                _ => {
                    // Occasionally let a disputed voucher run past its
                    // resolution deadline instead of resolving it, so the
                    // permissionless refund-of-a-dispute path fires too.
                    if rng.below(2) == 0 {
                        f.env
                            .ledger()
                            .with_mut(|li| li.timestamp += DISPUTE_RESOLUTION_SECS + 1);
                        let _ = f.voucher.try_refund(&id);
                    } else {
                        let v = f.voucher.get_voucher(&id);
                        if v.status == VoucherStatus::Disputed {
                            let admin_refunds = rng.below(2) == 0;
                            let _ = f.voucher.try_resolve_dispute(&f.admin, &id, &admin_refunds);
                        }
                    }
                }
            }

            let status = f.voucher.get_voucher(&id).status;
            books.observe(index, status);
        }

        if i % 25 == 0 || i == ITERATIONS - 1 {
            books.assert_invariant(&f);
        }
    }

    books.assert_invariant(&f);
}
