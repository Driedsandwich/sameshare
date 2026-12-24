use soroban_sdk::{Env, I256};

/// floor(a * b / d) for non-negative a, b and positive d, without overflow in the product.
pub fn mul_div_floor(env: &Env, a: i128, b: i128, d: i128) -> i128 {
    let product = I256::from_i128(env, a).mul(&I256::from_i128(env, b));
    product.div(&I256::from_i128(env, d)).to_i128().expect("result fits i128")
}

/// ceil(a * b / d) for non-negative a, b and positive d.
pub fn mul_div_ceil(env: &Env, a: i128, b: i128, d: i128) -> i128 {
    let divisor = I256::from_i128(env, d);
    let product = I256::from_i128(env, a).mul(&I256::from_i128(env, b));
    let rounded = product.add(&divisor.sub(&I256::from_i32(env, 1)));
    rounded.div(&divisor).to_i128().expect("result fits i128")
}
