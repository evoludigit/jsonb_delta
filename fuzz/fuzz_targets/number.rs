//! Comparing and adding decimal numbers.
#![no_main]

use std::cmp::Ordering;

use jsonb_delta_fuzz::generate::number_text;
use jsonb_delta_fuzz::number::{add_numbers, compare_numbers};
use libfuzzer_sys::arbitrary::{Result, Unstructured};
use libfuzzer_sys::fuzz_target;
use serde_json::Number;

/// Digits after the point that `small` numbers are scaled by.
const SCALE: u32 = 18;

fn parse(text: &str) -> Number {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{text} is not a JSON number: {e}"))
}

/// `text` times ten to the power `SCALE`, computed another way.
fn scaled(text: &str) -> i128 {
    let (mantissa, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits: i128 = format!("{integer}{fraction}").parse().unwrap();
    let power = i64::from(SCALE) - fraction.len() as i64 + exponent.parse::<i64>().unwrap();
    digits * 10_i128.pow(u32::try_from(power).unwrap())
}

fn check(u: &mut Unstructured) -> Result<()> {
    let small = u.arbitrary()?;
    let (digits, exponents) = if small { (9, 9) } else { (60, 2000) };
    let (x, y) = (
        number_text(u, digits, exponents)?,
        number_text(u, digits, exponents)?,
    );
    let (a, b) = (parse(&x), parse(&y));

    let order = compare_numbers(&a, &b);
    assert_eq!(compare_numbers(&b, &a), order.reverse());
    assert_eq!(compare_numbers(&a, &a), Ordering::Equal);

    let sum = add_numbers(&a, &b).expect("within the range of numeric");
    let sum = parse(sum.as_str());
    assert_eq!(add_numbers(&b, &a).unwrap().as_str(), sum.as_str());
    // Adding the same number to both sides keeps their order.
    let double = add_numbers(&b, &b).unwrap();
    assert_eq!(compare_numbers(&sum, &double), order, "{x} + {y} = {sum}");

    if small {
        assert_eq!(scaled(&x).cmp(&scaled(&y)), order, "{x} against {y}");
        assert_eq!(scaled(&x) + scaled(&y), scaled(sum.as_str()), "{x} + {y}");
    }
    Ok(())
}

fuzz_target!(|data: &[u8]| {
    // An error means that the input was too short to make two numbers.
    let _ = check(&mut Unstructured::new(data));
});
