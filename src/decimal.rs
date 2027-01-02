//! Decimal: exact base-10 numbers, the same rules as runtime/decimal.c.
//!
//! A value is `coef × 10^-scale` with |coef| < 10^38 and scale 0..=38.
//! `+ - *` are exact; `/` keeps up to 38 significant digits, rounded half to
//! even. A result that doesn't fit is an error (`None`), never shortened.
//! The compiler uses this to read Decimal literals and the interpreter (the
//! playground) to run Decimal code; tests compare it with the C runtime.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dec {
    pub coef: i128,
    pub scale: u32,
}

const LIMIT: u128 = 100_000_000_000_000_000_000_000_000_000_000_000_000; // 10^38

fn pow10(n: u32) -> u128 {
    10u128.pow(n)
}

/// A 256-bit unsigned number as (high, low) halves.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct U256(u128, u128);

fn mul128(a: u128, b: u128) -> U256 {
    let (a0, a1) = (a as u64 as u128, a >> 64);
    let (b0, b1) = (b as u64 as u128, b >> 64);
    let (p00, p01, p10, p11) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
    let mid = (p00 >> 64) + (p01 as u64 as u128) + (p10 as u64 as u128);
    U256(
        p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64),
        (mid << 64) | (p00 as u64 as u128),
    )
}

fn sub256(a: U256, b: U256) -> U256 {
    let (lo, borrow) = a.1.overflowing_sub(b.1);
    U256(a.0 - b.0 - borrow as u128, lo)
}

fn divmod10(a: U256) -> (U256, u32) {
    let limbs = [
        (a.0 >> 64) as u64,
        a.0 as u64,
        (a.1 >> 64) as u64,
        a.1 as u64,
    ];
    let mut out = [0u64; 4];
    let mut r: u128 = 0;
    for (i, l) in limbs.iter().enumerate() {
        let cur = (r << 64) | *l as u128;
        out[i] = (cur / 10) as u64;
        r = cur % 10;
    }
    (
        U256(
            ((out[0] as u128) << 64) | out[1] as u128,
            ((out[2] as u128) << 64) | out[3] as u128,
        ),
        r as u32,
    )
}

fn signed(m: u128, neg: bool) -> i128 {
    if neg {
        (m as i128).wrapping_neg()
    } else {
        m as i128
    }
}

fn ndigits(m: u128) -> u32 {
    let mut n = 0;
    while n < 39 && m >= pow10(n) {
        n += 1;
    }
    n
}

pub enum DivError {
    Overflow,
    DivZero,
}

impl Dec {
    pub fn from_int(v: i64) -> Dec {
        Dec {
            coef: v as i128,
            scale: 0,
        }
    }

    fn align(a: Dec, b: Dec) -> Option<(i128, i128, u32)> {
        let s = a.scale.max(b.scale);
        let (fa, fb) = (pow10(s - a.scale), pow10(s - b.scale));
        if a.coef.unsigned_abs() > (LIMIT - 1) / fa || b.coef.unsigned_abs() > (LIMIT - 1) / fb {
            return None;
        }
        Some((a.coef * fa as i128, b.coef * fb as i128, s))
    }

    fn fits(coef: i128, scale: u32) -> Option<Dec> {
        (coef.unsigned_abs() < LIMIT && scale <= 38).then_some(Dec { coef, scale })
    }

    /// As `wide_sum` in runtime/decimal.c: one of them needs more than 38
    /// digits at the common scale, and the result may still fit.
    fn wide_sum(a: Dec, b: Dec, minus: bool) -> Option<Dec> {
        let s = a.scale.max(b.scale);
        let (na, nb) = (a.coef < 0, (b.coef < 0) != minus);
        if na == nb {
            return None;
        }
        let x = mul128(a.coef.unsigned_abs(), pow10(s - a.scale));
        let y = mul128(b.coef.unsigned_abs(), pow10(s - b.scale));
        let (r, neg) = if x >= y {
            (sub256(x, y), na)
        } else {
            (sub256(y, x), nb)
        };
        if r >= U256(0, LIMIT) {
            return None;
        }
        Dec::fits(signed(r.1, neg), s)
    }

    pub fn add(self, b: Dec) -> Option<Dec> {
        match Dec::align(self, b) {
            Some((x, y, s)) => Dec::fits(x + y, s),
            None => Dec::wide_sum(self, b, false),
        }
    }

    pub fn sub(self, b: Dec) -> Option<Dec> {
        match Dec::align(self, b) {
            Some((x, y, s)) => Dec::fits(x - y, s),
            None => Dec::wide_sum(self, b, true),
        }
    }

    pub fn mul(self, b: Dec) -> Option<Dec> {
        let neg = (self.coef < 0) != (b.coef < 0);
        let mut p = mul128(self.coef.unsigned_abs(), b.coef.unsigned_abs());
        let mut s = self.scale + b.scale;
        let limit = U256(0, LIMIT);
        while (p >= limit || s > 38) && s > 0 {
            let (q, r) = divmod10(p);
            if r != 0 {
                break;
            }
            p = q;
            s -= 1;
        }
        if p >= limit || s > 38 {
            return None;
        }
        Some(Dec {
            coef: signed(p.1, neg && p.1 != 0),
            scale: s,
        })
    }

    pub fn div(self, b: Dec) -> Result<Dec, DivError> {
        if b.coef == 0 {
            return Err(DivError::DivZero);
        }
        let mut neg = (self.coef < 0) != (b.coef < 0);
        let (a_m, b_m) = (self.coef.unsigned_abs(), b.coef.unsigned_abs());
        let (mut q, mut r) = (a_m / b_m, a_m % b_m);
        let mut s = self.scale as i64 - b.scale as i64;
        if q >= LIMIT {
            return Err(DivError::Overflow);
        }
        while s < 0 || (r != 0 && ndigits(q) < 38 && s < 38) {
            if q > (LIMIT - 1) / 10 {
                if s < 0 {
                    return Err(DivError::Overflow);
                }
                break;
            }
            let r10 = mul128(r, 10);
            let mut d = 9u128;
            let db = loop {
                let db = mul128(b_m, d);
                if db <= r10 {
                    break db;
                }
                d -= 1;
            };
            r = sub256(r10, db).1;
            q = q * 10 + d;
            s += 1;
        }
        if r != 0 {
            let c = mul128(r, 2).cmp(&U256(0, b_m));
            if c == std::cmp::Ordering::Greater || (c == std::cmp::Ordering::Equal && q & 1 == 1) {
                q += 1;
                if q >= LIMIT {
                    if s == 0 {
                        return Err(DivError::Overflow);
                    }
                    q /= 10;
                    s -= 1;
                }
            }
        }
        if q == 0 {
            neg = false;
        }
        Ok(Dec {
            coef: signed(q, neg),
            scale: s as u32,
        })
    }

    pub fn cmp(self, b: Dec) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        if (self.coef < 0) != (b.coef < 0) {
            return if self.coef < 0 {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let s = self.scale.max(b.scale);
        let mx = mul128(self.coef.unsigned_abs(), pow10(s - self.scale));
        let my = mul128(b.coef.unsigned_abs(), pow10(s - b.scale));
        let c = mx.cmp(&my);
        if self.coef < 0 {
            c.reverse()
        } else {
            c
        }
    }

    pub fn neg(self) -> Dec {
        Dec {
            coef: -self.coef,
            scale: self.scale,
        }
    }

    pub fn abs(self) -> Dec {
        Dec {
            coef: self.coef.abs(),
            scale: self.scale,
        }
    }

    /// `mode`: 0 half up (away from zero), 1 half even, 2 down (toward
    /// zero), 3 floor, 4 ceiling. Pads with zeros when `places` is larger.
    pub fn round_to(self, places: i64, mode: u8) -> Option<Dec> {
        let places = places.clamp(0, 38) as u32;
        if places >= self.scale {
            let f = pow10(places - self.scale);
            if self.coef.unsigned_abs() > (LIMIT - 1) / f {
                return None;
            }
            return Some(Dec {
                coef: self.coef * f as i128,
                scale: places,
            });
        }
        let f = pow10(self.scale - places);
        let m = self.coef.unsigned_abs();
        let (mut q, r) = (m / f, m % f);
        let neg = self.coef < 0;
        if r != 0 {
            let up = match mode {
                0 => r * 2 >= f,
                1 => r * 2 > f || (r * 2 == f && q & 1 == 1),
                2 => false,
                3 => neg,
                _ => !neg,
            };
            if up {
                q += 1;
            }
        }
        Some(Dec {
            coef: signed(q, neg && q != 0),
            scale: places,
        })
    }

    /// Toward zero; `None` outside the Int range.
    pub fn to_int(self) -> Option<i64> {
        i64::try_from(self.coef / pow10(self.scale) as i128).ok()
    }

    pub fn to_f64(self) -> f64 {
        self.to_string().parse().unwrap_or(f64::NAN)
    }

    /// Reads `[+-]digits[.digits][(e|E)[+-]digits]` exactly.
    pub fn parse(text: &str) -> Option<Dec> {
        let b = text.as_bytes();
        let mut i = 0;
        let mut neg = false;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            neg = b[i] == b'-';
            i += 1;
        }
        let (mut coef, mut scale, mut nd, mut digits, mut frac) = (0u128, 0i64, 0, 0, false);
        while i < b.len() && b[i] != b'e' && b[i] != b'E' {
            match b[i] {
                b'.' if !frac => frac = true, // `1.` and `.5` too, as String.to_float
                c @ b'0'..=b'9' => {
                    digits += 1;
                    if coef == 0 && c == b'0' {
                        if frac {
                            scale += 1;
                        }
                    } else {
                        nd += 1;
                        if nd > 38 {
                            // Zeros at the end take no room either.
                            while frac && i < b.len() && b[i] == b'0' {
                                i += 1;
                            }
                            if !frac || (i < b.len() && b[i] != b'e' && b[i] != b'E') {
                                return None;
                            }
                            break;
                        }
                        coef = coef * 10 + (c - b'0') as u128;
                        if frac {
                            scale += 1;
                        }
                    }
                }
                _ => return None,
            }
            i += 1;
        }
        if digits == 0 {
            return None;
        }
        if i < b.len() {
            i += 1;
            let mut eneg = false;
            if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                eneg = b[i] == b'-';
                i += 1;
            }
            if i == b.len() {
                return None;
            }
            let mut exp: i64 = 0;
            for &c in &b[i..] {
                if !c.is_ascii_digit() {
                    return None;
                }
                exp = exp * 10 + (c - b'0') as i64;
                if exp > 1000 {
                    return None;
                }
            }
            scale -= if eneg { -exp } else { exp };
        }
        while scale < 0 {
            if coef > (LIMIT - 1) / 10 {
                return None;
            }
            coef *= 10;
            scale += 1;
        }
        while scale > 38 && coef % 10 == 0 {
            coef /= 10;
            scale -= 1;
        }
        if scale > 38 || coef >= LIMIT {
            return None;
        }
        Some(Dec {
            coef: signed(coef, neg && coef != 0),
            scale: scale as u32,
        })
    }
}

impl std::fmt::Display for Dec {
    /// Every decimal place: `19.90`, `-0.05`, `3`.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let mut digits = self.coef.unsigned_abs().to_string();
        let s = self.scale as usize;
        if digits.len() <= s {
            digits = "0".repeat(s + 1 - digits.len()) + &digits;
        }
        let sign = if self.coef < 0 { "-" } else { "" };
        if s == 0 {
            write!(f, "{sign}{digits}")
        } else {
            let (int, frac) = digits.split_at(digits.len() - s);
            write!(f, "{sign}{int}.{frac}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }

    #[test]
    fn exact_arithmetic() {
        assert_eq!(d("0.1").add(d("0.2")).unwrap().to_string(), "0.3");
        assert_eq!(d("19.99").mul(d("3")).unwrap().to_string(), "59.97");
        assert_eq!(d("1.10").sub(d("1.1")).unwrap().to_string(), "0.00");
        assert_eq!(d("-0.05").to_string(), "-0.05");
        assert_eq!(d("1.5e3").to_string(), "1500");
        assert_eq!(d("12e-2").to_string(), "0.12");
    }

    #[test]
    fn division() {
        let div = |a: &str, b: &str| match d(a).div(d(b)) {
            Ok(x) => x.to_string(),
            Err(_) => "error".into(),
        };
        assert_eq!(div("1", "4"), "0.25");
        assert_eq!(div("10", "4"), "2.5");
        assert_eq!(div("1", "3"), "0.33333333333333333333333333333333333333");
        assert_eq!(div("2", "3"), "0.66666666666666666666666666666666666667");
        assert_eq!(div("100", "0.5"), "200");
        assert_eq!(div("1", "0"), "error");
        assert_eq!(div("-7", "2"), "-3.5");
    }

    #[test]
    fn rounding() {
        assert_eq!(d("2.345").round_to(2, 0).unwrap().to_string(), "2.35");
        assert_eq!(d("2.345").round_to(2, 1).unwrap().to_string(), "2.34");
        assert_eq!(d("-2.345").round_to(2, 0).unwrap().to_string(), "-2.35");
        assert_eq!(d("-2.341").round_to(2, 3).unwrap().to_string(), "-2.35");
        assert_eq!(d("2.341").round_to(2, 4).unwrap().to_string(), "2.35");
        assert_eq!(d("5").round_to(2, 0).unwrap().to_string(), "5.00");
        assert_eq!(d("-0.001").round_to(2, 0).unwrap().to_string(), "0.00");
    }

    #[test]
    fn limits() {
        assert!(Dec::parse("123456789012345678901234567890123456789").is_none()); // 39 digits
        assert!(Dec::parse("99999999999999999999999999999999999999").is_some());
        let big = d("99999999999999999999999999999999999999");
        assert!(big.add(d("1")).is_none());
        assert!(big.mul(d("10")).is_none());
        assert_eq!(d("1.50").cmp(d("1.5")), std::cmp::Ordering::Equal);
        assert_eq!(d("-2").cmp(d("1")), std::cmp::Ordering::Less);
    }

    #[test]
    fn division_overflow() {
        let big = d("99999999999999999999999999999999999999");
        // The quotient alone has more than 38 digits.
        assert!(matches!(big.div(d("0.1")), Err(DivError::Overflow)));
        // More digits are needed to remove a negative scale.
        assert!(matches!(
            d("9999999999999999999999999999999999999").div(d("0.01")),
            Err(DivError::Overflow)
        ));
        assert!(matches!(d("1").div(d("0")), Err(DivError::DivZero)));
        // Adding numbers whose decimals can't be lined up within 38 digits.
        assert!(d("99999999999999999999999999999999999999")
            .add(d("0.1"))
            .is_none());
        // 1 with 37 decimals fits in 38 digits; with 38 it doesn't.
        assert!(d("1").round_to(37, 0).is_some());
        assert!(d("1").round_to(38, 0).is_none());
        assert!(big.round_to(1, 0).is_none());
    }
}
