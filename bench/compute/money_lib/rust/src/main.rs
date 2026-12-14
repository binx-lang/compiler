// money.bx with rust_decimal, Rust's most used decimal library (96-bit, 28 digits).
use rust_decimal::{Decimal, RoundingStrategy};
use std::str::FromStr;

fn main() {
    let cent = Decimal::from_str("0.01").unwrap();
    let rate = Decimal::from_str("0.14975").unwrap();
    let hundred = Decimal::from(100);
    let mut price = cent;
    let mut total = Decimal::ZERO;
    for i in 0..5_000_000i64 {
        let qty = Decimal::from(i % 5 + 1);
        let line = price * qty;
        let tax = (line * rate).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
        total = total + line + tax;
        price = price + cent;
        if price > hundred {
            price = cent;
        }
    }
    println!("{}", total);
}
