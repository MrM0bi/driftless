//! Exact rationals for frame rates and speed factors (`24000/1001` must stay exact).

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rational {
    pub num: i64,
    pub den: i64,
}

fn gcd(mut a: i64, mut b: i64) -> i64 {
    a = a.abs();
    b = b.abs();
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Rational {
    pub const ONE: Rational = Rational { num: 1, den: 1 };

    /// Reduced rational; panics on a zero denominator.
    pub fn new(num: i64, den: i64) -> Self {
        assert!(den != 0, "zero denominator");
        let g = gcd(num, den).max(1);
        let s = if den < 0 { -1 } else { 1 };
        Rational { num: s * num / g, den: s * den / g }
    }

    /// Parse ffprobe style `"24000/1001"` or `"24"`. Returns `None` for `0/0` and other junk.
    pub fn parse(s: &str) -> Option<Self> {
        let (n, d) = match s.split_once('/') {
            Some((n, d)) => (n.trim().parse().ok()?, d.trim().parse().ok()?),
            None => (s.trim().parse().ok()?, 1),
        };
        if d == 0 || n <= 0 {
            return None;
        }
        Some(Rational::new(n, d))
    }

    pub fn to_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    pub fn recip(self) -> Self {
        Rational::new(self.den, self.num)
    }
}

impl std::ops::Mul for Rational {
    type Output = Rational;
    fn mul(self, o: Self) -> Self {
        Rational::new(self.num * o.num, self.den * o.den)
    }
}

impl std::ops::Div for Rational {
    type Output = Rational;
    #[allow(clippy::suspicious_arithmetic_impl)]
    fn div(self, o: Self) -> Self {
        self * o.recip()
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 { write!(f, "{}", self.num) } else { write!(f, "{}/{}", self.num, self.den) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_reduce() {
        assert_eq!(Rational::parse("24000/1001"), Some(Rational::new(24000, 1001)));
        assert_eq!(Rational::parse("48/2"), Some(Rational::new(24, 1)));
        assert_eq!(Rational::parse("0/0"), None);
        let ntsc = Rational::new(24000, 1001);
        assert_eq!(Rational::new(24, 1) / ntsc, Rational::new(1001, 1000));
        assert_eq!(Rational::new(-3, -6), Rational::new(1, 2));
    }
}
