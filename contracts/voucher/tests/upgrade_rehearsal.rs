//! Rehearses a voucher upgrade on a fork: a copy of real ledger state, held in
//! memory, with nothing sent to any network.
//!
//! Both tests are `#[ignore]`d because they need files that are not in the
//! repository. `docs/developers/upgrade-runbook.md` explains how to run them.
//!
//! * `SCI_SNAPSHOT`: ledger snapshot, from `stellar snapshot create` or
//!   `write_practice_snapshot`
//! * `SCI_WASM`: the voucher wasm (the new one, for the rehearsal)
//! * `SCI_VOUCHER_ID`: the voucher contract's address
//!
//! What breaks if this is wrong: an upgrade that makes escrowed vouchers
//! unreadable is found on mainnet instead of here.

use sci_voucher::{DataKey, VoucherEscrow, VoucherEscrowClient, VoucherStatus};
use soroban_sdk::{
    testutils::{Address as _, EnvTestConfig, Ledger as _},
    token::StellarAssetClient,
    vec,
    xdr::ToXdr,
    Address, Bytes, BytesN, Env, IntoVal, Map, Symbol, Val, Vec,
};

/// A contract id that is easy to recognise, used only by the practice run.
const PRACTICE_ID: &str = "CAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABSC4";
const NOW: u64 = 1_800_000_000;
const AMOUNT: i128 = 150_000_000;
/// A forked ledger does not belong in `test_snapshots/`.
const NO_TEST_SNAPSHOT: EnvTestConfig = EnvTestConfig {
    capture_snapshot_at_drop: false,
};

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}; see the upgrade runbook"))
}

fn read_wasm(env: &Env) -> Bytes {
    Bytes::from_slice(env, &std::fs::read(var("SCI_WASM")).expect("read SCI_WASM"))
}

/// Writes a small ledger to `SCI_SNAPSHOT`: a voucher contract holding two
/// vouchers in the 13-field layout, from before `response_code` and
/// `disputed_at` existed.
#[test]
#[ignore = "writes a file; see docs/developers/upgrade-runbook.md"]
fn write_practice_snapshot() {
    let mut env = Env::default();
    env.set_config(NO_TEST_SNAPSHOT);
    env.mock_all_auths();
    env.ledger().set_timestamp(NOW);
    env.ledger().set_sequence_number(1_000);

    let [admin, registry, receipt, fees, funder, provider] =
        core::array::from_fn(|_| Address::generate(&env));
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    let id = env.register_at(&Address::from_str(&env, PRACTICE_ID), VoucherEscrow, ());
    VoucherEscrowClient::new(&env, &id).initialize(
        &admin,
        &registry,
        &receipt,
        &token,
        &1_000_000_000,
        &259_200,
        &100,
        &50,
        &fees,
    );
    StellarAssetClient::new(&env, &token).mint(&id, &(2 * AMOUNT));

    env.as_contract(&id, || {
        for (voucher_id, status) in [(1u64, VoucherStatus::Funded), (2, VoucherStatus::Claimed)] {
            let old: Vec<Val> = vec![
                &env,
                funder.into_val(&env),
                BytesN::from_array(&env, &[7; 32]).into_val(&env),
                provider.into_val(&env),
                101u32.into_val(&env),
                AMOUNT.into_val(&env),
                status.into_val(&env),
                NOW.into_val(&env),
                (NOW + 2_592_000).into_val(&env),
                NOW.into_val(&env),
                0u64.into_val(&env),
                0u64.into_val(&env),
                None::<Address>.into_val(&env),
                1_000u32.into_val(&env),
            ];
            let key = DataKey::Voucher(voucher_id);
            env.storage().persistent().set(&key, &old);
            env.storage()
                .persistent()
                .extend_ttl(&key, 500_000, 500_000);
        }
        env.storage().instance().set(&DataKey::NextId, &3u64);
        env.storage()
            .instance()
            .set(&DataKey::OpenEscrow, &(2 * AMOUNT));
        // Last: from here on the address runs the wasm, as it would on a network.
        let hash = env.deployer().upload_contract_wasm(read_wasm(&env));
        env.deployer()
            .update_current_contract(soroban_sdk::ContractExecutable::Wasm(hash));
    });
    env.to_ledger_snapshot_file(var("SCI_SNAPSHOT"));
    println!("wrote {} for {PRACTICE_ID}", var("SCI_SNAPSHOT"));
}

/// Calls a view that returns a struct, as field name to value.
fn read_map(env: &Env, id: &Address, function: &str, args: Vec<Val>) -> Option<Map<Symbol, Val>> {
    env.try_invoke_contract::<Map<Symbol, Val>, soroban_sdk::Error>(
        id,
        &Symbol::new(env, function),
        args,
    )
    .ok()
    .and_then(Result::ok)
}

/// Every field the old code returned is still there with the same value. The
/// new code may return more.
fn assert_fields_kept(env: &Env, what: &str, old: &Map<Symbol, Val>, new: &Map<Symbol, Val>) {
    for (field, value) in old.iter() {
        let kept = new.get(field.clone()).map(|v| v.to_xdr(env));
        assert_eq!(kept, Some(value.to_xdr(env)), "{what}: `{field:?}` changed");
    }
}

/// Upgrades the forked contract to `SCI_WASM`, migrates it, and checks that
/// the settings, every voucher and the escrow balance survived.
#[test]
#[ignore = "needs a ledger snapshot; see docs/developers/upgrade-runbook.md"]
fn upgrade_rehearsal() {
    let mut env = Env::from_ledger_snapshot_file(var("SCI_SNAPSHOT"));
    env.set_config(NO_TEST_SNAPSHOT);
    env.cost_estimate().budget().reset_unlimited();
    env.mock_all_auths();
    let id = Address::from_str(&env, &var("SCI_VOUCHER_ID"));
    let client = VoucherEscrowClient::new(&env, &id);

    // The contract still runs its old code, whose `Config` and `Voucher` may
    // have fewer fields, so these are read as maps rather than as our types.
    let config = read_map(&env, &id, "get_config", vec![&env]).expect("read get_config");
    let admin: Address = config
        .get(Symbol::new(&env, "admin"))
        .expect("get_config has no admin")
        .into_val(&env);
    let next_id = client.next_voucher_id();
    let escrow = client.escrow_summary();
    let schema = client.get_storage_version();
    assert!(escrow.0 <= escrow.1, "escrow is short before the upgrade");
    // `None` is an entry the snapshot does not hold, such as an archived one.
    let before: std::vec::Vec<_> = (1..next_id)
        .map(|n| read_map(&env, &id, "get_voucher", vec![&env, n.into_val(&env)]))
        .collect();

    let hash = env.deployer().upload_contract_wasm(read_wasm(&env));
    client.upgrade(&admin, &hash);
    client.migrate(&admin);

    assert_eq!(client.get_storage_version(), schema + 1);
    let new_config = read_map(&env, &id, "get_config", vec![&env]).expect("read get_config");
    assert_fields_kept(&env, "get_config", &config, &new_config);
    assert_eq!(client.next_voucher_id(), next_id, "voucher counter changed");
    assert_eq!(client.escrow_summary(), escrow, "escrow changed");

    let mut after = std::vec::Vec::new();
    for (n, old) in (1..next_id).zip(&before) {
        let new = read_map(&env, &id, "get_voucher", vec![&env, n.into_val(&env)]);
        match (old, &new) {
            (Some(old), Some(new)) => {
                assert_fields_kept(&env, &format!("voucher {n}"), old, new);
                after.push(Some(client.get_voucher(&n)));
            }
            (None, None) => after.push(None),
            (Some(_), None) => panic!("voucher {n} cannot be read after the upgrade"),
            (None, Some(_)) => panic!("voucher {n} could not be read before the upgrade"),
        }
    }

    let open: i128 = after
        .iter()
        .flatten()
        .filter(|v| !matches!(v.status, VoucherStatus::Settled | VoucherStatus::Refunded))
        .map(|v| v.amount)
        .sum();
    let unread = after.iter().filter(|v| v.is_none()).count();
    println!(
        "{} vouchers read, {unread} not in the snapshot; open vouchers hold {open}, escrow records {}",
        after.len() - unread,
        escrow.0,
    );
    for v in after.iter().flatten() {
        if v.status == VoucherStatus::Disputed && v.disputed_at == 0 {
            println!(
                "WARNING: voucher {} is disputed with no dispute time, so anyone can refund it",
                v.id
            );
        }
    }
}
