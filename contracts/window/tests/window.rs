// contracts/window/tests/window.rs

use std::panic::{catch_unwind, AssertUnwindSafe};

use proptest::{prelude::*, test_runner::TestCaseError};
use sameshare_window::{Current, Error, Gate, Position, RedemptionWindow, RedemptionWindowClient, Terms, Window, DUST};
use soroban_sdk::{
    contract, contractimpl, contracttype,
    testutils::{Address as _, EnvTestConfig, IssuerFlags, Ledger as _, MockAuth, MockAuthInvoke, MuxedAddress as _},
    token::{StellarAssetClient, TokenClient},
    xdr::{ContractEventBody, ContractEventType, ContractEventV0, Int128Parts, ScErrorType, ScSymbol, ScVal},
    Address, Env, IntoVal, MuxedAddress,
};

const UNIT: i128 = 10_000_000;
const NOW: u64 = 10;
const FIRST_CUTOFF: u64 = 1_000;
const PERIOD: u64 = 60;
const GRACE: u64 = 9;
const FULL_GATE: u32 = 10_000;

#[contracttype]
enum ShareKey {
    Balance(Address),
    Supply,
}

#[contract]
struct MockShare;

#[contractimpl]
impl MockShare {
    // Fixture-only mint. Transfers and burns still require the source's authorization.
    pub fn mint(env: Env, to: Address, amount: i128) {
        assert!(amount >= 0);
        let balance = Self::balance(env.clone(), to.clone());
        let supply = Self::total_supply(env.clone());
        let storage = env.storage().instance();
        storage.set(&ShareKey::Balance(to), &(balance + amount));
        storage.set(&ShareKey::Supply, &(supply + amount));
    }

    pub fn balance(env: Env, owner: Address) -> i128 {
        env.storage()
            .instance()
            .get(&ShareKey::Balance(owner))
            .unwrap_or(0)
    }

    pub fn transfer(env: Env, from: Address, to: MuxedAddress, amount: i128) {
        from.require_auth();
        let from_balance = Self::balance(env.clone(), from.clone());
        assert!(amount >= 0 && amount <= from_balance);
        let storage = env.storage().instance();
        storage.set(&ShareKey::Balance(from), &(from_balance - amount));

        let recipient = to.address();
        let to_balance = Self::balance(env.clone(), recipient.clone());
        storage.set(&ShareKey::Balance(recipient), &(to_balance + amount));
    }

    pub fn burn(env: Env, from: Address, amount: i128) {
        from.require_auth();
        let balance = Self::balance(env.clone(), from.clone());
        let supply = Self::total_supply(env.clone());
        assert!(amount >= 0 && amount <= balance && amount <= supply);
        let storage = env.storage().instance();
        storage.set(&ShareKey::Balance(from), &(balance - amount));
        storage.set(&ShareKey::Supply, &(supply - amount));
    }

    pub fn total_supply(env: Env) -> i128 {
        env.storage().instance().get(&ShareKey::Supply).unwrap_or(0)
    }
}

fn test_env() -> Env {
    let env = Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
        ..Default::default()
    });
    env.cost_estimate().budget().reset_unlimited();
    env.ledger().set_timestamp(NOW);
    env
}

fn plain(address: &Address) -> MuxedAddress {
    MuxedAddress::from(address.clone())
}

/// Terms with the widest band, for tests that are not about the price band.
fn terms(period: u64, grace: u64, gate_bps: u32, first_cutoff: u64) -> Terms {
    Terms { period, grace, gate: Gate::Supply(gate_bps), band_bps: 1_000_000, start_price: UNIT, first_cutoff }
}

struct Fixture {
    env: Env,
    manager: Address,
    share: Address,
    cash: Address,
    pool: Address,
}

impl Fixture {
    fn new(gate_bps: u32) -> Self {
        let env = test_env();
        env.mock_all_auths();
        Self::register(env, gate_bps)
    }

    fn register(env: Env, gate_bps: u32) -> Self {
        let manager = Address::generate(&env);
        let share = env.register(MockShare, ());
        let cash = env
            .register_stellar_asset_contract_v2(manager.clone())
            .address();
        let pool = env.register(
            RedemptionWindow,
            (&manager, &share, &cash, terms(PERIOD, GRACE, gate_bps, FIRST_CUTOFF)),
        );
        Self {
            env,
            manager,
            share,
            cash,
            pool,
        }
    }

    fn client(&self) -> RedemptionWindowClient<'_> {
        RedemptionWindowClient::new(&self.env, &self.pool)
    }

    fn shares(&self) -> MockShareClient<'_> {
        MockShareClient::new(&self.env, &self.share)
    }

    fn cash(&self) -> TokenClient<'_> {
        TokenClient::new(&self.env, &self.cash)
    }

    fn mint_cash(&self, amount: i128) {
        if amount > 0 {
            StellarAssetClient::new(&self.env, &self.cash).mint(&self.manager, &amount);
        }
    }

    fn holder(&self, amount: i128) -> Address {
        let holder = Address::generate(&self.env);
        self.shares().mint(&holder, &amount);
        holder
    }

    fn time(&self, now: u64) {
        self.env.ledger().set_timestamp(now);
    }

    fn settle_at_cutoff(&self, price: i128, offered: i128) -> Window {
        self.time(self.client().current().cutoff);
        self.client().settle(&price, &offered)
    }
}

fn symbol(name: &str) -> ScVal {
    ScVal::Symbol(ScSymbol(name.try_into().expect("valid XDR symbol")))
}

fn i128_val(value: i128) -> ScVal {
    ScVal::I128(Int128Parts {
        hi: (value >> 64) as i64,
        lo: value as u64,
    })
}

fn contract_events(env: &Env) -> Vec<ContractEventV0> {
    env.host()
        .get_events()
        .expect("read host events")
        .0
        .into_iter()
        .filter(|entry| {
            !entry.failed_call && entry.event.type_ == ContractEventType::Contract
        })
        .map(|entry| {
            let ContractEventBody::V0(body) = entry.event.body;
            body
        })
        .collect()
}

fn event_named<'a>(events: &'a [ContractEventV0], name: &str) -> &'a ContractEventV0 {
    let topic = symbol(name);
    let mut matches = events
        .iter()
        .filter(|event| event.topics.first() == Some(&topic));
    let event = matches.next().expect("expected contract event");
    assert!(matches.next().is_none(), "duplicate {name} event");
    event
}

fn event_field<'a>(event: &'a ContractEventV0, name: &str) -> &'a ScVal {
    let ScVal::Map(Some(fields)) = &event.data else {
        panic!("expected event data map");
    };
    let key = symbol(name);
    &fields
        .0
        .iter()
        .find(|entry| entry.key == key)
        .expect("expected event field")
        .val
}

fn payouts(requests: &[i128], order: &[usize], quotes: &[(i128, i128)]) -> Vec<i128> {
    let f = Fixture::new(FULL_GATE);
    f.mint_cash(quotes.iter().map(|&(_, offered)| offered).sum());
    let holders: Vec<_> = requests
        .iter()
        .map(|&shares| plain(&f.holder(shares)))
        .collect();

    for &index in order {
        assert_eq!(f.client().request(&holders[index], &requests[index]), 0);
    }
    for &(price, offered) in quotes {
        f.settle_at_cutoff(price, offered);
    }
    holders
        .iter()
        .map(|holder| f.client().claim(holder))
        .collect()
}

#[test]
fn invariant_1_order_independence() {
    let requests = [8, 12, 20];
    let quotes = [(UNIT, 20)];
    // Each holder gets half their request at exactly one cash unit per share.
    assert_eq!(payouts(&requests, &[0, 1, 2], &quotes), vec![4, 6, 10]);
    assert_eq!(payouts(&requests, &[2, 0, 1], &quotes), vec![4, 6, 10]);
}

#[test]
fn invariant_2_splitting_never_increases_payout() {
    let quotes = [(UNIT, 10)];
    let unsplit = payouts(&[10, 10], &[0, 1], &quotes);
    let split = payouts(&[3, 7, 10], &[2, 1, 0], &quotes);

    assert_eq!(unsplit, vec![5, 5]);
    assert_eq!(split, vec![1, 3, 5]);
    assert!(split[0] + split[1] <= unsplit[0]);
}

#[test]
fn invariant_3_cash_covers_accrued_and_cumulative_payouts() {
    let f = Fixture::new(FULL_GATE);
    let a = f.holder(1);
    let b = f.holder(4);
    f.mint_cash(8);
    f.client().request(&plain(&a), &1);
    f.client().request(&plain(&b), &4);

    assert_eq!(f.settle_at_cutoff(UNIT, 2).filled, 2);
    let pulled = 8 - f.cash().balance(&f.manager);
    let accrued_a = f.client().position(&plain(&a)).accrued;
    let accrued_b = f.client().position(&plain(&b)).accrued;
    assert_eq!(pulled, 2);
    assert_eq!((accrued_a, accrued_b), (0, 1));
    assert_eq!(f.cash().balance(&f.pool), 2);
    assert!(f.cash().balance(&f.pool) >= accrued_a + accrued_b);

    let paid_b = f.client().claim(&plain(&b));
    assert_eq!(paid_b, 1);
    assert_eq!(f.cash().balance(&b), 1);
    assert!(f.cash().balance(&f.pool) >= f.client().position(&plain(&a)).accrued);
    let paid_a = f.client().claim(&plain(&a));
    assert_eq!(paid_a, 0);
    assert_eq!(f.client().claim(&plain(&b)), 0);
    assert!(paid_a + paid_b <= pulled);
    assert_eq!(f.cash().balance(&f.pool), 1);
}

#[test]
fn invariant_4_escrow_covers_open_shares() {
    let f = Fixture::new(FULL_GATE);
    let a = plain(&f.holder(1));
    let b = plain(&f.holder(4));
    f.mint_cash(2);
    f.client().request(&a, &1);
    f.client().request(&b, &4);
    assert_eq!(f.shares().balance(&f.pool), 5);

    assert_eq!(f.settle_at_cutoff(UNIT, 2).filled, 2);
    // The global burn leaves 3 escrowed. The per-position ceilings remove 1 and 2.
    let open_a = f.client().position(&a).shares;
    let open_b = f.client().position(&b).shares;
    assert_eq!((open_a, open_b), (0, 2));
    assert_eq!(f.shares().balance(&f.pool), 3);
    assert!(f.shares().balance(&f.pool) >= open_a + open_b);
    assert_eq!(f.client().current().requested, 3);

    f.client().cancel(&b, &2);
    assert_eq!(f.client().position(&b).shares, 0);
    assert_eq!(f.shares().balance(&b.address()), 2);
    assert_eq!(f.shares().balance(&f.pool), 1);
    assert_eq!(f.client().current().requested, 1);
}

#[test]
fn invariant_5_holders_receive_the_same_fill_ratio_within_rounding() {
    let f = Fixture::new(FULL_GATE);
    let a = plain(&f.holder(13));
    let b = plain(&f.holder(17));
    let (rem_a, rem_b) = (13_i128, 17_i128);
    let price = 13_000_000;
    f.mint_cash(30);
    f.client().request(&a, &rem_a);
    f.client().request(&b, &rem_b);

    let window = f.settle_at_cutoff(price, 30);
    assert_eq!((window.requested, window.filled), (30, 23));
    let paid_a = f.client().claim(&a);
    let paid_b = f.client().claim(&b);
    // At 23/30, the two rounded-down share fills are 9 and 13.
    assert_eq!((paid_a, paid_b), (11, 16));

    // Each payout is below its ideal by less than price/UNIT + 1.
    // The two errors have the same sign, so the larger weighted bound suffices.
    let cross_difference = (paid_a * rem_b - paid_b * rem_a).abs();
    assert!(cross_difference * UNIT < rem_a.max(rem_b) * (price + UNIT));
}

#[test]
fn invariant_6_cutoff_blocks_requests_and_cancels_until_close() {
    let f = Fixture::new(FULL_GATE);
    let holder = plain(&f.holder(10));
    f.time(FIRST_CUTOFF - 1);
    assert_eq!(f.client().request(&holder, &6), 0);
    f.client().cancel(&holder, &1);
    assert!(matches!(
        f.client().try_settle(&UNIT, &0),
        Err(Ok(e)) if e == Error::BeforeCutoff.into()
    ));

    for now in [FIRST_CUTOFF, FIRST_CUTOFF + 1] {
        f.time(now);
        assert!(matches!(
            f.client().try_request(&holder, &1),
            Err(Ok(e)) if e == Error::PastCutoff.into()
        ));
        assert!(matches!(
            f.client().try_cancel(&holder, &1),
            Err(Ok(e)) if e == Error::PastCutoff.into()
        ));
        assert_eq!(f.client().current().requested, 5);
        assert_eq!(f.shares().balance(&f.pool), 5);
    }

    assert_eq!(f.client().settle(&UNIT, &0).filled, 0);
    assert_eq!(f.client().request(&holder, &2), 1);
    f.client().cancel(&holder, &3);
    assert_eq!(f.client().current().requested, 4);
    assert_eq!(f.client().position(&holder).shares, 4);
    assert_eq!(f.shares().balance(&holder.address()), 6);
}

#[test]
fn invariant_7_manager_cannot_withdraw_pool_cash_or_shares() {
    let f = Fixture::new(FULL_GATE);
    let holder = f.holder(10);
    f.mint_cash(10);
    f.client().request(&plain(&holder), &10);
    assert_eq!(f.settle_at_cutoff(UNIT, 4).filled, 4);

    let manager = plain(&f.manager);
    f.env.mock_auths(&[MockAuth {
        address: &f.manager,
        invoke: &MockAuthInvoke {
            contract: &f.cash,
            fn_name: "transfer",
            args: (&f.pool, &manager, 1_i128).into_val(&f.env),
            sub_invokes: &[],
        },
    }]);
    assert!(matches!(
        f.cash().try_transfer(&f.pool, &manager, &1),
        Err(Ok(e)) if !e.is_type(ScErrorType::Contract)
    ));

    f.env.mock_auths(&[MockAuth {
        address: &f.manager,
        invoke: &MockAuthInvoke {
            contract: &f.share,
            fn_name: "transfer",
            args: (&f.pool, &manager, 1_i128).into_val(&f.env),
            sub_invokes: &[],
        },
    }]);
    assert!(matches!(
        f.shares().try_transfer(&f.pool, &manager, &1),
        Err(Ok(e)) if !e.is_type(ScErrorType::Contract)
    ));

    f.env.set_auths(&[]);
    assert_eq!(f.cash().balance(&f.pool), 4);
    assert_eq!(f.shares().balance(&f.pool), 6);
    assert_eq!(f.client().claim(&plain(&holder)), 4);
    assert_eq!(f.cash().balance(&holder), 4);
    assert_eq!(f.cash().balance(&f.manager), 6);
    assert_eq!(f.shares().balance(&f.manager), 0);
    assert_eq!(f.cash().balance(&f.pool), 0);
    assert_eq!(f.shares().balance(&f.pool), 6);
}

#[test]
fn bad_config_rejects_each_invalid_parameter() {
    let f = Fixture::new(FULL_GATE);
    for (period, grace, gate_bps, first_cutoff) in [
        (59, GRACE, FULL_GATE, FIRST_CUTOFF),
        (PERIOD, 0, FULL_GATE, FIRST_CUTOFF),
        (PERIOD, PERIOD / 2 + 1, FULL_GATE, FIRST_CUTOFF),
        (PERIOD, GRACE, 0, FIRST_CUTOFF),
        (PERIOD, GRACE, 10_001, FIRST_CUTOFF),
        (PERIOD, GRACE, FULL_GATE, NOW),
    ] {
        // Native test registration surfaces constructor failure as a host panic.
        let result = catch_unwind(AssertUnwindSafe(|| {
            f.env.register(
                RedemptionWindow,
                (&f.manager, &f.share, &f.cash, terms(period, grace, gate_bps, first_cutoff)),
            )
        }));
        let panic = result.expect_err("invalid constructor parameters were accepted");
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .expect("host panic message");
        let expected = format!("Error(Contract, #{})", Error::BadConfig as u32);
        assert!(message.contains(&expected), "{message}");
    }
}

#[test]
fn constructor_accepts_the_boundary_configuration() {
    let f = Fixture::new(FULL_GATE);
    let address = f.env.register(
        RedemptionWindow,
        (&f.manager, &f.share, &f.cash, terms(60_u64, 1_u64, 1_u32, NOW + 1)),
    );
    let client = RedemptionWindowClient::new(&f.env, &address);
    let config = client.config();
    assert_eq!((config.terms.period, config.terms.grace, config.terms.gate), (60, 1, Gate::Supply(1)));
    assert_eq!(
        client.current(),
        Current {
            index: 0,
            cutoff: NOW + 1,
            requested: 0,
        }
    );
}

#[test]
fn constructor_rejects_one_token_address_for_both_roles() {
    let f = Fixture::new(FULL_GATE);
    let result = catch_unwind(AssertUnwindSafe(|| {
        f.env.register(
            RedemptionWindow,
            (&f.manager, &f.share, &f.share, terms(PERIOD, GRACE, FULL_GATE, FIRST_CUTOFF)),
        )
    }));
    assert!(result.is_err());
}

#[test]
fn bad_amount_not_enough_shares_and_no_such_window() {
    let f = Fixture::new(FULL_GATE);
    let holder = plain(&f.holder(5));
    for amount in [0, -1] {
        assert!(matches!(
            f.client().try_request(&holder, &amount),
            Err(Ok(e)) if e == Error::BadAmount.into()
        ));
    }
    assert_eq!(f.client().request(&holder, &4), 0);
    assert!(matches!(
        f.client().try_cancel(&holder, &-1),
        Err(Ok(e)) if e == Error::BadAmount.into()
    ));
    assert!(matches!(
        f.client().try_cancel(&holder, &5),
        Err(Ok(e)) if e == Error::NotEnoughShares.into()
    ));
    assert!(matches!(
        f.client().try_window(&0),
        Err(Ok(e)) if e == Error::NoSuchWindow.into()
    ));

    f.time(FIRST_CUTOFF);
    for (price, offered) in [(0, 0), (-1, 0), (UNIT, -1)] {
        assert!(matches!(
            f.client().try_settle(&price, &offered),
            Err(Ok(e)) if e == Error::BadAmount.into()
        ));
    }
    assert_eq!(f.client().current().requested, 4);
    assert_eq!(f.client().position(&holder).shares, 4);
    assert_eq!(f.shares().balance(&f.pool), 4);

    let closed = f.client().settle(&UNIT, &0);
    assert_eq!(f.client().window(&0), closed);
    assert!(matches!(
        f.client().try_window(&1),
        Err(Ok(e)) if e == Error::NoSuchWindow.into()
    ));
}

#[test]
fn one_share_rounds_correctly_at_prices_above_and_below_unit() {
    // (price, cash offered, global fill, cash pulled, cash paid)
    let cases = [
        (UNIT / 50, 1, 1, 1, 0),
        (UNIT - 1, 2, 1, 1, 0),
        (UNIT, 1, 1, 1, 1),
        (UNIT + 1, 2, 1, 2, 1),
        (2 * UNIT, 3, 1, 2, 2),
        (UNIT + 1, 1, 0, 0, 0),
        (UNIT, 0, 0, 0, 0),
    ];
    for (price, offered, filled, pulled, paid) in cases {
        let f = Fixture::new(FULL_GATE);
        let holder = f.holder(1);
        let position = plain(&holder);
        f.mint_cash(offered + 3);
        assert_eq!(f.client().request(&position, &1), 0);
        let window = f.settle_at_cutoff(price, offered);

        assert_eq!(window.requested, 1);
        assert_eq!(window.price, price);
        assert_eq!(window.filled, filled);
        assert_eq!(f.shares().total_supply(), 1 - filled);
        assert_eq!(f.client().current().requested, 1 - filled);
        assert_eq!(
            f.client().position(&position),
            Position {
                shares: 1 - filled,
                accrued: paid,
                from_window: 1,
            }
        );
        assert_eq!(f.cash().balance(&f.manager), offered + 3 - pulled);
        assert_eq!(f.client().claim(&position), paid);
        assert_eq!(f.cash().balance(&holder), paid);
        assert_eq!(f.cash().balance(&f.pool), pulled - paid);
    }
}

#[test]
fn a_half_filled_one_unit_position_has_a_share_debit_and_zero_cash() {
    let f = Fixture::new(FULL_GATE);
    let a = plain(&f.holder(1));
    let b = plain(&f.holder(1));
    f.mint_cash(1);
    f.client().request(&a, &1);
    f.client().request(&b, &1);

    let window = f.settle_at_cutoff(UNIT, 1);
    assert_eq!((window.requested, window.filled), (2, 1));
    for holder in [&a, &b] {
        assert_eq!(f.client().position(holder).shares, 0);
        assert_eq!(f.client().claim(holder), 0);
    }
    assert_eq!(f.client().current().requested, 1);
    assert_eq!(f.shares().balance(&f.pool), 1);
    assert_eq!(f.cash().balance(&f.pool), 1);
}

#[test]
fn gate_uses_pre_burn_supply_and_emits_shortfall() {
    let f = Fixture::new(3_333);
    let holder = plain(&f.holder(100_000_007));
    f.mint_cash(54_664_402);
    f.client().request(&holder, &80_000_000);

    // floor(100_000_007 * 3333 / 10000) = 33_330_002, of which 32_000_000 can be filled.
    let first = f.settle_at_cutoff(UNIT, 32_000_000);
    let events = contract_events(&f.env);
    assert_eq!((first.requested, first.filled, first.promised), (80_000_000, 32_000_000, 33_330_002));
    assert!(first.short);
    assert!(!first.lapsed);
    assert_eq!(f.client().window(&0), first);
    let closed = event_named(&events, "closed");
    assert_eq!(closed.topics.get(1), Some(&ScVal::U32(0)));
    assert_eq!(event_field(closed, "promised"), &i128_val(33_330_002));
    assert_eq!(event_field(closed, "short"), &ScVal::Bool(true));

    // The new supply is 68_000_007, and floor(68_000_007 * 3333 / 10000) = 22_664_402.
    let second = f.settle_at_cutoff(UNIT, 22_664_402);
    let events = contract_events(&f.env);
    assert_eq!((second.requested, second.filled, second.promised), (48_000_000, 22_664_402, 22_664_402));
    assert!(!second.short);
    assert_eq!(f.client().window(&1), second);
    let closed = event_named(&events, "closed");
    assert_eq!(closed.topics.get(1), Some(&ScVal::U32(1)));
    assert_eq!(event_field(closed, "short"), &ScVal::Bool(false));
    assert_eq!(f.shares().total_supply(), 45_335_605);
    assert_eq!(f.client().claim(&holder), 54_664_402);
}

/// A pool whose share is a Stellar asset: no `total_supply`, so only a gate in shares works.
fn pool_for_stellar_asset(f: &Fixture, gate: Gate) -> (Address, RedemptionWindowClient<'_>) {
    let share = f.env.register_stellar_asset_contract_v2(Address::generate(&f.env)).address();
    let terms = Terms { gate, ..terms(PERIOD, GRACE, FULL_GATE, FIRST_CUTOFF) };
    let pool = f.env.register(RedemptionWindow, (&f.manager, &share, &f.cash, terms));
    (share, RedemptionWindowClient::new(&f.env, &pool))
}

#[test]
fn a_stellar_asset_can_be_the_share_when_the_gate_is_in_shares() {
    let f = Fixture::new(FULL_GATE);
    let (share, pool) = pool_for_stellar_asset(&f, Gate::Shares(6 * UNIT));
    let holder = Address::generate(&f.env);
    StellarAssetClient::new(&f.env, &share).mint(&holder, &(10 * UNIT));
    f.mint_cash(4 * UNIT);
    pool.request(&plain(&holder), &(10 * UNIT));

    f.time(FIRST_CUTOFF);
    let window = pool.settle(&UNIT, &(4 * UNIT));
    assert_eq!((window.filled, window.promised, window.short), (4 * UNIT, 6 * UNIT, true));
    assert_eq!(pool.claim(&plain(&holder)), 4 * UNIT);

    // The manager goes silent: the rest still comes back with one cancel.
    f.time(pool.current().cutoff + GRACE);
    pool.cancel(&plain(&holder), &(6 * UNIT));
    let shares = TokenClient::new(&f.env, &share);
    assert_eq!((shares.balance(&holder), shares.balance(&pool.address)), (6 * UNIT, 0));
}

#[test]
fn the_promise_is_never_more_than_was_requested() {
    let f = Fixture::new(FULL_GATE);
    let (share, pool) = pool_for_stellar_asset(&f, Gate::Shares(6 * UNIT));
    let holder = Address::generate(&f.env);
    StellarAssetClient::new(&f.env, &share).mint(&holder, &(4 * UNIT));
    f.mint_cash(4 * UNIT);
    pool.request(&plain(&holder), &(4 * UNIT));

    f.time(FIRST_CUTOFF);
    let window = pool.settle(&UNIT, &(4 * UNIT));
    assert_eq!((window.filled, window.promised, window.short), (4 * UNIT, 4 * UNIT, false));
}

/// A known limit: whoever issues a revocable share can freeze the escrow, and undo it.
#[test]
fn an_issuer_that_revokes_the_pool_freezes_the_escrow_until_it_approves_again() {
    let f = Fixture::new(FULL_GATE);
    let asset = f.env.register_stellar_asset_contract_v2(Address::generate(&f.env));
    asset.issuer().set_flag(IssuerFlags::RevocableFlag);
    let share = asset.address();
    let issuer = StellarAssetClient::new(&f.env, &share);
    let terms = Terms { gate: Gate::Shares(UNIT), ..terms(PERIOD, GRACE, FULL_GATE, FIRST_CUTOFF) };
    let pool = f.env.register(RedemptionWindow, (&f.manager, &share, &f.cash, terms));
    let client = RedemptionWindowClient::new(&f.env, &pool);
    let holder = Address::generate(&f.env);
    issuer.mint(&holder, &UNIT);
    client.request(&plain(&holder), &UNIT);

    issuer.set_authorized(&pool, &false);
    assert!(client.try_cancel(&plain(&holder), &UNIT).is_err());
    issuer.set_authorized(&pool, &true);
    client.cancel(&plain(&holder), &UNIT);
    assert_eq!(TokenClient::new(&f.env, &share).balance(&holder), UNIT);
}

#[test]
fn a_gate_that_cannot_work_is_refused_at_deployment() {
    let f = Fixture::new(FULL_GATE);
    for gate in [Gate::Supply(500), Gate::Shares(0), Gate::Shares(-1)] {
        assert!(catch_unwind(AssertUnwindSafe(|| pool_for_stellar_asset(&f, gate))).is_err());
    }
    let (_, pool) = pool_for_stellar_asset(&f, Gate::Shares(1));
    assert_eq!(pool.config().terms.gate, Gate::Shares(1));
}

#[test]
fn rounding_dust_is_not_a_broken_promise() {
    // Three requests of one unit, one unit filled: every position rounds down to
    // nothing, yet two units stay in the queue.
    let f = Fixture::new(FULL_GATE);
    f.mint_cash(1);
    for _ in 0..3 {
        f.client().request(&plain(&f.holder(1)), &1);
    }
    f.settle_at_cutoff(UNIT, 1);
    f.time(f.client().current().cutoff + GRACE);
    let window = f.client().lapse();
    assert_eq!((window.requested, window.promised, window.short), (2, 2, false));

    // Anything beyond the dust is on the record, whether settled or lapsed.
    for (missing, short) in [(DUST, false), (DUST + 1, true)] {
        let f = Fixture::new(FULL_GATE);
        f.mint_cash(UNIT);
        f.client().request(&plain(&f.holder(UNIT)), &UNIT);
        assert_eq!(f.settle_at_cutoff(UNIT, UNIT - missing).short, short);
        f.time(f.client().current().cutoff + GRACE);
        assert_eq!(f.client().lapse().short, short);
    }
}

#[test]
fn lapse_at_grace_boundary_reopens_cancellation_without_auth() {
    let f = Fixture::new(FULL_GATE);
    let holder = f.holder(9);
    let position = plain(&holder);
    f.mint_cash(15);
    f.client().request(&position, &7);
    f.env.set_auths(&[]);

    f.time(FIRST_CUTOFF + GRACE - 1);
    assert!(matches!(
        f.client().try_lapse(),
        Err(Ok(e)) if e == Error::GraceNotOver.into()
    ));
    assert_eq!(f.client().current().index, 0);

    f.time(FIRST_CUTOFF + GRACE);
    let lapsed = f.client().lapse();
    assert!(lapsed.lapsed);
    assert_eq!((lapsed.requested, lapsed.filled, lapsed.cutoff), (7, 0, FIRST_CUTOFF));
    assert_eq!(f.client().window(&0), lapsed);
    assert_eq!(
        f.client().current(),
        Current {
            index: 1,
            cutoff: FIRST_CUTOFF + PERIOD,
            requested: 7,
        }
    );
    assert_eq!(f.client().claim(&position), 0);
    assert_eq!(f.cash().balance(&f.manager), 15);
    assert_eq!(f.cash().balance(&f.pool), 0);
    assert_eq!(f.shares().total_supply(), 9);

    f.env.mock_all_auths();
    f.client().cancel(&position, &7);
    assert_eq!(f.client().current().requested, 0);
    assert_eq!(f.shares().balance(&holder), 9);
    assert_eq!(f.shares().balance(&f.pool), 0);
}

#[test]
fn late_closes_preserve_the_original_cutoff_grid() {
    let f = Fixture::new(FULL_GATE);
    let holder = plain(&f.holder(7));
    f.client().request(&holder, &5);

    // Elapsed times hit a grid point, just after one, and just before one.
    for (index, now, next_cutoff) in [
        (0, FIRST_CUTOFF + 50_000 * PERIOD, FIRST_CUTOFF + 50_001 * PERIOD),
        (1, FIRST_CUTOFF + 50_010 * PERIOD + 1, FIRST_CUTOFF + 50_011 * PERIOD),
        (2, FIRST_CUTOFF + 50_021 * PERIOD - 1, FIRST_CUTOFF + 50_022 * PERIOD),
    ] {
        let previous = f.client().current();
        f.time(now);
        let closed = if index == 1 {
            f.client().lapse()
        } else {
            f.client().settle(&UNIT, &0)
        };
        assert_eq!(closed.cutoff, previous.cutoff);
        assert_eq!(closed.filled, 0);
        assert_eq!(
            f.client().current(),
            Current {
                index: index + 1,
                cutoff: next_cutoff,
                requested: 5,
            }
        );
        assert!(next_cutoff > now);
    }

    assert_eq!(f.client().request(&holder, &2), 3);
    assert_eq!(f.client().current().requested, 7);
}

fn holder_26_windows_behind() -> (Fixture, MuxedAddress) {
    let f = Fixture::new(FULL_GATE);
    let holder = plain(&f.holder(32));
    f.mint_cash(26);
    assert_eq!(f.client().request(&holder, &30), 0);
    for index in 0..26 {
        let window = f.settle_at_cutoff(UNIT, 1);
        assert_eq!(window.cutoff, FIRST_CUTOFF + u64::try_from(index).unwrap() * PERIOD);
        assert_eq!((window.requested, window.filled), (30 - index, 1));
    }
    assert_eq!(f.client().current().index, 26);
    assert_eq!(f.client().current().requested, 4);
    (f, holder)
}

#[test]
fn too_far_behind_request_fails_and_two_claims_catch_up() {
    let (f, holder) = holder_26_windows_behind();
    assert!(matches!(
        f.client().try_request(&holder, &2),
        Err(Ok(e)) if e == Error::TooFarBehind.into()
    ));
    assert_eq!(f.shares().balance(&holder.address()), 2);
    assert_eq!(f.client().current().requested, 4);

    assert_eq!(f.client().claim(&holder), 24);
    assert_eq!(f.cash().balance(&holder.address()), 24);
    assert_eq!(f.cash().balance(&f.pool), 2);
    assert_eq!(f.client().claim(&holder), 2);
    assert_eq!(f.cash().balance(&holder.address()), 26);
    assert_eq!(f.cash().balance(&f.pool), 0);

    assert_eq!(f.client().request(&holder, &2), 26);
    assert_eq!(
        f.client().position(&holder),
        Position {
            shares: 6,
            accrued: 0,
            from_window: 26,
        }
    );
}

#[test]
fn position_view_applies_at_most_24_windows_and_says_so() {
    let (f, holder) = holder_26_windows_behind();
    let expected = Position {
        shares: 6,
        accrued: 24,
        from_window: 24,
    };
    assert_eq!(f.client().position(&holder), expected);
    assert_eq!(f.client().position(&holder), expected);
    assert_eq!(f.cash().balance(&holder.address()), 0);
}

#[test]
fn cancel_needs_a_claim_first_after_26_windows() {
    let (f, holder) = holder_26_windows_behind();
    assert!(matches!(
        f.client().try_cancel(&holder, &4),
        Err(Ok(e)) if e == Error::TooFarBehind.into()
    ));
    assert_eq!(f.client().claim(&holder), 24);
    f.client().cancel(&holder, &4);
    assert_eq!(f.shares().balance(&holder.address()), 6);
    assert_eq!(f.shares().balance(&f.pool), 0);
    assert_eq!(f.client().current().requested, 0);
    assert_eq!(
        f.client().position(&holder),
        Position {
            shares: 0,
            accrued: 2,
            from_window: 26,
        }
    );
}

#[test]
fn muxed_contract_subaccounts_are_separate_and_cash_events_carry_each_id() {
    let f = Fixture::new(FULL_GATE);
    let broker = f.holder(21);
    let a = MuxedAddress::new(&broker, 0);
    let b = MuxedAddress::new(&broker, u64::MAX);
    let bare = plain(&broker);
    assert_eq!(a.address(), broker);
    assert_eq!(b.address(), broker);
    assert_eq!((a.id(), b.id(), bare.id()), (Some(0), Some(u64::MAX), None));

    f.mint_cash(19);
    f.client().request(&a, &7);
    f.client().request(&b, &11);
    f.client().request(&bare, &3);
    f.client().cancel(&a, &2);
    for (holder, expected) in [(&a, 5), (&b, 11), (&bare, 3)] {
        assert_eq!(f.client().position(holder).shares, expected);
    }
    assert_eq!(f.settle_at_cutoff(UNIT, 19).filled, 19);

    f.env.set_auths(&[]);
    for (holder, id, amount, balance) in [(&a, 0, 5, 5), (&b, u64::MAX, 11, 16)] {
            assert_eq!(f.client().claim(holder), amount);
        let events = contract_events(&f.env);
        assert_eq!(f.cash().balance(&broker), balance);
        assert_eq!(f.client().position(holder).accrued, 0);
        assert_eq!(f.client().position(&bare).accrued, 3);

        let transfer = event_named(&events, "transfer");
        assert_eq!(event_field(transfer, "amount"), &i128_val(amount));
        assert_eq!(event_field(transfer, "to_muxed_id"), &ScVal::U64(id));

        let paid = event_named(&events, "paid");
        assert_eq!(event_field(paid, "cash"), &i128_val(amount));
        assert_eq!(event_field(paid, "sub_id"), &ScVal::U64(id));

        if id == 0 {
            assert_eq!(f.client().position(&b).accrued, 11);
        }
    }
    assert_eq!(f.client().claim(&bare), 3);
    assert_eq!(f.client().claim(&a), 0);
    assert_eq!(f.client().claim(&b), 0);
    assert_eq!(f.cash().balance(&broker), 19);
    assert_eq!(f.cash().balance(&f.pool), 0);
}

#[test]
fn only_manager_authorization_can_settle() {
    let f = Fixture::register(test_env(), FULL_GATE);
    let owner = f.holder(6);
    let holder = plain(&owner);
    let escrow = plain(&f.pool);

    f.env.mock_auths(&[MockAuth {
        address: &f.manager,
        invoke: &MockAuthInvoke {
            contract: &f.cash,
            fn_name: "mint",
            args: (&f.manager, 10_i128).into_val(&f.env),
            sub_invokes: &[],
        },
    }]);
    f.mint_cash(10);

    f.env.mock_auths(&[MockAuth {
        address: &owner,
        invoke: &MockAuthInvoke {
            contract: &f.pool,
            fn_name: "request",
            args: (&holder, 6_i128).into_val(&f.env),
            sub_invokes: &[MockAuthInvoke {
                contract: &f.share,
                fn_name: "transfer",
                args: (&owner, &escrow, 6_i128).into_val(&f.env),
                sub_invokes: &[],
            }],
        },
    }]);
    assert_eq!(f.client().request(&holder, &6), 0);
    f.time(FIRST_CUTOFF);

    f.env.mock_auths(&[MockAuth {
        address: &owner,
        invoke: &MockAuthInvoke {
            contract: &f.pool,
            fn_name: "settle",
            args: (UNIT, 4_i128).into_val(&f.env),
            sub_invokes: &[],
        },
    }]);
    assert!(matches!(f.client().try_settle(&UNIT, &4), Err(Ok(e)) if !e.is_type(ScErrorType::Contract)));
    assert_eq!(
        f.client().current(),
        Current {
            index: 0,
            cutoff: FIRST_CUTOFF,
            requested: 6,
        }
    );
    assert_eq!(f.cash().balance(&f.manager), 10);
    assert_eq!(f.shares().balance(&f.pool), 6);

    f.env.mock_auths(&[MockAuth {
        address: &f.manager,
        invoke: &MockAuthInvoke {
            contract: &f.pool,
            fn_name: "settle",
            args: (UNIT, 4_i128).into_val(&f.env),
            sub_invokes: &[MockAuthInvoke {
                contract: &f.cash,
                fn_name: "transfer",
                args: (&f.manager, &escrow, 4_i128).into_val(&f.env),
                sub_invokes: &[],
            }],
        },
    }]);
    let window = f.client().settle(&UNIT, &4);
    assert_eq!((window.requested, window.filled), (6, 4));
    assert_eq!(f.client().current().index, 1);
    assert_eq!(f.cash().balance(&f.manager), 6);
    assert_eq!(f.cash().balance(&f.pool), 4);
    assert_eq!(f.shares().balance(&f.pool), 2);
}

struct ModelPosition {
    holder: MuxedAddress,
    shares: i128,
    accrued: i128,
    paid: i128,
}

struct Model {
    positions: Vec<ModelPosition>,
    requested: i128,
    escrow: i128,
    pulled: i128,
    manager_start: i128,
}

impl Model {
    fn new(f: &Fixture, holders: usize, manager_start: i128) -> Self {
        Self {
            positions: (0..holders)
                .map(|_| ModelPosition {
                    holder: plain(&f.holder(1_000)),
                    shares: 0,
                    accrued: 0,
                    paid: 0,
                })
                .collect(),
            requested: 0,
            escrow: 0,
            pulled: 0,
            manager_start,
        }
    }

    fn request(&mut self, f: &Fixture, index: usize, amount: i128) {
        let position = &mut self.positions[index];
        f.client().request(&position.holder, &amount);
        position.shares += amount;
        self.requested += amount;
        self.escrow += amount;
    }

    fn cancel(&mut self, f: &Fixture, index: usize, amount: i128) {
        let position = &mut self.positions[index];
        let returned = amount.min(position.shares);
        if returned > 0 {
            f.client().cancel(&position.holder, &returned);
            position.shares -= returned;
            self.requested -= returned;
            self.escrow -= returned;
        }
    }

    fn settle(&mut self, f: &Fixture, price: i128, offered: i128) -> Result<(), TestCaseError> {
        let requested = self.requested;
        let filled = requested.min(offered * UNIT / price);
        let settled = f.settle_at_cutoff(price, offered);
        prop_assert_eq!(
            (settled.requested, settled.filled, settled.price),
            (requested, filled, price)
        );
        if requested > 0 {
            for position in &mut self.positions {
                let numerator = position.shares * filled;
                let sold = numerator / requested;
                position.shares -= sold + i128::from(numerator % requested != 0);
                position.accrued += sold * price / UNIT;
            }
        }

        self.pulled += (filled * price + UNIT - 1) / UNIT;
        self.escrow -= filled;
        self.requested -= filled;
        Ok(())
    }

    fn claim(&mut self, f: &Fixture, index: usize) -> Result<(), TestCaseError> {
        let position = &mut self.positions[index];
        let paid = f.client().claim(&position.holder);
        prop_assert_eq!(paid, position.accrued);
        position.paid += paid;
        position.accrued = 0;
        Ok(())
    }

    fn check(&self, f: &Fixture) -> Result<(), TestCaseError> {
        let mut accrued = 0;
        let mut open = 0;
        let mut paid = 0;
        for expected in &self.positions {
            let actual = f.client().position(&expected.holder);
            let balance = f.cash().balance(&expected.holder.address());
            prop_assert_eq!(actual.shares, expected.shares);
            prop_assert_eq!(actual.accrued, expected.accrued);
            prop_assert_eq!(balance, expected.paid);
            accrued += actual.accrued;
            open += actual.shares;
            paid += balance;
        }

        let pool_cash = f.cash().balance(&f.pool);
        let pulled = self.manager_start - f.cash().balance(&f.manager);
        let escrow = f.shares().balance(&f.pool);
        prop_assert_eq!(pulled, self.pulled);
        prop_assert_eq!(pool_cash, pulled - paid);
        prop_assert_eq!(escrow, self.escrow);
        prop_assert_eq!(f.client().current().requested, self.requested);
        prop_assert!(paid <= pulled);
        prop_assert!(pool_cash >= accrued);
        prop_assert!(escrow >= open);
        Ok(())
    }
}

fn quote() -> impl Strategy<Value = (i128, i128)> {
    (
        prop_oneof![Just(UNIT / 50), Just(UNIT), (UNIT / 2)..=(2 * UNIT)],
        prop_oneof![Just(0_i128), 1_i128..=120],
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn invariants_3_and_4_hold_after_every_randomized_step(
        initial in prop::collection::vec(1_i128..=30, 2..6),
        rounds in prop::collection::vec(
            (
                prop::collection::vec((any::<u8>(), any::<bool>(), 1_i128..=20), 1..5),
                quote(),
                prop::collection::vec(any::<u8>(), 0..4),
            ),
            3..6,
        ),
    ) {
        let f = Fixture::new(FULL_GATE);
        let manager_start = rounds.iter().map(|(_, (_, offered), _)| *offered).sum();
        f.mint_cash(manager_start);
        let mut model = Model::new(&f, initial.len(), manager_start);
        model.check(&f)?;

        for (index, &amount) in initial.iter().enumerate() {
            model.request(&f, index, amount);
            model.check(&f)?;
        }
        for (actions, (price, offered), claims) in rounds {
            for (selector, request, amount) in actions {
                let index = usize::from(selector) % initial.len();
                if request {
                    model.request(&f, index, amount);
                } else {
                    model.cancel(&f, index, amount);
                }
                model.check(&f)?;
            }
            model.settle(&f, price, offered)?;
            model.check(&f)?;
            for selector in claims {
                model.claim(&f, usize::from(selector) % initial.len())?;
                model.check(&f)?;
            }
        }
        for index in 0..initial.len() {
            model.claim(&f, index)?;
            model.check(&f)?;
        }
    }

    #[test]
    fn invariants_1_and_2_hold_for_random_orders_and_splits(
        pieces in prop::collection::vec(1_i128..=35, 2..5),
        others in prop::collection::vec((1_i128..=55, any::<u16>()), 1..4),
        rank in any::<u16>(),
        quotes in prop::collection::vec(quote(), 1..4),
    ) {
        let mut requests = vec![pieces.iter().sum()];
        requests.extend(others.iter().map(|&(shares, _)| shares));
        let mut ranks = vec![rank];
        ranks.extend(others.iter().map(|&(_, key)| key));

        let canonical: Vec<_> = (0..requests.len()).collect();
        let mut permuted = canonical.clone();
        permuted.sort_by_key(|&index| (ranks[index], index));
        if permuted == canonical {
            permuted.rotate_left(1);
        }
        let unsplit = payouts(&requests, &canonical, &quotes);
        prop_assert_eq!(&payouts(&requests, &permuted, &quotes), &unsplit);

        let mut split_requests = pieces.clone();
        split_requests.extend_from_slice(&requests[1..]);
        let split_order: Vec<_> = (0..split_requests.len()).rev().collect();
        let split = payouts(&split_requests, &split_order, &quotes);
        prop_assert!(split[..pieces.len()].iter().sum::<i128>() <= unsplit[0]);
        prop_assert_eq!(&split[pieces.len()..], &unsplit[1..]);
    }
}

fn pool_with_band(f: &Fixture, band_bps: u32, start_price: i128) -> RedemptionWindowClient<'_> {
    let terms = Terms { band_bps, start_price, ..terms(PERIOD, GRACE, FULL_GATE, FIRST_CUTOFF) };
    let id = f.env.register(RedemptionWindow, (&f.manager, &f.share, &f.cash, terms));
    RedemptionWindowClient::new(&f.env, &id)
}

#[test]
fn invariant_8_price_stays_within_the_band_of_the_last_settled_price() {
    let f = Fixture::new(FULL_GATE);
    let pool = pool_with_band(&f, 2_500, 1_000);
    let holder = plain(&f.holder(UNIT * 10));
    f.mint_cash(1_000_000);
    pool.request(&holder, &(UNIT * 10));
    f.time(FIRST_CUTOFF);
    // 1000 / 1.25 = 800 and 1000 * 1.25 = 1250.
    for price in [799, 1_251] {
        assert!(matches!(
            pool.try_settle(&price, &1_000),
            Err(Ok(e)) if e == Error::PriceOutOfBand.into()
        ));
    }
    assert_eq!(pool.settle(&800, &800).filled, UNIT);
    f.time(pool.current().cutoff);
    // The band now follows 800: 640 to 1000.
    for price in [639, 1_001] {
        assert!(matches!(
            pool.try_settle(&price, &1_000),
            Err(Ok(e)) if e == Error::PriceOutOfBand.into()
        ));
    }
    assert_eq!(pool.settle(&1_000, &1_000).filled, UNIT);
}

#[test]
fn a_lapse_keeps_the_last_price() {
    let f = Fixture::new(FULL_GATE);
    let pool = pool_with_band(&f, 2_500, 1_000);
    f.time(FIRST_CUTOFF + GRACE);
    pool.lapse();
    f.time(pool.current().cutoff);
    assert!(pool.try_settle(&799, &0).is_err());
    assert_eq!(pool.settle(&800, &0).price, 800);
}

#[test]
fn band_and_start_price_are_validated() {
    let f = Fixture::new(FULL_GATE);
    for (band, start) in [(0, 1), (1_000_001, 1), (1, 0), (1, -1)] {
        assert!(catch_unwind(AssertUnwindSafe(|| pool_with_band(&f, band, start))).is_err());
    }
    for (band, start) in [(1, 1), (1_000_000, 1)] {
        assert_eq!(pool_with_band(&f, band, start).config().terms.band_bps, band);
    }
}

#[test]
fn invariant_9_one_cancel_frees_shares_from_a_silent_manager() {
    let f = Fixture::new(FULL_GATE);
    let holder = plain(&f.holder(10 * UNIT));
    f.client().request(&holder, &(10 * UNIT));
    f.time(FIRST_CUTOFF + GRACE - 1);
    assert!(matches!(
        f.client().try_cancel(&holder, &(10 * UNIT)),
        Err(Ok(e)) if e == Error::PastCutoff.into()
    ));
    f.time(FIRST_CUTOFF + GRACE);
    f.client().cancel(&holder, &(10 * UNIT));
    assert_eq!(f.shares().balance(&holder.address()), 10 * UNIT);
    assert_eq!(f.shares().balance(&f.pool), 0);
    let skipped = f.client().window(&0);
    assert!(skipped.lapsed && skipped.short);
    assert_eq!(
        f.client().current(),
        Current { index: 1, cutoff: FIRST_CUTOFF + PERIOD, requested: 0 }
    );
}

#[test]
fn invariant_10_the_next_window_is_open_for_more_than_half_a_period() {
    // Closed 29 s late the next grid point is 31 s away; closed 30 s late it would
    // be exactly half a period, so the window moves to the point after it.
    for (late, open_for) in [(0, 60), (29, 31), (30, 90), (59, 61), (60, 60), (90, 90)] {
        let f = Fixture::new(FULL_GATE);
        f.time(FIRST_CUTOFF + late);
        f.client().settle(&UNIT, &0);
        assert_eq!(f.client().current().cutoff, FIRST_CUTOFF + late + open_for);
    }
}
