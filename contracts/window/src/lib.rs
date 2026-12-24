#![no_std]
//! Redemption windows where nobody gains by being first.
//!
//! Requests are collected until a cutoff, then every request is filled at the
//! same ratio and one price. What is not filled rolls into the next window.
//! See `docs/SPEC.md` for the accounting rules and invariants.

mod math;
mod storage;

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, panic_with_error,
    token::TokenClient, Address, Env, IntoVal, MuxedAddress, Symbol, Val, Vec,
};

pub use storage::Config;
use storage::State;

/// Fixed-point scale of `price`: cash units per `UNIT` share units.
pub const UNIT: i128 = 10_000_000;
/// Most settled windows one call walks through, to stay inside the ledger footprint.
pub const MAX_WALK: u32 = 24;
/// Rounding can leave a few share units queued that belong to nobody. Missing
/// the promise by this much or less is not recorded as `short`.
pub const DUST: i128 = UNIT / 1_000;
const BPS: i128 = 10_000;
const MAX_BAND_BPS: u32 = 1_000_000;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    BadConfig = 1,
    BadAmount = 2,
    PastCutoff = 3,
    BeforeCutoff = 4,
    GraceNotOver = 5,
    NotEnoughShares = 6,
    /// The position is more than `MAX_WALK` windows behind: call `claim` first.
    TooFarBehind = 7,
    NoSuchWindow = 8,
    PriceOutOfBand = 9,
}

/// How much the manager promises to redeem per window.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Gate {
    /// Basis points of the outstanding supply. The share must have a
    /// `total_supply` function, which SEP-41 and Stellar assets leave out.
    Supply(u32),
    /// A fixed number of shares. Works with every share token.
    Shares(i128),
}

/// The rules of the pool, fixed at deployment.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Terms {
    /// Seconds between cutoffs.
    pub period: u64,
    /// Seconds the manager has to settle after a cutoff, at most half a period.
    pub grace: u64,
    pub gate: Gate,
    /// How far one settlement may move the price from the previous one.
    pub band_bps: u32,
    pub start_price: i128,
    pub first_cutoff: u64,
}

/// A window after it was settled or lapsed.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Window {
    pub requested: i128,
    pub filled: i128,
    pub price: i128,
    /// Shares the gate promised to fill.
    pub promised: i128,
    /// True when the manager filled less than `promised`.
    pub short: bool,
    pub lapsed: bool,
    pub cutoff: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Position {
    /// Shares still waiting to be redeemed.
    pub shares: i128,
    /// Cash ready to be claimed.
    pub accrued: i128,
    /// First window not yet applied to this position.
    pub from_window: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Current {
    pub index: u32,
    pub cutoff: u64,
    pub requested: i128,
}

#[contractevent]
pub struct Requested {
    #[topic]
    pub holder: Address,
    pub sub_id: Option<u64>,
    pub window: u32,
    pub shares: i128,
}

#[contractevent]
pub struct Cancelled {
    #[topic]
    pub holder: Address,
    pub sub_id: Option<u64>,
    pub window: u32,
    pub shares: i128,
}

#[contractevent]
pub struct Closed {
    #[topic]
    pub window: u32,
    pub requested: i128,
    pub filled: i128,
    pub price: i128,
    pub promised: i128,
    pub short: bool,
    pub lapsed: bool,
}

#[contractevent]
pub struct Paid {
    #[topic]
    pub holder: Address,
    pub sub_id: Option<u64>,
    pub cash: i128,
}

#[contract]
pub struct RedemptionWindow;

#[contractimpl]
impl RedemptionWindow {
    pub fn __constructor(
        env: Env,
        manager: Address,
        share: Address,
        cash: Address,
        terms: Terms,
    ) {
        let now = env.ledger().timestamp();
        let valid = terms.period >= 60
            && terms.grace >= 1
            && terms.grace <= terms.period / 2
            && match terms.gate {
                Gate::Supply(bps) => (1..=10_000).contains(&bps),
                Gate::Shares(shares) => shares > 0,
            }
            && (1..=MAX_BAND_BPS).contains(&terms.band_bps)
            && terms.start_price > 0
            && terms.first_cutoff > now
            && share != cash;
        if !valid {
            panic_with_error!(&env, Error::BadConfig);
        }
        // A share without the supply the gate needs must fail here, not after
        // the first cutoff with requests in escrow.
        gate_shares(&env, &share, &terms.gate);
        let state = State {
            index: 0,
            cutoff: terms.first_cutoff,
            requested: 0,
            last_price: terms.start_price,
        };
        storage::set_config(&env, &Config { manager, share, cash, terms });
        storage::set_state(&env, &state);
    }

    /// Queue `shares` for redemption in the current window and escrow them.
    pub fn request(env: Env, holder: MuxedAddress, shares: i128) -> u32 {
        let owner = holder.address();
        owner.require_auth();
        require_positive(&env, shares);
        let mut state = open_state(&env);
        let mut position = current_position(&env, &holder, state.index);

        position.shares += shares;
        state.requested += shares;
        storage::set_position(&env, &holder, &position);
        storage::set_state(&env, &state);

        let config = storage::config(&env);
        TokenClient::new(&env, &config.share).transfer(
            &owner,
            env.current_contract_address(),
            &shares,
        );
        Requested { holder: owner, sub_id: holder.id(), window: state.index, shares }.publish(&env);
        state.index
    }

    /// Take back shares that were not filled yet. Only while the window is open.
    pub fn cancel(env: Env, holder: MuxedAddress, shares: i128) {
        let owner = holder.address();
        owner.require_auth();
        require_positive(&env, shares);
        let mut state = open_state(&env);
        let mut position = current_position(&env, &holder, state.index);
        if shares > position.shares {
            panic_with_error!(&env, Error::NotEnoughShares);
        }

        position.shares -= shares;
        state.requested -= shares;
        storage::set_position(&env, &holder, &position);
        storage::set_state(&env, &state);

        let config = storage::config(&env);
        TokenClient::new(&env, &config.share).transfer(
            &env.current_contract_address(),
            &owner,
            &shares,
        );
        Cancelled { holder: owner, sub_id: holder.id(), window: state.index, shares }.publish(&env);
    }

    /// Fill every request of the closed window at one ratio and one price.
    ///
    /// The cost does not depend on the number of requests: holders apply the
    /// stored ratio to their own position when they claim.
    pub fn settle(env: Env, price: i128, cash_offered: i128) -> Window {
        let config = storage::config(&env);
        config.manager.require_auth();
        if price <= 0 || cash_offered < 0 {
            panic_with_error!(&env, Error::BadAmount);
        }
        let state = storage::state(&env);
        if env.ledger().timestamp() < state.cutoff {
            panic_with_error!(&env, Error::BeforeCutoff);
        }
        require_price_in_band(&env, price, state.last_price, config.terms.band_bps);

        let affordable = math::mul_div_floor(&env, cash_offered, UNIT, price);
        let filled = state.requested.min(affordable);
        let promised = promised(&env, &config, &state);
        let window = Window {
            requested: state.requested,
            filled,
            price,
            promised,
            short: is_short(filled, promised),
            lapsed: false,
            cutoff: state.cutoff,
        };
        close(&env, &config, &state, &window, price);

        if filled > 0 {
            let contract = env.current_contract_address();
            let cost = math::mul_div_ceil(&env, filled, price, UNIT);
            TokenClient::new(&env, &config.cash).transfer(&config.manager, &contract, &cost);
            TokenClient::new(&env, &config.share).burn(&contract, &filled);
        }
        window
    }

    /// Close a window the manager left unsettled past the grace period. Nothing
    /// is filled, and holders can cancel again. Anyone may call.
    pub fn lapse(env: Env) -> Window {
        let config = storage::config(&env);
        let state = storage::state(&env);
        if !grace_is_over(&env, &config, &state) {
            panic_with_error!(&env, Error::GraceNotOver);
        }
        close_unfilled(&env, &config, &state)
    }

    /// Send a holder the cash their filled shares earned. Anyone may call; the
    /// money can only go to the holder, tagged with the sub-account id.
    pub fn claim(env: Env, holder: MuxedAddress) -> i128 {
        let state = storage::state(&env);
        let (mut position, _) = walk(&env, storage::position(&env, &holder, state.index), state.index);
        let cash = position.accrued;
        position.accrued = 0;
        storage::set_position(&env, &holder, &position);
        if cash > 0 {
            let config = storage::config(&env);
            TokenClient::new(&env, &config.cash).transfer(
                &env.current_contract_address(),
                &holder,
                &cash,
            );
            Paid { holder: holder.address(), sub_id: holder.id(), cash }.publish(&env);
        }
        cash
    }

    /// The position after every settled window (up to `MAX_WALK`) is applied.
    pub fn position(env: Env, holder: MuxedAddress) -> Position {
        let state = storage::state(&env);
        walk(&env, storage::position(&env, &holder, state.index), state.index).0
    }

    pub fn window(env: Env, index: u32) -> Window {
        storage::window(&env, index)
            .unwrap_or_else(|| panic_with_error!(&env, Error::NoSuchWindow))
    }

    pub fn current(env: Env) -> Current {
        let state = storage::state(&env);
        Current { index: state.index, cutoff: state.cutoff, requested: state.requested }
    }

    pub fn config(env: Env) -> Config {
        storage::config(&env)
    }
}

fn require_positive(env: &Env, amount: i128) {
    if amount <= 0 {
        panic_with_error!(env, Error::BadAmount);
    }
}

/// The current window, which must still accept requests. A window the manager
/// abandoned lapses here, so a silent manager can never trap escrowed shares.
fn open_state(env: &Env) -> State {
    let state = storage::state(env);
    if env.ledger().timestamp() < state.cutoff {
        return state;
    }
    let config = storage::config(env);
    if !grace_is_over(env, &config, &state) {
        panic_with_error!(env, Error::PastCutoff);
    }
    close_unfilled(env, &config, &state);
    storage::state(env)
}

fn grace_is_over(env: &Env, config: &Config, state: &State) -> bool {
    env.ledger().timestamp() >= state.cutoff.saturating_add(config.terms.grace)
}

/// The price may move by at most a factor of `1 + band` either way per window.
fn require_price_in_band(env: &Env, price: i128, last: i128, band_bps: u32) {
    let wide = BPS + band_bps as i128;
    let lowest = math::mul_div_ceil(env, last, BPS, wide);
    let highest = math::mul_div_floor(env, last, wide, BPS);
    if price < lowest || price > highest {
        panic_with_error!(env, Error::PriceOutOfBand);
    }
}

/// What the gate obliges the manager to fill in this window.
fn promised(env: &Env, config: &Config, state: &State) -> i128 {
    state.requested.min(gate_shares(env, &config.share, &config.terms.gate))
}

fn gate_shares(env: &Env, share: &Address, gate: &Gate) -> i128 {
    match gate {
        Gate::Shares(shares) => *shares,
        Gate::Supply(bps) => {
            let args: Vec<Val> = ().into_val(env);
            let supply: i128 = env.invoke_contract(share, &Symbol::new(env, "total_supply"), args);
            math::mul_div_floor(env, supply, *bps as i128, BPS)
        }
    }
}

fn is_short(filled: i128, promised: i128) -> bool {
    promised - filled > DUST
}

fn close_unfilled(env: &Env, config: &Config, state: &State) -> Window {
    let promised = promised(env, config, state);
    let window = Window {
        requested: state.requested,
        filled: 0,
        price: 0,
        promised,
        short: is_short(0, promised),
        lapsed: true,
        cutoff: state.cutoff,
    };
    close(env, config, state, &window, state.last_price);
    window
}

/// Store the closed window and open the next one on the same time grid. The next
/// window always stays open for more than half a period, so closing late cannot
/// take away the time holders have to cancel.
fn close(env: &Env, config: &Config, state: &State, window: &Window, last_price: i128) {
    storage::set_window(env, state.index, window);
    let now = env.ledger().timestamp();
    let period = config.terms.period;
    let missed = (now - state.cutoff + period / 2) / period;
    storage::set_state(
        env,
        &State {
            index: state.index + 1,
            cutoff: state.cutoff + (missed + 1) * period,
            requested: state.requested - window.filled,
            last_price,
        },
    );
    Closed {
        window: state.index,
        requested: window.requested,
        filled: window.filled,
        price: window.price,
        promised: window.promised,
        short: window.short,
        lapsed: window.lapsed,
    }
    .publish(env);
}

fn current_position(env: &Env, holder: &MuxedAddress, index: u32) -> Position {
    let (position, done) = walk(env, storage::position(env, holder, index), index);
    if !done {
        panic_with_error!(env, Error::TooFarBehind);
    }
    position
}

/// Apply settled windows to a position. Rounding favours the pool: shares are
/// burned rounded up and cash is credited rounded down.
fn walk(env: &Env, mut position: Position, index: u32) -> (Position, bool) {
    if position.shares == 0 {
        position.from_window = index;
        return (position, true);
    }
    let end = index.min(position.from_window.saturating_add(MAX_WALK));
    while position.from_window < end && position.shares > 0 {
        let window = storage::window(env, position.from_window)
            .unwrap_or_else(|| panic_with_error!(env, Error::NoSuchWindow));
        if window.filled > 0 {
            let sold = math::mul_div_floor(env, position.shares, window.filled, window.requested);
            let burned = math::mul_div_ceil(env, position.shares, window.filled, window.requested);
            position.accrued += math::mul_div_floor(env, sold, window.price, UNIT);
            position.shares -= burned;
        }
        position.from_window += 1;
    }
    if position.shares == 0 {
        position.from_window = index;
    }
    let done = position.from_window == index;
    (position, done)
}
