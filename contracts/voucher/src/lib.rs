#![no_std]
// A panic aborts the whole invocation with an opaque host error. Contract
// code must return a typed error instead, so both are denied outside tests.
// Tests keep them for brevity: they are fail-fast assertions, not contract
// behaviour.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! # SCI Healthcare — Care Vouchers
//!
//! Escrow for a single, purpose-bound commitment to pay one verified
//! provider for one service.
//!
//! ## Why purpose-bound
//!
//! This contract deliberately has no concept of a balance. Money enters
//! only as a voucher naming a specific provider, a specific service and an
//! expiry, and it can leave only to that provider (on attested delivery) or
//! back to the funder (on expiry or upheld dispute). There is no general
//! stored value and no float, which is what keeps the protocol on the
//! prepaid-voucher side of the line rather than the e-money side of it.
//!
//! ## Why non-custodial
//!
//! Funds move directly from the funder's own account under the funder's own
//! signature. No operator ever holds user balances.
//!
//! ## What is deliberately not here
//!
//! No protected health information. `service_code` is a coarse category and
//! `beneficiary_ref` is an opaque salted hash. No diagnosis, result or name
//! touches the ledger.
//!
//! ## Trust model — stated plainly
//!
//! This is trust-*minimised*, not trustless. Attestation that care actually
//! happened is an off-chain fact. The protocol narrows the room to cheat
//! with a separate attester role, a funder dispute window, and admin
//! resolution — it does not eliminate it.

mod events;
mod interfaces;
mod storage;
mod types;

#[cfg(test)]
mod economics_test;
#[cfg(test)]
mod invariant_test;
#[cfg(test)]
mod test;

use sci_common as common;
use soroban_sdk::{contract, contractimpl, token, Address, Bytes, BytesN, Env, String, Vec};

#[allow(unused_imports)]
pub use events::{
    AdminChanged, AdminProposed, DisputeResolved, Initialized, VoucherAttested, VoucherClaimed,
    VoucherCreated, VoucherDisputed, VoucherRedeemed, VoucherRefunded, VoucherSettled,
    AdminChanged, AdminProposed, AttestationCapChanged, ClaimReleased, CoFunderRefunded,
    DisputeBondChanged, DisputeBondPosted, DisputeBondReleased, DisputeResolved, DisputeResponded,
    DisputeWindowBoundsChanged, EscrowCapChanged, Initialized, PresenceThresholdChanged,
    VoucherAmountReduced, VoucherAttested, VoucherClaimed, VoucherCoFunded, VoucherCreated,
    VoucherDeclined, VoucherDisputed, VoucherReassigned, VoucherRedirected, VoucherRefunded,
    VoucherSettled,
};
pub use interfaces::{ReceiptClient, RegistryClient};
pub use types::{
    is_valid_outcome_code, Config, DataKey, Exposure, Voucher, VoucherError, VoucherOptions,
    VoucherStatus, OUTCOME_NO_SHOW, OUTCOME_REFERRED, OUTCOME_TREATED, OUTCOME_UNSPECIFIED,
};

use storage::{
    bump_next_id, decrease_open_escrow, extend_instance, has_config, increase_open_escrow,
    peek_next_id, read_attestation_cap, read_attestations, read_config, read_dispute_bond,
    read_dispute_bond_bps, read_dispute_window_bounds, read_escrow_cap, read_exposure,
    read_open_escrow, read_options, read_pending_max_amount, read_presence_threshold, read_voucher,
    read_voucher_without_extend, remove_dispute_bond, write_attestation_cap, write_attestations,
    write_config, write_dispute_bond, write_dispute_bond_bps, write_dispute_window_bounds,
    write_escrow_cap, write_exposure, write_options, write_pending_max_amount,
    write_presence_threshold, write_voucher,
};

const BPS_DENOMINATOR: i128 = 10_000;
/// Ceiling on the protocol fee, enforced at initialization. 10%.
const MAX_FEE_BPS: u32 = 1_000;
/// Maximum funding overpayment above the listed service price. 20%.
pub const MAX_OVERPAY_BPS: u32 = 2_000;
/// How long past expiry a claimed-but-never-attested voucher stays locked
/// before the funder can take the money back. Seven days.
///
/// Without this, a provider that claims a voucher and never gets an
/// attestation would hold the funder's money in escrow indefinitely unless
/// the funder noticed and disputed. The grace period gives an attester
/// that is merely slow time to confirm care that happened near expiry.
pub const CLAIM_GRACE_SECS: u64 = 7 * 24 * 60 * 60;
/// Ceiling on the dispute bond. 10% of the voucher: enough to deter a
/// frivolous dispute, never enough to price a funder out of a real one.
pub const MAX_DISPUTE_BOND_BPS: u32 = 1_000;
/// How long an admin has to resolve a dispute before anyone may refund it
/// to the funder. Thirty days.
pub const DISPUTE_RESOLUTION_SECS: u64 = 30 * 24 * 60 * 60;
/// Attestations one attester may make per UTC day until the admin sets
/// another cap with `set_attestation_cap`.
///
/// Limits the blast radius of a stolen attester key: it can confirm at most
/// this many vouchers before the day ends, buying the admin time to remove
/// it from the registry.
pub const DEFAULT_MAX_ATTESTATIONS_PER_DAY: u32 = 100;
/// Maximum amount for one voucher in the default testnet deployment: 100 USDC
/// at seven decimals.
pub const DEFAULT_MAX_VOUCHER_AMOUNT: i128 = 1_000_000_000;
/// Minimum notice before a scheduled maximum voucher amount can be activated.
pub const MAX_AMOUNT_CHANGE_DELAY_SECS: u64 = 24 * 60 * 60;
/// Seconds in a UTC day: buckets the per-attester attestation counter.
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
/// Shortest and longest per-voucher dispute window a funder may choose, until
/// the admin sets others with `set_dispute_window_bounds`: one day to thirty.
///
/// The floor keeps a funder from choosing a window too short to notice a bad
/// attestation in; the ceiling keeps a clinic from waiting indefinitely to be
/// paid for care it delivered.
pub const DEFAULT_DISPUTE_WINDOW_BOUNDS: (u64, u64) = (SECONDS_PER_DAY, 30 * SECONDS_PER_DAY);
/// Most voucher ids `statuses` reads in one call. A wallet refreshing a large
/// list pages through it, so one call cannot scan unbounded storage.
pub const MAX_STATUSES_PER_CALL: u32 = 50;

#[contract]
pub struct VoucherEscrow;

#[allow(clippy::too_many_arguments)]
#[contractimpl]
impl VoucherEscrow {
    /// Fixes protocol configuration. Callable exactly once.
    #[allow(clippy::too_many_arguments)]
    pub fn initialize(
        env: Env,
        admin: Address,
        registry: Address,
        receipt_book: Address,
        token: Address,
        max_amount: i128,
        dispute_window: u64,
        fee_bps: u32,
        attester_share_bps: u32,
        fee_account: Address,
    ) -> Result<(), VoucherError> {
        if has_config(&env) {
            return Err(VoucherError::AlreadyInitialized);
        }
        if max_amount <= 0 {
            return Err(VoucherError::InvalidMaxAmount);
        }
        if fee_bps > MAX_FEE_BPS {
            return Err(VoucherError::InvalidFee);
        }
        // The attester's share is carved out of the protocol fee, so it can
        // never be larger than the fee itself.
        if attester_share_bps > fee_bps {
            return Err(VoucherError::InvalidAttesterShare);
        }

        write_config(
            &env,
            &Config {
                admin: admin.clone(),
                registry,
                receipt_book,
                token,
                max_amount,
                dispute_window,
                fee_bps,
                attester_share_bps,
                fee_account,
            },
        );
        extend_instance(&env);
        Initialized { admin }.publish(&env);
        Ok(())
    }

    /// Escrows `amount` against one service at one active provider.
    ///
    /// The funder need not be the patient. A relative sending from abroad
    /// funds a voucher exactly the same way, which is the point: this is a
    /// remittance that can only be spent on the care it was sent for.
    ///
    /// The registry price is read when this call executes. A client that
    /// showed a price before signing should use `create_voucher_at_price`
    /// instead, so a price change in between cannot silently apply.
    pub fn create_voucher(
        env: Env,
        funder: Address,
        beneficiary_ref: BytesN<32>,
        provider: Address,
        service_code: u32,
        amount: i128,
        expires_at: u64,
    ) -> Result<u64, VoucherError> {
        Self::fund(
            &env,
            funder,
            beneficiary_ref,
            provider,
            service_code,
            amount,
            expires_at,
            VoucherOptions::default(),
            None,
        )
    }

    /// Escrows `amount` only if the registry still lists `expected_price`.
    ///
    /// Use this when a price was shown to the funder before they signed: if
    /// the clinic changed the price between the quote and this call, the call
    /// fails with `PriceChanged` and nothing is escrowed. `create_voucher`
    /// keeps reading the current price for callers that do not care.
    #[allow(clippy::too_many_arguments)]
    pub fn create_voucher_at_price(
        env: Env,
        funder: Address,
        beneficiary_ref: BytesN<32>,
        provider: Address,
        service_code: u32,
        amount: i128,
        expires_at: u64,
        expected_price: i128,
    ) -> Result<u64, VoucherError> {
        Self::fund(
            &env,
            funder,
            beneficiary_ref,
            provider,
            service_code,
            amount,
            expires_at,
            VoucherOptions::default(),
            Some(expected_price),
        )
    }

    /// `create_voucher` with optional terms chosen by the funder:
    ///
    /// - `presence_commitment`: SHA-256 of a secret the funder gives the
    ///   patient. The clinic must then claim with `claim_with_proof`,
    ///   revealing the secret, so a claim shows the clinic had the patient
    ///   rather than only saying so.
    /// - `dispute_window`: a dispute window for this voucher, within the
    ///   bounds (`InvalidDisputeWindow` otherwise). A funder of expensive care
    ///   can take longer to object; a small voucher can settle sooner.
    ///
    /// A voucher whose amount is above `get_presence_threshold()` must set
    /// `presence_commitment` (`PresenceCommitmentRequired` otherwise). With
    /// the threshold at 0, the protocol imposes no requirement.
    ///
    /// With both options unset and no threshold, this is exactly
    /// `create_voucher`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_voucher_with_options(
        env: Env,
        funder: Address,
        beneficiary_ref: BytesN<32>,
        provider: Address,
        service_code: u32,
        amount: i128,
        expires_at: u64,
        options: VoucherOptions,
    ) -> Result<u64, VoucherError> {
        Self::fund(
            &env,
            funder,
            beneficiary_ref,
            provider,
            service_code,
            amount,
            expires_at,
            options,
            None,
        )
    }

    /// Lets a second funder top up an unclaimed voucher, recording the
    /// contribution as a distinct share. Only one co-funder is supported per
    /// voucher; a second call fails with `CoFunderAlreadySet`.
    ///
    /// Raises the voucher's `amount` by `contribution`, subject to the same
    /// per-voucher ceiling (`AmountAboveMaxPrice`, `AmountExceedsMax`) and
    /// per-clinic escrow cap (`EscrowCapReached`) a single funder would hit
    /// funding that much outright, since the clinic is paid the combined
    /// total at settlement either way.
    ///
    /// On refund the co-funder gets `contribution` back and the original
    /// funder the rest; on settlement the clinic is paid against the full,
    /// combined amount as always.
    pub fn add_co_funder(
        env: Env,
        co_funder: Address,
        voucher_id: u64,
        contribution: i128,
    ) -> Result<(), VoucherError> {
        co_funder.require_auth();

        if contribution <= 0 {
            return Err(VoucherError::InvalidCoFunderAmount);
        }

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.status != VoucherStatus::Funded {
            return Err(VoucherError::InvalidStatus);
        }
        if voucher.co_funder.is_some() {
            return Err(VoucherError::CoFunderAlreadySet);
        }
        if co_funder == voucher.funder || co_funder == voucher.provider {
            return Err(VoucherError::InvalidCoFunder);
        }

        let config = read_config(&env)?;
        let new_amount = voucher
            .amount
            .checked_add(contribution)
            .ok_or(VoucherError::MathOverflow)?;
        if new_amount > config.max_amount {
            return Err(VoucherError::AmountExceedsMax);
        }

        let registry = RegistryClient::new(&env, &config.registry);
        let price = registry.get_service_price(&voucher.provider, &voucher.service_code);
        if price > 0 {
            let max_amount = price
                .checked_mul(i128::from(MAX_OVERPAY_BPS))
                .and_then(|overpayment| price.checked_add(overpayment / BPS_DENOMINATOR))
                .ok_or(VoucherError::MathOverflow)?;
            if new_amount > max_amount {
                return Err(VoucherError::AmountAboveMaxPrice);
            }
        }

        let exposure = read_exposure(&env, &voucher.provider);
        let escrowed = exposure
            .value
            .checked_add(contribution)
            .ok_or(VoucherError::MathOverflow)?;
        let escrow_cap = read_escrow_cap(&env);
        if escrow_cap > 0 && escrowed > escrow_cap {
            return Err(VoucherError::EscrowCapReached);
        }

        let token_client = token::Client::new(&env, &config.token);
        Self::receive(&env, &token_client, &co_funder, contribution)?;
        increase_open_escrow(&env, contribution)?;
        write_exposure(
            &env,
            &voucher.provider,
            &Exposure {
                vouchers: exposure.vouchers,
                value: escrowed,
            },
        );

        voucher.amount = new_amount;
        voucher.co_funder = Some(co_funder.clone());
        voucher.co_funder_share = contribution;
        write_voucher(&env, &mut voucher);

        VoucherCoFunded {
            co_funder,
            voucher_id,
            amount: contribution,
            total_amount: new_amount,
        }
        .publish(&env);
        Ok(())
    }

    /// Redirects a funded voucher to another active clinic offering the same
    /// service for no more than the escrowed amount.
    pub fn redirect(
        env: Env,
        funder: Address,
        voucher_id: u64,
        new_provider: Address,
    ) -> Result<(), VoucherError> {
        funder.require_auth();

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.funder != funder {
            return Err(VoucherError::NotAuthorized);
        }
        if voucher.status != VoucherStatus::Funded {
            return Err(VoucherError::InvalidStatus);
        }

        let config = read_config(&env)?;
        let registry = RegistryClient::new(&env, &config.registry);
        if !registry.is_active_provider(&new_provider) {
            return Err(VoucherError::ProviderNotActive);
        }

        let price = registry.get_service_price(&new_provider, &voucher.service_code);
        if price == 0 {
            return Err(VoucherError::ServiceNotOffered);
        }
        if voucher.amount < price {
            return Err(VoucherError::AmountBelowPrice);
        }
        if !registry.is_service_available(&new_provider, &voucher.service_code) {
            return Err(VoucherError::ServiceUnavailable);
        }

        let previous_provider = voucher.provider.clone();
        voucher.provider = new_provider.clone();
        write_voucher(&env, &mut voucher);

        VoucherRedirected {
            funder,
            voucher_id,
            previous_provider,
            new_provider,
            service_code: voucher.service_code,
        }
        .publish(&env);
        Ok(())
    }

    /// Corrects the beneficiary reference on a voucher that is still `Funded`.
    ///
    /// A funder who entered the wrong patient reference can fix it without
    /// waiting for expiry or cancelling and re-funding. Only the reference
    /// changes: provider, service, amount, expiry and escrow stay as they
    /// are. The reference is opaque, so the event carries the old and new
    /// values and nothing about the patient. Once the clinic has claimed the
    /// voucher the reference is what the care is recorded against, so the
    /// change is closed.
    ///
    /// Errors:
    ///
    /// - `NotAuthorized` — the caller is not the voucher's funder.
    /// - `InvalidStatus` — the voucher is no longer `Funded`.
    pub fn reassign(
        env: Env,
        funder: Address,
        voucher_id: u64,
        new_ref: BytesN<32>,
    ) -> Result<(), VoucherError> {
        funder.require_auth();

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.funder != funder {
            return Err(VoucherError::NotAuthorized);
        }
        if voucher.status != VoucherStatus::Funded {
            return Err(VoucherError::InvalidStatus);
        }

        let old_ref = voucher.beneficiary_ref.clone();
        voucher.beneficiary_ref = new_ref.clone();
        write_voucher(&env, &mut voucher);

        VoucherReassigned {
            funder,
            voucher_id,
            old_ref,
            new_ref,
        }
        .publish(&env);
        Ok(())
    }

    /// Gives back an overpayment without giving up the voucher.
    ///
    /// Permissionless: anyone may trigger settlement of an eligible
    /// voucher, so a provider is never dependent on the funder or an
    /// operator to get paid.
    pub fn settle(env: Env, voucher_id: u64) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        let mut voucher = read_voucher(&env, voucher_id)?;

        if voucher.status != VoucherStatus::Attested {
            return Err(VoucherError::InvalidStatus);
        }
        if env.ledger().timestamp() < voucher.dispute_deadline {
            return Err(VoucherError::DisputeWindowOpen);
        }

        Self::pay_out(&env, &config, &mut voucher)?;
        Ok(())
    }

    /// Redeems part of an attested voucher, paying the clinic an instalment.
    ///
    /// The voucher must be `Attested` and its dispute window closed. `amount`
    /// is the gross part of the remaining balance to release now; it must be
    /// positive and no larger than what is left in escrow. The clinic receives
    /// `amount` minus the protocol fee, the fee account receives the fee, and
    /// a care receipt is minted for `amount`. The voucher's `amount` becomes
    /// the remaining balance; once it reaches zero the voucher is `Settled`.
    ///
    /// Permissionless: anyone may trigger a redemption, so a clinic is never
    /// dependent on the funder or an operator to be paid.
    pub fn redeem(env: Env, voucher_id: u64, amount: i128) -> Result<i128, VoucherError> {
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem`, for callers that prefer an explicit "partial" name.
    pub fn redeem_partial(env: Env, voucher_id: u64, amount: i128) -> Result<i128, VoucherError> {
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem`.
    pub fn partial_redeem(env: Env, voucher_id: u64, amount: i128) -> Result<i128, VoucherError> {
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem`.
    pub fn redeem_amount(env: Env, voucher_id: u64, amount: i128) -> Result<i128, VoucherError> {
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem` (American spelling).
    pub fn redeem_installment(
        env: Env,
        voucher_id: u64,
        amount: i128,
    ) -> Result<i128, VoucherError> {
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem` (British spelling).
    pub fn redeem_instalment(
        env: Env,
        voucher_id: u64,
        amount: i128,
    ) -> Result<i128, VoucherError> {
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Clinic-triggered redemption. Authenticates the provider and checks it
    /// is the voucher's clinic, then redeems `amount`.
    pub fn redeem_by(
        env: Env,
        provider: Address,
        voucher_id: u64,
        amount: i128,
    ) -> Result<i128, VoucherError> {
        provider.require_auth();
        let voucher = read_voucher(&env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem_by`.
    pub fn claim_partial(
        env: Env,
        provider: Address,
        voucher_id: u64,
        amount: i128,
    ) -> Result<i128, VoucherError> {
        provider.require_auth();
        let voucher = read_voucher(&env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem_by`.
    pub fn claim_installment(
        env: Env,
        provider: Address,
        voucher_id: u64,
        amount: i128,
    ) -> Result<i128, VoucherError> {
        provider.require_auth();
        let voucher = read_voucher(&env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem_by`.
    pub fn claim_instalment(
        env: Env,
        provider: Address,
        voucher_id: u64,
        amount: i128,
    ) -> Result<i128, VoucherError> {
        provider.require_auth();
        let voucher = read_voucher(&env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        Self::redeem_inner(&env, voucher_id, amount)
    }

    /// Alias for `redeem_by`.
    pub fn redeem_partial_by(
        env: Env,
        provider: Address,
        voucher_id: u64,
        amount: i128,
    ) -> Result<i128, VoucherError> {
        provider.require_auth();
        let voucher = read_voucher(&env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        Self::redeem_inner(&env, voucher_id, amount)
    }

    // ----- internal -----

    fn redeem_inner(env: &Env, voucher_id: u64, amount: i128) -> Result<i128, VoucherError> {
        if amount <= 0 {
            return Err(VoucherError::InvalidAmount);
        }
        let config = read_config(env)?;
        let mut voucher = read_voucher(env, voucher_id)?;

        if voucher.status != VoucherStatus::Attested {
            return Err(VoucherError::InvalidStatus);
        }
        if env.ledger().timestamp() < voucher.dispute_deadline {
            return Err(VoucherError::DisputeWindowOpen);
        }
        if amount > voucher.amount {
            return Err(VoucherError::InvalidAmount);
        }

        let fee = Self::fee_for(amount, config.fee_bps)?;
        let net = amount - fee;

        let token_client = token::Client::new(env, &config.token);
        let escrow = env.current_contract_address();

        token_client.transfer(&escrow, &voucher.provider, &net);
        if fee > 0 {
            token_client.transfer(&escrow, &config.fee_account, &fee);
        }

        voucher.amount -= amount;
        let remaining = voucher.amount;
        let fully = remaining == 0;
        if fully {
            voucher.status = VoucherStatus::Settled;
        }
        write_voucher(env, &voucher);

        ReceiptClient::new(env, &config.receipt_book).mint(
            &escrow,
            &voucher.id,
            &voucher.beneficiary_ref,
            &voucher.provider,
            &voucher.service_code,
            &amount,
        );

        VoucherRedeemed {
            provider: voucher.provider.clone(),
            voucher_id: voucher.id,
            amount,
            net,
            fee,
            remaining,
        }
        .publish(env);

        if fully {
            VoucherSettled {
                provider: voucher.provider.clone(),
                voucher_id: voucher.id,
                net,
                fee,
            }
            .publish(env);
        }

        Ok(remaining)
    }

    /// Returns escrow to the funder when care can no longer happen.
    /// A funder who paid more than the listed price can bring the
    /// escrowed amount down to the service price and keep the voucher.
    /// The difference goes straight back to the funder, and no fee is
    /// taken on money that never became care.
    ///
    /// The floor is the price the registry lists **at call time**, so a
    /// clinic that has raised its price cannot have a funded voucher
    /// reduced below that price, and a clinic that has lowered it frees
    /// the funder to reduce further. Only a `Funded` voucher can be
    /// reduced: once the clinic has claimed it, the escrowed amount is
    /// what the clinic is expecting to be paid.
    ///
    /// Errors:
    ///
    /// - `NotAuthorized` — the caller is not the voucher's funder.
    /// - `InvalidStatus` — the voucher is no longer `Funded`.
    /// - `InvalidAmount` — `new_amount` is not positive.
    /// - `AmountNotReduced` — `new_amount` is not below the escrowed amount.
    /// - `ServiceNotOffered` — the service is no longer listed, so there is
    ///   no price to reduce towards.
    /// - `AmountBelowPrice` — `new_amount` is below the current listed price.
    pub fn reduce_amount(
        env: Env,
        funder: Address,
        voucher_id: u64,
        new_amount: i128,
    ) -> Result<(), VoucherError> {
        funder.require_auth();

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.funder != funder {
            return Err(VoucherError::NotAuthorized);
        }
        if voucher.status != VoucherStatus::Funded {
            return Err(VoucherError::InvalidStatus);
        }
        if new_amount <= 0 {
            return Err(VoucherError::InvalidAmount);
        }
        if new_amount >= voucher.amount {
            return Err(VoucherError::AmountNotReduced);
        }

        let config = read_config(&env)?;
        // The price at call time is the floor: whatever is left in escrow
        // must still cover the service.
        let price = RegistryClient::new(&env, &config.registry)
            .get_service_price(&voucher.provider, &voucher.service_code);
        if price == 0 {
            // The service is no longer listed, so there is no price to
            // reduce towards. The funder can still refund the voucher at
            // expiry.
            return Err(VoucherError::ServiceNotOffered);
        }
        if new_amount < price {
            return Err(VoucherError::AmountBelowPrice);
        }

        let difference = voucher.amount - new_amount;
        // Escrow first, record second: if the transfer fails the whole
        // invocation reverts and the escrowed amount is unchanged.
        let token_client = token::Client::new(&env, &config.token);
        Self::ensure_escrow_covers(&env, &token_client, voucher.amount)?;
        Self::send(&env, &token_client, &funder, difference)?;
        // The difference has left escrow, so the running total and the
        // clinic's exposure follow it. The voucher itself stays open.
        decrease_open_escrow(&env, difference)?;
        let exposure = read_exposure(&env, &voucher.provider);
        write_exposure(
            &env,
            &voucher.provider,
            &Exposure {
                vouchers: exposure.vouchers,
                value: (exposure.value - difference).max(0),
            },
        );

        let previous_amount = voucher.amount;
        voucher.amount = new_amount;
        write_voucher(&env, &mut voucher);

        VoucherAmountReduced {
            funder,
            voucher_id,
            service_code: voucher.service_code,
            previous_amount,
            amount: new_amount,
            refunded: difference,
        }
        .publish(&env);
        Ok(())
    }

    /// Provider marks the patient as presented and the service as begun.
    ///
    /// A provider suspended after the voucher was funded cannot claim it;
    /// the voucher can be refunded at once instead of waiting for expiry. A
    /// voucher funded with a presence commitment is refused
    /// (`PresenceProofRequired`): it is claimed with `claim_with_proof`.
    pub fn claim(env: Env, provider: Address, voucher_id: u64) -> Result<(), VoucherError> {
        Self::claim_voucher(&env, provider, voucher_id, None)
    }

    /// Claims a voucher funded with a presence commitment by revealing the
    /// secret behind it. `sha256(secret)` must equal the commitment
    /// (`InvalidPresenceProof` otherwise); a voucher without one is
    /// `NoPresenceCommitment`.
    ///
    /// The secret becomes public on chain with this call. That is harmless:
    /// it was only ever good for this one voucher, which this claim uses up.
    pub fn claim_with_proof(
        env: Env,
        provider: Address,
        voucher_id: u64,
        secret: Bytes,
    ) -> Result<(), VoucherError> {
        Self::claim_voucher(&env, provider, voucher_id, Some(secret))
    }

    /// Declines a funded voucher the clinic cannot provide and returns the
    /// full amount to the funder.
    pub fn decline(
        env: Env,
        provider: Address,
        voucher_id: u64,
        reason_code: u32,
    ) -> Result<(), VoucherError> {
        provider.require_auth();

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        if voucher.status != VoucherStatus::Funded {
            return Err(VoucherError::InvalidStatus);
        }

        let config = read_config(&env)?;
        Self::pay_back(&env, &config, &mut voucher)?;

        VoucherDeclined {
            provider,
            voucher_id,
            reason_code,
            service_code: voucher.service_code,
            amount: voucher.amount,
        }
        .publish(&env);
        Ok(())
    }

    /// Lets the provider give up a claim on a voucher whose patient never
    /// attended, returning it to `Funded` so the funder can reclaim or refund.
    ///
    /// Only the voucher's own provider may release it (`NotAuthorized`), and
    /// only while it is `Claimed` (`InvalidStatus`): once an attester has
    /// confirmed delivery there is a real payout to make, and a never-claimed
    /// or already-settled voucher has nothing to release. No money moves — the
    /// amount stays in escrow against the funder's voucher.
    pub fn release_claim(env: Env, provider: Address, voucher_id: u64) -> Result<(), VoucherError> {
        provider.require_auth();

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        if voucher.status != VoucherStatus::Claimed {
            return Err(VoucherError::InvalidStatus);
        }

        voucher.status = VoucherStatus::Funded;
        voucher.claimed_at = 0;
        write_voucher(&env, &mut voucher);

        ClaimReleased {
            provider,
            voucher_id,
        }
        .publish(&env);
        Ok(())
    }

    /// Sets the value above which a voucher must carry a presence commitment.
    ///
    /// `threshold` must not be negative (`InvalidPresenceThreshold`), and `0`
    /// disables the protocol-level requirement. Vouchers already funded are
    /// unaffected; the check applies when a voucher is created.
    pub fn set_presence_threshold(
        env: Env,
        admin: Address,
        threshold: i128,
    ) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;
        if threshold < 0 {
            return Err(VoucherError::InvalidPresenceThreshold);
        }

        write_presence_threshold(&env, threshold);
        extend_instance(&env);
        PresenceThresholdChanged { admin, threshold }.publish(&env);
        Ok(())
    }

    /// Attests that the service was delivered, opening the dispute window.
    ///
    /// Only a registry attester may call this — deliberately *not* the
    /// provider being paid. Separating the party who gets paid from the
    /// party who confirms delivery is the main check in this protocol.
    ///
    /// Each attester may attest at most the attestation cap per UTC day
    /// (`AttestationCapReached` beyond it); the counter resets at midnight.
    pub fn attest(env: Env, attester: Address, voucher_id: u64) -> Result<(), VoucherError> {
        Self::attest_inner(env, attester, voucher_id, types::OUTCOME_UNSPECIFIED)
    }

    /// Attests like `attest`, additionally recording a bounded clinical
    /// outcome code (`OUTCOME_TREATED`, `OUTCOME_REFERRED` or
    /// `OUTCOME_NO_SHOW`) for off-chain reporting. The code is validated
    /// against that allowed set and carried on both the voucher and the
    /// `VoucherAttested` event.
    pub fn attest_with_outcome(
        env: Env,
        attester: Address,
        voucher_id: u64,
        outcome_code: u32,
    ) -> Result<(), VoucherError> {
        if !types::is_valid_outcome_code(outcome_code) {
            return Err(VoucherError::InvalidOutcomeCode);
        }
        Self::attest_inner(env, attester, voucher_id, outcome_code)
    }

    fn attest_inner(
        env: Env,
        attester: Address,
        voucher_id: u64,
        outcome_code: u32,
    ) -> Result<(), VoucherError> {
        attester.require_auth();

        let config = read_config(&env)?;
        let registry = RegistryClient::new(&env, &config.registry);
        if !registry.is_attester(&attester) {
            return Err(VoucherError::NotAuthorized);
        }

        let mut voucher = read_voucher(&env, voucher_id)?;
        // A provider cannot sign off on its own payment even if it somehow
        // holds an attester role.
        if attester == voucher.provider {
            return Err(VoucherError::NotAuthorized);
        }
        if voucher.status != VoucherStatus::Claimed {
            return Err(VoucherError::InvalidStatus);
        }

        let now = env.ledger().timestamp();
        let day = now / SECONDS_PER_DAY;
        let cap = read_attestation_cap(&env);
        let attested_today = read_attestations(&env, &attester, day);
        if attested_today >= cap {
            return Err(VoucherError::AttestationCapReached);
        }
        let attested_today = attested_today + 1;
        write_attestations(&env, &attester, day, attested_today);

        voucher.status = VoucherStatus::Attested;
        voucher.attested_at = now;
        voucher.attester = Some(attester.clone());
        voucher.outcome_code = outcome_code;
        let window = read_options(&env, voucher_id)
            .dispute_window
            .unwrap_or(config.dispute_window);
        voucher.dispute_deadline = now.checked_add(window).ok_or(VoucherError::MathOverflow)?;
        write_voucher(&env, &mut voucher);

        VoucherAttested {
            attester,
            voucher_id,
            attested_at: now,
            dispute_deadline: voucher.dispute_deadline,
            service_code: voucher.service_code,
            amount: voucher.amount,
            remaining_today: cap - attested_today,
            outcome_code,
        }
        .publish(&env);
        Self::record_attestation(&env, &config, &voucher);
        Ok(())
    }

    /// Funder contests the claim before the dispute window closes.
    ///
    /// When a dispute bond is configured, this also moves the bond —
    /// `get_dispute_bond_bps()` of the voucher amount, rounded down — from the
    /// funder into escrow. It comes back if the dispute is upheld or never
    /// resolved, and goes to the clinic if it is rejected; see
    /// `release_bond`. With no bond configured, disputing is free.
    pub fn dispute(
        env: Env,
        funder: Address,
        voucher_id: u64,
        reason_code: u32,
    ) -> Result<(), VoucherError> {
        funder.require_auth();

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.funder != funder {
            return Err(VoucherError::NotAuthorized);
        }

        let now = env.ledger().timestamp();
        match voucher.status {
            // Provider took the voucher but never delivered.
            VoucherStatus::Claimed => {}
            // Attested, but the funder says otherwise. Only until the
            // window closes.
            VoucherStatus::Attested => {
                if now >= voucher.dispute_deadline {
                    return Err(VoucherError::DisputeWindowClosed);
                }
            }
            _ => return Err(VoucherError::InvalidStatus),
        }

        voucher.status = VoucherStatus::Disputed;
        voucher.disputed_at = now;
        write_voucher(&env, &mut voucher);

        // Fixed now: a later change of the setting cannot alter a bond that
        // has already been posted.
        let bond = Self::bps_of(voucher.amount, read_dispute_bond_bps(&env))?;
        if bond > 0 {
            let config = read_config(&env)?;
            write_dispute_bond(&env, voucher_id, bond);
            increase_open_escrow(&env, bond)?;
            let token_client = token::Client::new(&env, &config.token);
            Self::receive(&env, &token_client, &funder, bond)?;
            DisputeBondPosted {
                funder: funder.clone(),
                voucher_id,
                amount: bond,
            }
            .publish(&env);
        }

        VoucherDisputed {
            funder,
            voucher_id,
            reason_code,
            service_code: voucher.service_code,
            amount: voucher.amount,
        }
        .publish(&env);
        Ok(())
    }

    /// Clinic records its response to a funder's dispute. A nonzero response
    /// code may be submitted once while the voucher is disputed.
    pub fn respond_to_dispute(
        env: Env,
        provider: Address,
        voucher_id: u64,
        response_code: u32,
    ) -> Result<(), VoucherError> {
        provider.require_auth();

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        if voucher.status != VoucherStatus::Disputed {
            return Err(VoucherError::InvalidStatus);
        }
        if voucher.response_code != 0 {
            return Err(VoucherError::DisputeAlreadyResponded);
        }
        if response_code == 0 {
            return Err(VoucherError::InvalidResponseCode);
        }

        voucher.response_code = response_code;
        write_voucher(&env, &mut voucher);

        DisputeResponded {
            provider,
            voucher_id,
            response_code,
        }
        .publish(&env);
        Ok(())
    }

    /// Releases escrow to the provider once the dispute window has closed.
    ///
    /// Permissionless: anyone may trigger settlement of an eligible
    /// voucher, so a provider is never dependent on the funder or an
    /// operator to get paid.
    pub fn settle(env: Env, voucher_id: u64) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        let mut voucher = read_voucher(&env, voucher_id)?;

        if voucher.status != VoucherStatus::Attested {
            return Err(VoucherError::InvalidStatus);
        }
        if env.ledger().timestamp() < voucher.dispute_deadline {
            return Err(VoucherError::DisputeWindowOpen);
        }

        Self::pay_out(&env, &config, &mut voucher)?;
        Ok(())
    }

    /// Returns escrow to the funder when care can no longer happen.
    ///
    /// - A `Funded` voucher is refundable once it expires unclaimed, or
    ///   immediately if its provider is no longer active in the registry.
    ///   A clinic suspended after the voucher was funded cannot serve it,
    ///   so the funder should not have to wait for expiry.
    /// - A `Claimed` voucher that was never attested is refundable once
    ///   `CLAIM_GRACE_SECS` have passed after expiry, so a claim alone can
    ///   never lock the funder's money forever. Suspension does not shorten
    ///   this path: care may already have been given before the clinic was
    ///   suspended, and an attester may still confirm it.
    /// - A `Disputed` voucher is refundable to the funder once
    ///   `DISPUTE_RESOLUTION_SECS` have passed after the dispute, if the
    ///   admin has not resolved it.
    ///
    /// Permissionless for the same reason as `settle`.
    pub fn refund(env: Env, voucher_id: u64) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        let mut voucher = read_voucher(&env, voucher_id)?;

        let refundable_at = Self::refundable_at_for(&env, &config, &voucher)?;
        if env.ledger().timestamp() < refundable_at {
            return Err(VoucherError::NotYetExpired);
        }

        Self::pay_back(&env, &config, &mut voucher)?;
        // A dispute nobody resolved in time was not rejected, so a bond, if
        // any, goes back in full.
        Self::release_bond(&env, &config, &voucher, 0)
    }

    /// Admin resolves a dispute. `refund_funder` picks the winner.
    ///
    /// This is the protocol's honest weak point and it is not hidden:
    /// resolution is a trusted human decision. It is scoped as narrowly as
    /// possible — the admin can only route already-escrowed funds to one of
    /// the two parties, and can never divert them elsewhere.
    pub fn resolve_dispute(
        env: Env,
        admin: Address,
        voucher_id: u64,
        refund_funder: bool,
    ) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.status != VoucherStatus::Disputed {
            return Err(VoucherError::InvalidStatus);
        }

        let to_provider = if refund_funder { 0 } else { voucher.amount };
        let fee = Self::fee_for(to_provider, config.fee_bps)?;
        if refund_funder {
            Self::pay_back(&env, &config, &mut voucher)?;
        } else {
            Self::pay_out(&env, &config, &mut voucher)?;
        }
        Self::release_bond(&env, &config, &voucher, to_provider)?;
        if refund_funder {
            Self::record_dispute_upheld(&env, &config, &voucher);
        }

        // Published last: the event is only emitted for a resolution whose
        // transfers actually landed.
        DisputeResolved {
            admin,
            voucher_id,
            refunded_funder: refund_funder,
            to_provider,
            fee,
            to_funder: voucher.amount - to_provider,
        }
        .publish(&env);
        Ok(())
    }

    /// Admin resolves a dispute by splitting the escrow between the parties.
    ///
    /// `to_provider` is the gross part of the voucher awarded to the clinic,
    /// from `0` to the voucher amount. The clinic receives `to_provider` minus
    /// the protocol fee on that part, the fee account receives the fee, and the
    /// funder receives the rest. The three amounts add up to the voucher amount
    /// exactly, whatever `to_provider` is.
    ///
    /// A split of `0` is a full refund and a split of the whole amount is a
    /// full payout; in between, the voucher ends `Settled` because some care
    /// was paid for. A care receipt is minted only when the clinic receives
    /// something, so no receipt exists for a split that refunds everything.
    ///
    /// Like `resolve_dispute`, this is a trusted admin decision, but it can
    /// still route escrow only to the clinic, the fee account and the funder.
    pub fn resolve_split(
        env: Env,
        admin: Address,
        voucher_id: u64,
        to_provider: i128,
    ) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;

        let mut voucher = read_voucher(&env, voucher_id)?;
        if voucher.status != VoucherStatus::Disputed {
            return Err(VoucherError::InvalidStatus);
        }
        if to_provider < 0 || to_provider > voucher.amount {
            return Err(VoucherError::InvalidAmount);
        }

        let fee = Self::fee_for(to_provider, config.fee_bps)?;
        let to_funder = voucher.amount - to_provider;

        Self::pay_split(&env, &config, &mut voucher, to_provider, fee, to_funder)?;
        Self::release_bond(&env, &config, &voucher, to_provider)?;
        if to_provider == 0 {
            Self::record_dispute_upheld(&env, &config, &voucher);
        }

        DisputeResolved {
            admin,
            voucher_id,
            refunded_funder: to_provider == 0,
            to_provider,
            fee,
            to_funder,
        }
        .publish(&env);
        Ok(())
    }

    // ----- administration -----

    /// Nominates a new admin. Takes effect only once they accept.
    ///
    /// Two steps so a typo in the new address cannot permanently strand
    /// dispute resolution. Proposing again replaces the earlier nominee.
    pub fn propose_admin(env: Env, admin: Address, new_admin: Address) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;

        common::propose_admin(&env, &DataKey::PendingAdmin, &new_admin);
        AdminProposed {
            admin,
            pending_admin: new_admin,
        }
        .publish(&env);
        Ok(())
    }

    /// The nominated address accepts and becomes admin.
    pub fn accept_admin(env: Env, new_admin: Address) -> Result<(), VoucherError> {
        let new_admin = common::take_pending_admin(&env, &DataKey::PendingAdmin, &new_admin)?;

        let mut config = read_config(&env)?;
        config.admin = new_admin.clone();
        write_config(&env, &config);
        AdminChanged { new_admin }.publish(&env);
        Ok(())
    }

    /// Sets how many attestations one attester may make per UTC day.
    ///
    /// Takes effect at once, including for today's count. Must be at least
    /// 1: to stop an attester entirely, remove it from the registry.
    pub fn set_attestation_cap(env: Env, admin: Address, cap: u32) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;
        if cap == 0 {
            return Err(VoucherError::InvalidAttestationCap);
        }

        write_attestation_cap(&env, cap);
        extend_instance(&env);
        AttestationCapChanged { admin, cap }.publish(&env);
        Ok(())
    }

    /// Sets the range a funder's per-voucher dispute window must fall in.
    ///
    /// `min` must be at least 1 and no more than `max`
    /// (`InvalidDisputeWindow`). Affects vouchers funded afterwards; a voucher
    /// keeps the window it was funded with.
    pub fn set_dispute_window_bounds(
        env: Env,
        admin: Address,
        min: u64,
        max: u64,
    ) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;
        if min == 0 || min > max {
            return Err(VoucherError::InvalidDisputeWindow);
        }

        write_dispute_window_bounds(&env, (min, max));
        extend_instance(&env);
        DisputeWindowBoundsChanged { admin, min, max }.publish(&env);
        Ok(())
    }

    /// Sets the most value one clinic may hold in escrow at once, across all
    /// its open vouchers. `0` means unlimited, the default.
    ///
    /// A limit on loss while clinic verification is young: if a verified
    /// clinic turns out to be fraudulent, at most this much is exposed to it.
    /// Takes effect for new vouchers only; vouchers already funded settle or
    /// refund as normal even if the clinic is above a lowered cap.
    pub fn set_max_escrow_per_provider(
        env: Env,
        admin: Address,
        max: i128,
    ) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;
        if max < 0 {
            return Err(VoucherError::InvalidEscrowCap);
        }

        write_escrow_cap(&env, max);
        extend_instance(&env);
        EscrowCapChanged { admin, max }.publish(&env);
        Ok(())
    }

    /// Sets the bond a funder posts to dispute, in basis points of the voucher
    /// amount. `0`, the default, makes disputing free; the most allowed is
    /// `MAX_DISPUTE_BOND_BPS` (`InvalidDisputeBond`).
    ///
    /// Applies to disputes raised afterwards. A bond already posted keeps the
    /// amount it was posted with.
    pub fn set_dispute_bond_bps(env: Env, admin: Address, bps: u32) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;
        if bps > MAX_DISPUTE_BOND_BPS {
            return Err(VoucherError::InvalidDisputeBond);
        }

        write_dispute_bond_bps(&env, bps);
        extend_instance(&env);
        DisputeBondChanged { admin, bps }.publish(&env);
        Ok(())
    }

    /// Schedules a new maximum voucher amount at least 24 hours in advance.
    ///
    /// Replacing a pending change restarts the notice period. The active cap
    /// remains in force until `activate_max_amount` succeeds.
    pub fn schedule_max_amount(
        env: Env,
        admin: Address,
        max_amount: i128,
        effective_at: u64,
    ) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;
        if max_amount <= 0 {
            return Err(VoucherError::InvalidMaxAmount);
        }
        let earliest = env
            .ledger()
            .timestamp()
            .checked_add(MAX_AMOUNT_CHANGE_DELAY_SECS)
            .ok_or(VoucherError::MathOverflow)?;
        if effective_at < earliest {
            return Err(VoucherError::MaxAmountNoticeTooShort);
        }

        write_pending_max_amount(&env, Some((max_amount, effective_at)));
        extend_instance(&env);
        Ok(())
    }

    /// Activates the scheduled maximum amount once its notice period ends.
    ///
    /// Permissionless so the change does not depend on the admin being online
    /// at the activation time.
    pub fn activate_max_amount(env: Env) -> Result<(), VoucherError> {
        let mut config = read_config(&env)?;
        let (max_amount, effective_at) =
            read_pending_max_amount(&env).ok_or(VoucherError::NoPendingMaxAmount)?;
        if env.ledger().timestamp() < effective_at {
            return Err(VoucherError::MaxAmountChangeNotReady);
        }

        config.max_amount = max_amount;
        write_config(&env, &config);
        write_pending_max_amount(&env, None);
        extend_instance(&env);
        Ok(())
    }

    // ----- views -----

    /// `(min, max)` seconds a funder's per-voucher dispute window may take.
    pub fn get_dispute_window_bounds(env: Env) -> (u64, u64) {
        read_dispute_window_bounds(&env)
    }

    /// The options a voucher was funded with; all off for a plain voucher.
    pub fn get_voucher_options(env: Env, voucher_id: u64) -> Result<VoucherOptions, VoucherError> {
        read_voucher(&env, voucher_id)?;
        Ok(read_options(&env, voucher_id))
    }

    /// Most value one clinic may hold in escrow at once; `0` is unlimited.
    pub fn get_max_escrow_per_provider(env: Env) -> i128 {
        read_escrow_cap(&env)
    }

    /// Value above which a voucher must carry a presence commitment; `0`
    /// means the protocol imposes no requirement.
    pub fn get_presence_threshold(env: Env) -> i128 {
        read_presence_threshold(&env)
    }

    /// Bond a funder posts to dispute, in basis points of the voucher amount;
    /// `0` means disputing is free.
    pub fn get_dispute_bond_bps(env: Env) -> u32 {
        read_dispute_bond_bps(&env)
    }

    /// Bond currently held for a voucher's open dispute; `0` when none is.
    pub fn get_dispute_bond(env: Env, voucher_id: u64) -> i128 {
        read_dispute_bond(&env, voucher_id)
    }

    /// The clinic's open vouchers: how many, and how much they escrow.
    pub fn get_exposure(env: Env, provider: Address) -> Exposure {
        read_exposure(&env, &provider)
    }

    /// Most attestations one attester may make per UTC day.
    pub fn get_attestation_cap(env: Env) -> u32 {
        read_attestation_cap(&env)
    }

    /// Attestations `attester` may still make today (UTC).
    pub fn attestations_left(env: Env, attester: Address) -> u32 {
        let day = env.ledger().timestamp() / SECONDS_PER_DAY;
        read_attestation_cap(&env).saturating_sub(read_attestations(&env, &attester, day))
    }

    pub fn get_pending_admin(env: Env) -> Option<Address> {
        common::read_pending_admin(&env, &DataKey::PendingAdmin)
    }

    /// Scheduled maximum amount and effective time, if a change is pending.
    pub fn get_pending_max_amount(env: Env) -> Option<(i128, u64)> {
        read_pending_max_amount(&env)
    }

    /// Earliest ledger time at which `refund` will succeed, or
    /// `InvalidStatus` if this voucher can no longer be refunded.
    ///
    /// A funded voucher whose provider is no longer active returns the
    /// current ledger time: it is refundable now, before expiry.
    pub fn refundable_at(env: Env, voucher_id: u64) -> Result<u64, VoucherError> {
        let voucher = read_voucher(&env, voucher_id)?;
        let config = read_config(&env)?;
        Self::refundable_at_for(&env, &config, &voucher)
    }

    pub fn get_voucher(env: Env, voucher_id: u64) -> Result<Voucher, VoucherError> {
        read_voucher(&env, voucher_id)
    }

    /// Current status of up to `MAX_STATUSES_PER_CALL` vouchers, in the order
    /// the ids were given.
    ///
    /// Ids that do not exist are omitted, and ids beyond the cap are ignored,
    /// so page a larger list with repeated calls. This is a view: it never
    /// bumps a voucher's TTL, which is what makes refreshing a wallet cheap.
    pub fn statuses(env: Env, ids: Vec<u64>) -> Vec<(u64, VoucherStatus)> {
        let mut statuses = Vec::new(&env);
        for index in 0..ids.len().min(MAX_STATUSES_PER_CALL) {
            let id = ids.get_unchecked(index);
            if let Ok(voucher) = read_voucher_without_extend(&env, id) {
                statuses.push_back((id, voucher.status));
            }
        }
        statuses
    }

    /// The fields `sponsor` needs to match this voucher, in one call.
    ///
    /// `(beneficiary_ref, funder, provider, service_code, amount, status,
    /// created_at, expires_at)`, where `status` is the voucher's
    /// `VoucherStatus` as a number: 0 `Funded`, 1 `Claimed`, 2 `Attested`,
    /// 3 `Settled`, 4 `Disputed`, 5 `Refunded`. `None` when the voucher
    /// does not exist.
    ///
    /// Declared over primitives so the two contracts share no types and can
    /// be upgraded independently.
    #[allow(clippy::type_complexity)]
    pub fn voucher_summary(
        env: Env,
        voucher_id: u64,
    ) -> Option<(BytesN<32>, Address, Address, u32, i128, u32, u64, u64)> {
        let voucher = read_voucher(&env, voucher_id).ok()?;
        Some((
            voucher.beneficiary_ref,
            voucher.funder,
            voucher.provider,
            voucher.service_code,
            voucher.amount,
            voucher.status as u32,
            voucher.created_at,
            voucher.expires_at,
        ))
    }

    pub fn get_config(env: Env) -> Result<Config, VoucherError> {
        read_config(&env)
    }

    pub fn next_voucher_id(env: Env) -> u64 {
        peek_next_id(&env)
    }

    /// Fee and net payout for an amount, without mutating anything.
    /// Lets a client show the provider exactly what will land.
    pub fn quote(env: Env, amount: i128) -> Result<(i128, i128), VoucherError> {
        let config = read_config(&env)?;
        let fee = Self::fee_for(amount, config.fee_bps)?;
        Ok((fee, amount - fee))
    }

    /// Read-only solvency check: `(open_escrow, token_balance)`.
    ///
    /// `open_escrow` is the running total of amounts belonging to vouchers
    /// that have been funded and not yet settled or refunded, plus the bonds
    /// of open disputes. `token_balance`
    /// is the contract's actual balance of the settlement token. The two are
    /// equal when the accounting is correct; anything else is a bug or tokens
    /// sent to the contract outside a voucher.
    ///
    /// No authorisation: anyone may run the check.
    pub fn escrow_summary(env: Env) -> Result<(i128, i128), VoucherError> {
        let config = read_config(&env)?;
        let open_escrow = read_open_escrow(&env);
        let token_balance =
            token::Client::new(&env, &config.token).balance(&env.current_contract_address());
        Ok((open_escrow, token_balance))
    }

    /// Storage layout version, or 0 if not yet set.
    pub fn get_storage_version(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::StorageVersion)
            .unwrap_or(0)
    }

    /// Upgrades the contract's Wasm byte-code in place. Admin only.
    pub fn upgrade(
        env: Env,
        admin: Address,
        new_wasm_hash: BytesN<32>,
    ) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;
        #[allow(deprecated)]
        env.deployer()
            .update_current_contract_wasm(new_wasm_hash.clone());
        extend_instance(&env);
        events::Upgraded { new_wasm_hash }.publish(&env);
        Ok(())
    }

    /// Migrates the contract storage layout after an upgrade. Admin only.
    pub fn migrate(env: Env, admin: Address) -> Result<(), VoucherError> {
        let config = read_config(&env)?;
        common::require_admin(&config.admin, &admin)?;
        let current_version = Self::get_storage_version(env.clone());
        let new_version = current_version.saturating_add(1);
        env.storage()
            .instance()
            .set(&DataKey::StorageVersion, &new_version);
        extend_instance(&env);
        Ok(())
    }

    /// Crate version this contract was built from, e.g. `"0.2.0"`.
    ///
    /// Lets integrators and the indexer tell deployments apart without
    /// comparing wasm hashes.
    pub fn version(env: Env) -> String {
        String::from_str(&env, env!("CARGO_PKG_VERSION"))
    }

    // ----- internal -----

    /// Validates and escrows a new voucher. Shared by `create_voucher` and
    /// `create_voucher_with_options`.
    #[allow(clippy::too_many_arguments)]
    fn fund(
        env: &Env,
        funder: Address,
        beneficiary_ref: BytesN<32>,
        provider: Address,
        service_code: u32,
        amount: i128,
        expires_at: u64,
        options: VoucherOptions,
        expected_price: Option<i128>,
    ) -> Result<u64, VoucherError> {
        funder.require_auth();

        // A clinic funding its own voucher could claim and settle care it
        // never gave.
        if funder == provider {
            return Err(VoucherError::SelfFunded);
        }

        if amount <= 0 {
            return Err(VoucherError::InvalidAmount);
        }
        let now = env.ledger().timestamp();
        if expires_at <= now {
            return Err(VoucherError::InvalidExpiry);
        }
        if let Some(window) = options.dispute_window {
            let (min, max) = read_dispute_window_bounds(env);
            if window < min || window > max {
                return Err(VoucherError::InvalidDisputeWindow);
            }
        }
        // Above the admin-set value, the patient's secret is mandatory: a
        // clinic cannot take a high-value voucher without the patient present.
        let presence_threshold = read_presence_threshold(env);
        if presence_threshold > 0
            && amount > presence_threshold
            && options.presence_commitment.is_none()
        {
            return Err(VoucherError::PresenceCommitmentRequired);
        }

        let config = read_config(env)?;
        if amount > config.max_amount {
            return Err(VoucherError::AmountExceedsMax);
        }
        let registry = RegistryClient::new(env, &config.registry);

        if !registry.is_active_provider(&provider) {
            return Err(VoucherError::ProviderNotActive);
        }

        // Zero means the provider does not offer this service, or has
        // deactivated it.
        let price = registry.get_service_price(&provider, &service_code);
        if price == 0 {
            return Err(VoucherError::ServiceNotOffered);
        }
        // The funder signed a specific price. Reject before any money moves
        // if the clinic has changed it since, in either direction.
        if let Some(expected) = expected_price {
            if price != expected {
                return Err(VoucherError::PriceChanged);
            }
        }
        if amount < price {
            return Err(VoucherError::AmountBelowPrice);
        }
        let max_amount = price
            .checked_mul(i128::from(MAX_OVERPAY_BPS))
            .and_then(|overpayment| price.checked_add(overpayment / BPS_DENOMINATOR))
            .ok_or(VoucherError::MathOverflow)?;
        if amount > max_amount {
            return Err(VoucherError::AmountAboveMaxPrice);
        }
        // Listed, but paused by the clinic (e.g. out of test kits).
        if !registry.is_service_available(&provider, &service_code) {
            return Err(VoucherError::ServiceUnavailable);
        }

        // The clinic's own capacity, then the protocol's per-clinic cap.
        let exposure = read_exposure(env, &provider);
        let capacity = registry.get_capacity(&provider);
        if capacity > 0 && exposure.vouchers >= capacity {
            return Err(VoucherError::ProviderAtCapacity);
        }
        let escrowed = exposure
            .value
            .checked_add(amount)
            .ok_or(VoucherError::MathOverflow)?;
        let escrow_cap = read_escrow_cap(env);
        if escrow_cap > 0 && escrowed > escrow_cap {
            return Err(VoucherError::EscrowCapReached);
        }

        // Escrow first, record second: if the transfer fails the whole
        // invocation reverts and no voucher is written.
        let token_client = token::Client::new(env, &config.token);
        Self::receive(env, &token_client, &funder, amount)?;
        increase_open_escrow(env, amount)?;

        write_exposure(
            env,
            &provider,
            &Exposure {
                vouchers: exposure.vouchers + 1,
                value: escrowed,
            },
        );

        let id = bump_next_id(env);
        let mut voucher = Voucher {
            id,
            funder: funder.clone(),
            beneficiary_ref: beneficiary_ref.clone(),
            provider: provider.clone(),
            service_code,
            amount,
            status: VoucherStatus::Funded,
            created_at: now,
            expires_at,
            claimed_at: 0,
            attested_at: 0,
            dispute_deadline: 0,
            disputed_at: 0,
            attester: None,
            updated_ledger: env.ledger().sequence(),
            response_code: 0,
            outcome_code: types::OUTCOME_UNSPECIFIED,
            co_funder: None,
            co_funder_share: 0,
        };
        write_voucher(env, &mut voucher);
        write_options(env, id, &options);

        VoucherCreated {
            funder,
            provider,
            beneficiary_ref,
            voucher_id: id,
            service_code,
            amount,
            created_at: now,
            expires_at,
        }
        .publish(env);
        Ok(id)
    }

    /// Claims a voucher, with the presence secret when it has a commitment.
    fn claim_voucher(
        env: &Env,
        provider: Address,
        voucher_id: u64,
        secret: Option<Bytes>,
    ) -> Result<(), VoucherError> {
        provider.require_auth();

        let mut voucher = read_voucher(env, voucher_id)?;
        if voucher.provider != provider {
            return Err(VoucherError::NotAuthorized);
        }
        if voucher.status != VoucherStatus::Funded {
            return Err(VoucherError::InvalidStatus);
        }

        match (read_options(env, voucher_id).presence_commitment, secret) {
            (None, None) => {}
            (Some(_), None) => return Err(VoucherError::PresenceProofRequired),
            (None, Some(_)) => return Err(VoucherError::NoPresenceCommitment),
            (Some(commitment), Some(secret)) => {
                let digest: BytesN<32> = env.crypto().sha256(&secret).into();
                if digest != commitment {
                    return Err(VoucherError::InvalidPresenceProof);
                }
            }
        }

        let config = read_config(env)?;
        if !RegistryClient::new(env, &config.registry).is_active_provider(&provider) {
            return Err(VoucherError::ProviderNotActive);
        }

        let now = env.ledger().timestamp();
        if now >= voucher.expires_at {
            return Err(VoucherError::VoucherExpired);
        }

        voucher.status = VoucherStatus::Claimed;
        voucher.claimed_at = now;
        write_voucher(env, &mut voucher);

        VoucherClaimed {
            provider,
            voucher_id,
            claimed_at: now,
            service_code: voucher.service_code,
            amount: voucher.amount,
        }
        .publish(env);
        Ok(())
    }

    /// Takes a voucher that is leaving escrow off its clinic's exposure.
    /// Saturating, so a voucher funded before tracking existed cannot
    /// underflow the record.
    fn release_exposure(env: &Env, voucher: &Voucher) {
        let exposure = read_exposure(env, &voucher.provider);
        write_exposure(
            env,
            &voucher.provider,
            &Exposure {
                vouchers: exposure.vouchers.saturating_sub(1),
                value: (exposure.value - voucher.amount).max(0),
            },
        );
    }

    fn refundable_at_for(
        env: &Env,
        config: &Config,
        voucher: &Voucher,
    ) -> Result<u64, VoucherError> {
        match voucher.status {
            VoucherStatus::Funded => {
                let now = env.ledger().timestamp();
                // Keep the ordinary expiry path free of a cross-contract
                // call, so a registry problem can never block a refund that
                // was already due. Only a voucher still inside its validity
                // needs the registry to decide whether the clinic can serve
                // it at all.
                if now >= voucher.expires_at {
                    Ok(voucher.expires_at)
                } else if !RegistryClient::new(env, &config.registry)
                    .is_active_provider(&voucher.provider)
                {
                    Ok(now)
                } else {
                    Ok(voucher.expires_at)
                }
            }
            VoucherStatus::Claimed => voucher
                .expires_at
                .checked_add(CLAIM_GRACE_SECS)
                .ok_or(VoucherError::MathOverflow),
            VoucherStatus::Disputed => voucher
                .disputed_at
                .checked_add(DISPUTE_RESOLUTION_SECS)
                .ok_or(VoucherError::MathOverflow),
            _ => Err(VoucherError::InvalidStatus),
        }
    }

    /// Basis-point fee. Integer math throughout; truncation favours the
    /// provider, never the protocol.
    fn fee_for(amount: i128, fee_bps: u32) -> Result<i128, VoucherError> {
        Self::bps_of(amount, fee_bps)
    }

    /// Share of `amount` in basis points, rounded down.
    fn bps_of(amount: i128, bps: u32) -> Result<i128, VoucherError> {
        amount
            .checked_mul(bps as i128)
            .ok_or(VoucherError::MathOverflow)?
            .checked_div(BPS_DENOMINATOR)
            .ok_or(VoucherError::MathOverflow)
    }

    /// Fails with `EscrowShortfall` when the contract holds less of the token
    /// than `amount`.
    ///
    /// Escrow is one token balance shared by every open voucher, so this can
    /// only happen if the issuer clawed funds back from the contract. Checking
    /// first turns what would be a host panic deep inside the token into a
    /// defined error, and the whole invocation reverts: nothing is half-paid.
    fn ensure_escrow_covers(
        env: &Env,
        token_client: &token::Client,
        amount: i128,
    ) -> Result<(), VoucherError> {
        if token_client.balance(&env.current_contract_address()) < amount {
            return Err(VoucherError::EscrowShortfall);
        }
        Ok(())
    }

    /// Pulls `amount` from `from` into escrow and checks the escrow balance
    /// rose by exactly `amount`.
    ///
    /// Every voucher's escrow is one shared token balance, and `open_escrow`
    /// counts what was requested. A token that skims a transfer fee or runs
    /// a hook that redirects part of it would otherwise leave the voucher
    /// recording more than the contract holds, and the shortfall would land
    /// silently on whichever voucher pays out last. Measuring the balance
    /// makes such a token fail closed with `TokenAmountMismatch` instead.
    fn receive(
        env: &Env,
        token_client: &token::Client,
        from: &Address,
        amount: i128,
    ) -> Result<(), VoucherError> {
        let escrow = env.current_contract_address();
        let before = token_client.balance(&escrow);
        token_client.transfer(from, &escrow, &amount);
        let after = token_client.balance(&escrow);
        Self::require_moved(before, after, amount)
    }

    /// Moves `amount` out of escrow, turning a refused transfer — a frozen
    /// (deauthorized) escrow or recipient — into `TokenTransferFailed`.
    ///
    /// It then checks the escrow fell by exactly `amount` (a token that
    /// debits more would eat into other vouchers' escrow) and the recipient
    /// rose by exactly `amount` (a token that delivers less would short the
    /// clinic, attester or funder). Either mismatch is `TokenAmountMismatch`.
    fn send(
        env: &Env,
        token_client: &token::Client,
        to: &Address,
        amount: i128,
    ) -> Result<(), VoucherError> {
        let escrow = env.current_contract_address();
        let escrow_before = token_client.balance(&escrow);
        let to_before = token_client.balance(to);
        match token_client.try_transfer(&escrow, to, &amount) {
            Ok(Ok(())) => {}
            _ => return Err(VoucherError::TokenTransferFailed),
        }
        let escrow_after = token_client.balance(&escrow);
        let to_after = token_client.balance(to);
        Self::require_moved(escrow_after, escrow_before, amount)?;
        Self::require_moved(to_before, to_after, amount)
    }

    /// `TokenAmountMismatch` unless `after - before == amount`.
    fn require_moved(before: i128, after: i128, amount: i128) -> Result<(), VoucherError> {
        match after.checked_sub(before) {
            Some(moved) if moved == amount => Ok(()),
            _ => Err(VoucherError::TokenAmountMismatch),
        }
    }

    /// Pays the provider, splits the fee between the attester and the fee
    /// account, and mints the care receipt.
    ///
    /// `Config` guarantees `attester_share_bps <= fee_bps`, so the attester
    /// share can never exceed the fee and the three payouts always sum to the
    /// voucher amount exactly:
    ///
    /// ```text
    /// net             = amount - fee
    /// attester_share  = amount * attester_share_bps / 10_000
    /// fee_account     = fee - attester_share
    /// ```
    ///
    /// A voucher attested before attesters were stored has no attester to pay,
    /// so the whole fee goes to the fee account, as it did before.
    fn pay_out(env: &Env, config: &Config, voucher: &mut Voucher) -> Result<(), VoucherError> {
        let fee = Self::fee_for(voucher.amount, config.fee_bps)?;
        let net = voucher.amount - fee;
        let attester_share = match &voucher.attester {
            Some(_) => Self::bps_of(voucher.amount, config.attester_share_bps)?,
            None => 0,
        };
        let fee_account_share = fee - attester_share;

        let token_client = token::Client::new(env, &config.token);

        let settled_amount = voucher.amount;
        voucher.amount = 0;
        voucher.status = VoucherStatus::Settled;
        write_voucher(env, voucher);

        ReceiptClient::new(env, &config.receipt_book).mint(
            &escrow,
            &voucher.id,
            &voucher.beneficiary_ref,
            &voucher.provider,
            &voucher.service_code,
            &settled_amount,
        );
        // Effects first: a token or provider contract that re-enters from
        // inside a transfer sees a settled voucher and cannot be paid twice.
        // Any error below rolls the whole call back, status included.
        voucher.status = VoucherStatus::Settled;
        write_voucher(env, voucher);

        Self::ensure_escrow_covers(env, &token_client, voucher.amount)?;
        Self::send(env, &token_client, &voucher.provider, net)?;
        if let Some(attester) = &voucher.attester {
            if attester_share > 0 {
                Self::send(env, &token_client, attester, attester_share)?;
            }
        }
        if fee_account_share > 0 {
            Self::send(env, &token_client, &config.fee_account, fee_account_share)?;
        }
        decrease_open_escrow(env, voucher.amount)?;
        Self::release_exposure(env, voucher);

        Self::mint_receipt(env, config, voucher, voucher.amount)?;

        VoucherSettled {
            provider: voucher.provider.clone(),
            voucher_id: voucher.id,
            net,
            fee,
            attester_share,
            service_code: voucher.service_code,
            amount: voucher.amount,
        }
        .publish(env);
        Ok(())
    }

    /// Returns the full escrowed amount to the funder. No fee is taken on
    /// care that never happened.
    fn pay_back(env: &Env, config: &Config, voucher: &mut Voucher) {
        let refunded = voucher.amount;
        token::Client::new(env, &config.token).transfer(
            &env.current_contract_address(),
            &voucher.funder,
            &refunded,
        );

        voucher.amount = 0;
    /// Pays a resolved dispute in parts: `to_provider` gross to the clinic
    /// (minus its fee), the fee to the fee account and `to_funder` back to the
    /// funder. The caller has already checked that the parts add up.
    fn pay_split(
        env: &Env,
        config: &Config,
        voucher: &mut Voucher,
        to_provider: i128,
        fee: i128,
        to_funder: i128,
    ) -> Result<(), VoucherError> {
        let net = to_provider - fee;
        let token_client = token::Client::new(env, &config.token);

        voucher.status = if to_provider == 0 {
            VoucherStatus::Refunded
        } else {
            VoucherStatus::Settled
        };
        write_voucher(env, voucher);

        Self::ensure_escrow_covers(env, &token_client, voucher.amount)?;
        if net > 0 {
            Self::send(env, &token_client, &voucher.provider, net)?;
        }
        if fee > 0 {
            Self::send(env, &token_client, &config.fee_account, fee)?;
        }
        if to_funder > 0 {
            Self::send(env, &token_client, &voucher.funder, to_funder)?;
        }
        // The whole voucher has left escrow, whichever way it was split.
        decrease_open_escrow(env, voucher.amount)?;
        Self::release_exposure(env, voucher);

        // No care was paid for when the split sends everything back, so no
        // receipt is minted and the beneficiary's episode count stays put.
        if to_provider > 0 {
            Self::mint_receipt(env, config, voucher, to_provider)?;
        }
        Ok(())
    }

    /// Pays out the bond of a dispute that has just ended, if one was posted.
    ///
    /// The clinic receives the share of the bond that matches its share of the
    /// voucher, and the funder the rest: all of it back when the dispute is
    /// upheld in full, none when it is rejected, and pro rata on a split
    /// (rounded in the funder's favour). A forfeited bond goes to the clinic,
    /// which waited for its money, and not to the protocol, whose admin
    /// decides the dispute and must not profit from rejecting it.
    fn release_bond(
        env: &Env,
        config: &Config,
        voucher: &Voucher,
        to_provider: i128,
    ) -> Result<(), VoucherError> {
        let bond = read_dispute_bond(env, voucher.id);
        if bond == 0 {
            return Ok(());
        }
        let forfeited = bond
            .checked_mul(to_provider)
            .and_then(|share| share.checked_div(voucher.amount))
            .ok_or(VoucherError::MathOverflow)?;
        let returned = bond - forfeited;

        // Removed before any transfer, so it can never be paid out twice.
        remove_dispute_bond(env, voucher.id);
        let token_client = token::Client::new(env, &config.token);
        Self::ensure_escrow_covers(env, &token_client, bond)?;
        if returned > 0 {
            Self::send(env, &token_client, &voucher.funder, returned)?;
        }
        if forfeited > 0 {
            Self::send(env, &token_client, &voucher.provider, forfeited)?;
        }
        decrease_open_escrow(env, bond)?;

        DisputeBondReleased {
            funder: voucher.funder.clone(),
            provider: voucher.provider.clone(),
            voucher_id: voucher.id,
            returned,
            forfeited,
        }
        .publish(env);
        Ok(())
    }

    /// Counts an attestation in the registry.
    ///
    /// Best effort, like `record_dispute_upheld`: a registry that has not
    /// named this contract refuses the call, and statistics must never stop
    /// care from being attested or a funder from being refunded.
    fn record_attestation(env: &Env, config: &Config, voucher: &Voucher) {
        if let Some(attester) = &voucher.attester {
            let _ = RegistryClient::new(env, &config.registry).try_record_attestation(
                &env.current_contract_address(),
                attester,
                &voucher.id,
            );
        }
    }

    /// Counts an upheld dispute against the attester of record, if any.
    fn record_dispute_upheld(env: &Env, config: &Config, voucher: &Voucher) {
        if let Some(attester) = &voucher.attester {
            let _ = RegistryClient::new(env, &config.registry).try_record_dispute_upheld(
                &env.current_contract_address(),
                attester,
                &voucher.id,
            );
        }
    }

    /// Mints the care receipt for `amount` gross, or fails with
    /// `ReceiptMintFailed`, which rolls back the payout it belongs to.
    fn mint_receipt(
        env: &Env,
        config: &Config,
        voucher: &Voucher,
        amount: i128,
    ) -> Result<(), VoucherError> {
        let fee = Self::fee_for(amount, config.fee_bps)?;
        match ReceiptClient::new(env, &config.receipt_book).try_mint(
            &env.current_contract_address(),
            &voucher.id,
            &voucher.beneficiary_ref,
            &voucher.provider,
            &voucher.service_code,
            &amount,
            &fee,
            &(amount - fee),
        ) {
            Ok(Ok(())) => Ok(()),
            _ => Err(VoucherError::ReceiptMintFailed),
        }
    }

    /// Returns the full escrowed amount to the funder. No fee is taken on
    /// care that never happened.
    fn pay_back(env: &Env, config: &Config, voucher: &mut Voucher) -> Result<(), VoucherError> {
        let token_client = token::Client::new(env, &config.token);
        voucher.status = VoucherStatus::Refunded;
        write_voucher(env, voucher);

        Self::ensure_escrow_covers(env, &token_client, voucher.amount)?;
        let co_funder_share = voucher.co_funder_share;
        let funder_share = voucher.amount - co_funder_share;
        Self::send(env, &token_client, &voucher.funder, funder_share)?;
        if let Some(co_funder) = &voucher.co_funder {
            if co_funder_share > 0 {
                Self::send(env, &token_client, co_funder, co_funder_share)?;
            }
        }
        decrease_open_escrow(env, voucher.amount)?;
        Self::release_exposure(env, voucher);

        VoucherRefunded {
            funder: voucher.funder.clone(),
            voucher_id: voucher.id,
            amount: refunded,
            amount: funder_share,
            service_code: voucher.service_code,
        }
        .publish(env);
        if let Some(co_funder) = &voucher.co_funder {
            if co_funder_share > 0 {
                CoFunderRefunded {
                    co_funder: co_funder.clone(),
                    voucher_id: voucher.id,
                    amount: co_funder_share,
                }
                .publish(env);
            }
        }
        Ok(())
    }
}
