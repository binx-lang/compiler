// The money.bx work in Rust. Rust has no decimal type in its standard
// library, so this uses whole cents in an i64; the tax is rounded by hand.
fn main() {
    let (mut price, mut total): (i64, i64) = (1, 0);
    for i in 0..5_000_000i64 {
        let qty = i % 5 + 1;
        let line = price * qty;
        let tax = (line * 14975 + 50000) / 100000; // 14.975%, half up
        total = total + line + tax;
        price += 1;
        if price > 10000 { price = 1; }
    }
    println!("{}.{:02}", total / 100, total % 100);
}
