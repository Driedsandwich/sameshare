use soroban_sdk::{contracttype, Address, Env, MuxedAddress};

use crate::{Position, Terms, Window};

const DAY: u32 = 17_280; // ledgers, at five seconds each
const TTL_LOW: u32 = 30 * DAY;
const TTL_HIGH: u32 = 120 * DAY;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    pub manager: Address,
    pub share: Address,
    pub cash: Address,
    pub terms: Terms,
}

#[contracttype]
#[derive(Clone)]
pub struct State {
    pub index: u32,
    pub cutoff: u64,
    pub requested: i128,
    /// The start price, then the price of the last settled window.
    pub last_price: i128,
}

/// A muxed address cannot be a storage key, so the id is stored beside the address.
#[contracttype]
pub enum Key {
    Config,
    State,
    Window(u32),
    Position(Address, Option<u64>),
}

pub fn config(env: &Env) -> Config {
    env.storage().instance().get(&Key::Config).unwrap()
}

pub fn set_config(env: &Env, config: &Config) {
    env.storage().instance().set(&Key::Config, config);
}

pub fn state(env: &Env) -> State {
    env.storage().instance().get(&Key::State).unwrap()
}

pub fn set_state(env: &Env, state: &State) {
    env.storage().instance().set(&Key::State, state);
    env.storage().instance().extend_ttl(TTL_LOW, TTL_HIGH);
}

pub fn window(env: &Env, index: u32) -> Option<Window> {
    env.storage().persistent().get(&Key::Window(index))
}

pub fn set_window(env: &Env, index: u32, window: &Window) {
    let key = Key::Window(index);
    env.storage().persistent().set(&key, window);
    env.storage().persistent().extend_ttl(&key, TTL_LOW, TTL_HIGH);
}

pub fn position(env: &Env, holder: &MuxedAddress, index: u32) -> Position {
    env.storage()
        .persistent()
        .get(&Key::Position(holder.address(), holder.id()))
        .unwrap_or(Position { shares: 0, accrued: 0, from_window: index })
}

/// Empty positions are removed so they stop costing rent.
pub fn set_position(env: &Env, holder: &MuxedAddress, position: &Position) {
    let key = Key::Position(holder.address(), holder.id());
    let store = env.storage().persistent();
    if position.shares == 0 && position.accrued == 0 {
        store.remove(&key);
        return;
    }
    store.set(&key, position);
    store.extend_ttl(&key, TTL_LOW, TTL_HIGH);
}
