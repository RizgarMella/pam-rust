//! Text forms of numbers and names used in output files.

/// A decimal number as text: the shortest digits that read back as exactly
/// the same number, always with a decimal point or exponent so that it is
/// still recognisably a decimal (`1.0`, `0.1`, `1e16`).
pub fn float_str(x: f64) -> String {
    format!("{x:?}")
}

/// Title case: the first letter of each word upper case, the rest lower.
pub fn title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_alpha = false;
    for c in s.chars() {
        if c.is_alphabetic() {
            if prev_alpha {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            prev_alpha = true;
        } else {
            out.push(c);
            prev_alpha = false;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_read_back_exactly_and_stay_decimal() {
        for x in [1.0, 0.1, 100.0, 1e16, 1e-7, 0.30000000000000004, -0.0, 2.5e-10] {
            let text = float_str(x);
            assert_eq!(text.parse::<f64>().unwrap().to_bits(), f64::to_bits(x), "{text}");
            assert!(text.contains(['.', 'e']), "{text}");
        }
        assert_eq!(float_str(1.0), "1.0");
        assert_eq!(float_str(0.1), "0.1");
    }
}
