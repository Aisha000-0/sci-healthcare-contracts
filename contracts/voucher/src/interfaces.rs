// The generated client for `ReceiptInterface::mint` carries the same argument
// list as the contract, which is longer than clippy's default budget.
#![allow(clippy::too_many_arguments)]

use soroban_sdk::{contractclient, Address, BytesN, Env};

/// The slice of `sci-registry` this contract depends on.
///
/// Declared locally, over primitives only, so the two contracts share no
/// types and can be upgraded independently.
#[allow(dead_code)]
#[contractclient(name = "RegistryClient")]
pub trait RegistryInterface {
    fn is_active_provider(env: Env, provider_addr: Address) -> bool;
    fn is_attester(env: Env, addr: Address) -> bool;
    fn get_service_price(env: Env, provider_addr: Address, code: u32) -> i128;
    fn is_service_available(env: Env, provider_addr: Address, code: u32) -> bool;
    fn get_capacity(env: Env, provider_addr: Address) -> u32;
    fn record_attestation(env: Env, voucher: Address, attester: Address, voucher_id: u64);
    fn record_dispute_upheld(env: Env, voucher: Address, attester: Address, voucher_id: u64);
}

/// The slice of `sci-receipt` this contract depends on.
#[allow(dead_code, clippy::too_many_arguments)]
#[contractclient(name = "ReceiptClient")]
pub trait ReceiptInterface {
    fn mint(
        env: Env,
        minter: Address,
        voucher_id: u64,
        beneficiary_ref: BytesN<32>,
        provider: Address,
        service_code: u32,
        amount: i128,
        fee: i128,
        net: i128,
    );
}
