// jsonb_delta - Exact Number Module
//
// Numbers in a changeset are carried as decimal text (serde_json's
// `arbitrary_precision`), because `f64` cannot hold every number PostgreSQL can.
// serde_json compares that text literally, so `1.5` and `1.50` would differ. This
// module compares and adds by value instead, as PostgreSQL's `numeric` does.
//
// It is plain Rust rather than calls into PostgreSQL so that the changeset logic
// stays usable, and testable, outside a server.

use serde_json::{Number, Value};
use std::cmp::Ordering;

/// Digits before the decimal point that `numeric` can hold.
const MAX_INTEGER_DIGITS: usize = 131_072;

/// Exponents beyond this are out of range for `numeric` whatever the digits are.
const MAX_EXPONENT: u64 = 1_000_000;

/// A JSON number split into its parts, borrowing the digits.
#[derive(Clone, Copy)]
struct Decimal<'a> {
    negative: bool,
    integer: &'a str,
    fraction: &'a str,
    exponent: i64,
}

impl<'a> Decimal<'a> {
    /// Parse JSON number text. `None` if it is not a number, or if its exponent
    /// is far outside what `numeric` can hold.
    fn parse(text: &'a str) -> Option<Self> {
        let (negative, unsigned) = text
            .strip_prefix('-')
            .map_or((false, text), |rest| (true, rest));
        let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, exponent.parse::<i64>().ok()?),
            None => (unsigned, 0),
        };
        let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits_only = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        let valid = !integer.is_empty()
            && digits_only(integer)
            && digits_only(fraction)
            && exponent.unsigned_abs() <= MAX_EXPONENT;
        valid.then_some(Self {
            negative,
            integer,
            fraction,
            exponent,
        })
    }

    /// The significant digits, from the first that is not zero.
    fn digits(&self) -> impl Iterator<Item = u8> + 'a {
        self.integer
            .bytes()
            .chain(self.fraction.bytes())
            .skip_while(|&digit| digit == b'0')
    }

    /// The power of ten just above the first significant digit; `None` for zero.
    fn magnitude(&self) -> Option<i64> {
        let mut all = self.integer.bytes().chain(self.fraction.bytes());
        let leading_zeros = all.position(|digit| digit != b'0')?;
        let position = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        Some(position(self.integer.len()) - position(leading_zeros) + self.exponent)
    }

    /// Compare ignoring the sign.
    fn cmp_absolute(&self, other: &Self) -> Ordering {
        // `None`, which is zero, orders before every magnitude.
        self.magnitude()
            .cmp(&other.magnitude())
            .then_with(|| cmp_digits(self.digits(), other.digits()))
    }

    /// Digits after the decimal point once the exponent is applied.
    fn scale(&self) -> usize {
        let fraction = i64::try_from(self.fraction.len()).unwrap_or(i64::MAX);
        usize::try_from(fraction - self.exponent).unwrap_or(0)
    }

    /// The absolute value times ten to the power `scale`, as digits with the
    /// least significant first. `scale` must be at least `self.scale()`.
    fn scaled_digits(&self, scale: usize) -> Vec<u8> {
        let shift = i64::try_from(scale).unwrap_or(i64::MAX) + self.exponent
            - i64::try_from(self.fraction.len()).unwrap_or(i64::MAX);
        let mut digits = vec![0; usize::try_from(shift).unwrap_or(0)];
        digits.extend(
            self.fraction
                .bytes()
                .rev()
                .chain(self.integer.bytes().rev())
                .map(|digit| digit - b'0'),
        );
        digits
    }
}

impl PartialEq for Decimal<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Decimal<'_> {}

impl PartialOrd for Decimal<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        // Zero has no sign: `-0` equals `0`.
        let negative = |d: &Self| d.negative && d.magnitude().is_some();
        match (negative(self), negative(other)) {
            (false, false) => self.cmp_absolute(other),
            (true, true) => other.cmp_absolute(self),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        }
    }
}

/// Compare digit strings of equal magnitude, reading a missing digit as zero.
fn cmp_digits(mut a: impl Iterator<Item = u8>, mut b: impl Iterator<Item = u8>) -> Ordering {
    loop {
        let (x, y) = (a.next(), b.next());
        if x.is_none() && y.is_none() {
            return Ordering::Equal;
        }
        let ord = x.unwrap_or(b'0').cmp(&y.unwrap_or(b'0'));
        if ord != Ordering::Equal {
            return ord;
        }
    }
}

/// Order two numbers by value.
pub fn compare_numbers(a: &Number, b: &Number) -> Ordering {
    let (a, b) = (a.as_str(), b.as_str());
    match (Decimal::parse(a), Decimal::parse(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => a.cmp(b),
    }
}

/// Whether two values are equal, comparing numbers by value at every level.
pub fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x.as_str() == y.as_str() || compare_numbers(x, y) == Ordering::Equal
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, w)| values_equal(v, w))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, v)| y.get(key).is_some_and(|w| values_equal(v, w)))
        }
        _ => a == b,
    }
}

/// The exact sum, with the larger of the two scales, as `numeric` addition gives.
/// `None` when the result has more digits than `numeric` can hold.
pub fn add_numbers(a: &Number, b: &Number) -> Option<Number> {
    let (a, b) = (Decimal::parse(a.as_str())?, Decimal::parse(b.as_str())?);
    let scale = a.scale().max(b.scale());

    let (larger, smaller) = if a.cmp_absolute(&b) == Ordering::Less {
        (b, a)
    } else {
        (a, b)
    };
    let mut digits = larger.scaled_digits(scale);
    let operand = smaller.scaled_digits(scale);
    digits.resize(digits.len().max(operand.len()) + 1, 0);
    if larger.negative == smaller.negative {
        add_digits(&mut digits, &operand);
    } else {
        subtract_digits(&mut digits, &operand);
    }

    // Keep one digit before the decimal point, and no other leading zeros.
    let significant = digits.iter().rposition(|&d| d != 0).map_or(0, |i| i + 1);
    digits.resize(significant.max(scale + 1), 0);
    if digits.len() - scale > MAX_INTEGER_DIGITS {
        return None;
    }

    let mut text = String::with_capacity(digits.len() + 2);
    if larger.negative && significant > 0 {
        text.push('-');
    }
    for (i, digit) in digits.iter().enumerate().rev() {
        text.push(char::from(b'0' + digit));
        if i == scale && scale > 0 {
            text.push('.');
        }
    }
    text.parse().ok()
}

/// `digits += operand`. `digits` must be longer than `operand`.
fn add_digits(digits: &mut [u8], operand: &[u8]) {
    let mut carry = 0;
    let operand = operand.iter().copied().chain(std::iter::repeat(0));
    for (digit, add) in digits.iter_mut().zip(operand) {
        let sum = *digit + add + carry;
        *digit = sum % 10;
        carry = sum / 10;
    }
}

/// `digits -= operand`. `digits` must hold the larger value.
fn subtract_digits(digits: &mut [u8], operand: &[u8]) {
    let mut borrow = 0;
    let operand = operand.iter().copied().chain(std::iter::repeat(0));
    for (digit, subtract) in digits.iter_mut().zip(operand) {
        let take = subtract + borrow;
        borrow = u8::from(*digit < take);
        *digit = *digit + borrow * 10 - take;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn number(text: &str) -> Number {
        text.parse().expect("valid JSON number")
    }

    #[test]
    fn numbers_order_by_value() {
        let ascending = [
            "-1e400",
            "-10",
            "-9.5",
            "-0.001",
            "0",
            "1e-400",
            "0.09",
            "0.1",
            "9007199254740992",
            "9007199254740993",
            "1e400",
        ];
        for (i, a) in ascending.iter().enumerate() {
            for (j, b) in ascending.iter().enumerate() {
                let got = compare_numbers(&number(a), &number(b));
                assert_eq!(got, i.cmp(&j), "{a} against {b}");
            }
        }
    }

    #[test]
    fn spelling_does_not_affect_equality() {
        for (a, b) in [
            ("1", "1.0"),
            ("1.5", "1.50"),
            ("0", "-0.00"),
            ("100", "1e2"),
            ("0.01", "1E-2"),
            ("12.5e1", "125"),
        ] {
            let (a, b) = (json!({"k": [number(a)]}), json!({"k": [number(b)]}));
            assert!(values_equal(&a, &b), "{a} should equal {b}");
        }
        assert!(!values_equal(&json!({"a": 1}), &json!({"b": 1})));
        assert!(!values_equal(&json!([1]), &json!([1, 2])));
        assert!(!values_equal(&json!(1), &json!("1")));
    }

    #[test]
    fn sums_are_exact() {
        for (a, b, sum) in [
            ("0.1", "0.2", "0.3"),
            ("1.50", "1", "2.50"),
            ("1.5", "-1.50", "0.00"),
            ("-1", "0.25", "-0.75"),
            ("999", "1", "1000"),
            ("1000", "-1", "999"),
            ("-0", "0", "0"),
            ("9223372036854775807", "1", "9223372036854775808"),
            ("1e3", "2.5e-1", "1000.25"),
        ] {
            let got = add_numbers(&number(a), &number(b)).expect("in range");
            assert_eq!(got.as_str(), sum, "{a} + {b}");
        }
    }

    #[test]
    fn out_of_range_sums_are_refused() {
        let largest = number(&"9".repeat(MAX_INTEGER_DIGITS));
        assert!(add_numbers(&largest, &number("0")).is_some());
        assert!(add_numbers(&largest, &number("1")).is_none());
        // Refused from the exponent alone, without writing out the digits.
        assert!(add_numbers(&number("1e999999999999"), &number("1")).is_none());
    }
}
