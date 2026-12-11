//! Times and durations.
//!
//! A [`Time`] is a point in time measured in microseconds from the start of
//! the modelled day (written as 1900-01-01 00:00:00). A [`Delta`] is a signed
//! duration in microseconds. Whole microseconds mean arithmetic on times is
//! exact; only multiplying or dividing by a decimal has to round, and that is
//! done exactly too (to the nearest microsecond, halves to even).
use crate::error::{PamError, Result};
use std::ops::{Add, AddAssign, Neg, Sub};

/// Microseconds in a second.
pub const MICROS: i64 = 1_000_000;
const DAY: i64 = 86_400 * MICROS;

/// A moment in time, in microseconds from the start of the day being modelled (shown as 1900-01-01). Times after 24:00 fall on the following days.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Time(pub i64);

/// A length of time in microseconds. May be negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Delta(pub i64);

impl Delta {
    /// No time at all.
    pub const ZERO: Delta = Delta(0);
    /// A duration of whole seconds.
    pub fn from_secs(s: i64) -> Delta {
        Delta(s * MICROS)
    }
    /// A duration of `s` seconds, rounded to the nearest microsecond.
    pub fn from_secs_f64(s: f64) -> Delta {
        Delta(accumulate(s, MICROS))
    }
    /// A duration of whole minutes.
    pub fn from_minutes(m: i64) -> Delta {
        Delta(m * 60 * MICROS)
    }
    /// A duration of `m` minutes, rounded to the nearest microsecond.
    pub fn from_minutes_f64(m: f64) -> Delta {
        Delta(accumulate(m, 60 * MICROS))
    }
    /// A duration of whole hours.
    pub fn from_hours(h: i64) -> Delta {
        Delta(h * 3600 * MICROS)
    }
    /// A duration of hours, minutes and seconds.
    pub fn from_hms(h: i64, m: i64, s: i64) -> Delta {
        Delta((h * 3600 + m * 60 + s) * MICROS)
    }
    /// The whole duration in seconds.
    pub fn total_seconds(self) -> f64 {
        self.0 as f64 / MICROS as f64
    }
    /// Whole days (rounded down, so negative durations give negative days).
    pub fn days(self) -> i64 {
        self.0.div_euclid(DAY)
    }
    /// Seconds into the day, after whole days are taken off (0 to 86399).
    pub fn seconds(self) -> i64 {
        self.0.rem_euclid(DAY) / MICROS
    }
    /// The part of the duration below one second, in microseconds.
    pub fn microseconds(self) -> i64 {
        self.0.rem_euclid(MICROS)
    }
    /// The duration in hours.
    pub fn hours(self) -> f64 {
        self.total_seconds() / 3600.0
    }
    /// The duration in minutes.
    pub fn minutes(self) -> f64 {
        self.total_seconds() / 60.0
    }
    /// Multiply by a decimal, exactly: the float is taken as the exact fraction
    /// it stands for, and the product is rounded half-to-even to whole
    /// microseconds.
    pub fn mul_f64(self, f: f64) -> Delta {
        let exact = exact_ratio(f).and_then(|(m, e)| {
            let product = (self.0 as i128).checked_mul(m)?;
            if e >= 0 {
                i64::try_from(product.checked_shl(e as u32).filter(|v| v >> e == product)?).ok()
            } else if e <= -126 {
                Some(0)
            } else {
                i64::try_from(divide_nearest(product, 1i128 << -e)).ok()
            }
        });
        Delta(exact.unwrap_or_else(|| round_half_even(self.0 as f64 * f)))
    }
    /// Divide by a decimal, rounded as [`Delta::mul_f64`].
    pub fn div_f64(self, f: f64) -> Delta {
        let exact = exact_ratio(f).filter(|(m, _)| *m != 0).and_then(|(m, e)| {
            if e >= 0 {
                match m.checked_shl(e as u32).filter(|v| v >> e == m) {
                    Some(divisor) => i64::try_from(divide_nearest(self.0 as i128, divisor)).ok(),
                    None => Some(0),
                }
            } else {
                // too large a shift means a result beyond what a duration can hold
                let us = self.0 as i128;
                let shifted = us.checked_shl((-e) as u32).filter(|v| -e < 127 && v >> -e == us)?;
                i64::try_from(divide_nearest(shifted, m)).ok()
            }
        });
        Delta(exact.unwrap_or_else(|| round_half_even(self.0 as f64 / f)))
    }
    /// The duration as text, e.g. `8:00:00`, `1 day, 0:00:00`, `0:00:00.500000`.
    pub fn to_text(self) -> String {
        let days = self.days();
        let rem = self.0.rem_euclid(DAY);
        let secs = rem / MICROS;
        let micros = rem % MICROS;
        let mut s = String::new();
        if days != 0 {
            let plural = if days.abs() != 1 { "s" } else { "" };
            s.push_str(&format!("{days} day{plural}, "));
        }
        s.push_str(&format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60));
        if micros != 0 {
            s.push_str(&format!(".{micros:06}"));
        }
        s
    }
    /// MATSim `hh:mm:ss` (hours may exceed 24).
    pub fn matsim_str(self) -> String {
        // mirrors divmod on float total_seconds followed by int() truncation
        let total = self.total_seconds();
        let hours = (total / 3600.0).floor();
        let remainder = total - hours * 3600.0;
        let minutes = (remainder / 60.0).floor();
        let seconds = remainder - minutes * 60.0;
        format!("{:02}:{:02}:{:02}", hours as i64, minutes as i64, seconds as i64)
    }
}

/// A finite float as `mantissa * 2^exponent`, exactly.
fn exact_ratio(f: f64) -> Option<(i128, i32)> {
    if !f.is_finite() {
        return None;
    }
    let bits = f.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let fraction = (bits & ((1u64 << 52) - 1)) as i128;
    let (mut mantissa, mut exponent) =
        if biased == 0 { (fraction, -1074) } else { (fraction | (1i128 << 52), biased - 1075) };
    if mantissa == 0 {
        return Some((0, 0));
    }
    while mantissa & 1 == 0 {
        mantissa >>= 1;
        exponent += 1;
    }
    Some((if bits >> 63 == 1 { -mantissa } else { mantissa }, exponent))
}

/// `a / b` rounded to the nearest integer, halves to even.
fn divide_nearest(a: i128, b: i128) -> i128 {
    let (a, b) = if b < 0 { (-a, -b) } else { (a, b) };
    let (q, r) = (a.div_euclid(b), a.rem_euclid(b));
    if 2 * r > b || (2 * r == b && q & 1 == 1) { q + 1 } else { q }
}

/// Microseconds in `value` units of `factor` microseconds: the whole part exactly, then the fraction,
/// with what is left over rounded half-to-even.
fn accumulate(value: f64, factor: i64) -> i64 {
    if !value.is_finite() {
        return round_half_even(value * factor as f64);
    }
    let whole = value.trunc();
    let fraction = value - whole;
    let mut sum = (whole as i128) * factor as i128;
    if fraction != 0.0 {
        let scaled = factor as f64 * fraction;
        let scaled_whole = scaled.trunc();
        let leftover = scaled - scaled_whole;
        sum += scaled_whole as i128;
        if leftover != 0.0 {
            let mut rounded = leftover.round();
            if (rounded - leftover).abs() == 0.5 {
                let odd = (sum & 1) as f64;
                rounded = 2.0 * ((leftover + odd) * 0.5).round() - odd;
            }
            sum += rounded as i128;
        }
    }
    sum.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

fn round_half_even(x: f64) -> i64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 {
        let t = x.trunc();
        if (t as i64) % 2 == 0 { t as i64 } else { r as i64 }
    } else {
        r as i64
    }
}

impl Time {
    /// The time this many minutes after the start of the day.
    pub fn from_minutes(m: i64) -> Time {
        Time(m * 60 * MICROS)
    }
    /// The time this many (possibly fractional) minutes after the start of the day.
    pub fn from_minutes_f64(m: f64) -> Time {
        Time(Delta::from_minutes_f64(m).0)
    }
    /// The time this many seconds after the start of the day.
    pub fn from_secs(s: i64) -> Time {
        Time(s * MICROS)
    }
    /// The time at the given hour, minute and second (hours may be 24 or more).
    pub fn from_hms(h: i64, m: i64, s: i64) -> Time {
        Time(Delta::from_hms(h, m, s).0)
    }
    /// Offset from the start of the first day.
    pub fn since_start(self) -> Delta {
        Delta(self.0)
    }
    /// Microseconds into the day .
    pub fn time_of_day(self) -> i64 {
        self.0.rem_euclid(DAY)
    }
    /// Hour of the day, 0 to 23.
    pub fn hour(self) -> i64 {
        self.time_of_day() / (3600 * MICROS)
    }
    /// Minute of the hour.
    pub fn minute(self) -> i64 {
        (self.time_of_day() / (60 * MICROS)) % 60
    }
    /// Second of the minute.
    pub fn second(self) -> i64 {
        (self.time_of_day() / MICROS) % 60
    }
    /// Microsecond of the second.
    pub fn microsecond(self) -> i64 {
        self.time_of_day() % MICROS
    }
    /// True at exactly 00:00 of any day.
    pub fn is_midnight(self) -> bool {
        self.time_of_day() == 0
    }
    /// `(year, month, day)` of this time, counting from 1900-01-01.
    pub fn date(self) -> (i64, u32, u32) {
        civil_from_days(days_from_civil(1900, 1, 1) + self.0.div_euclid(DAY))
    }
    /// The time of day as text, e.g. `08:00:00`.
    pub fn time_str(self) -> String {
        let mut s = format!("{:02}:{:02}:{:02}", self.hour(), self.minute(), self.second());
        if self.microsecond() != 0 {
            s.push_str(&format!(".{:06}", self.microsecond()));
        }
        s
    }
    /// The date as `1900-01-01`.
    pub fn date_str(self) -> String {
        let (y, m, d) = self.date();
        format!("{y:04}-{m:02}-{d:02}")
    }
    /// The date and time as text, e.g. `1900-01-01 08:00:00`.
    pub fn datetime_str(self) -> String {
        format!("{} {}", self.date_str(), self.time_str())
    }
    /// MATSim `hh:mm:ss` from start of simulation.
    pub fn matsim_str(self) -> String {
        self.since_start().matsim_str()
    }
    /// Seconds since start of the (current) day.
    pub fn seconds_of_day(self) -> i64 {
        self.time_of_day() / MICROS
    }
    /// Parse `%Y-%m-%d %H:%M:%S`.
    pub fn parse_datetime(s: &str) -> Result<Time> {
        let err = || PamError::InvalidValue(format!("time data '{s}' does not match format '%Y-%m-%d %H:%M:%S'"));
        let (date, time) = s.trim().split_once(' ').ok_or_else(err)?;
        let d: Vec<&str> = date.split('-').collect();
        let t: Vec<&str> = time.split(':').collect();
        if d.len() != 3 || t.len() != 3 {
            return Err(err());
        }
        let p = |x: &str| x.parse::<i64>().map_err(|_| err());
        let days = days_from_civil(p(d[0])?, p(d[1])? as u32, p(d[2])? as u32) - days_from_civil(1900, 1, 1);
        Ok(Time(days * DAY + Delta::from_hms(p(t[0])?, p(t[1])?, p(t[2])?).0))
    }
    /// Parse MATSim `hh:mm:ss` or `hh:mm` (hours may exceed 24).
    pub fn parse_matsim(s: &str) -> Result<Time> {
        Ok(Time(Delta::parse_matsim(s)?.0))
    }
}

impl Delta {
    /// Parse MATSim `hh:mm:ss` or `hh:mm`.
    pub fn parse_matsim(mt: &str) -> Result<Delta> {
        let units: Vec<&str> = mt.split(':').collect();
        let p = |x: &str| {
            x.trim()
                .parse::<i64>()
                .map_err(|_| PamError::InvalidValue(format!("invalid literal for int() with base 10: '{x}'")))
        };
        match units.len() {
            3 => Ok(Delta::from_hms(p(units[0])?, p(units[1])?, p(units[2])?)),
            2 => Ok(Delta::from_hms(p(units[0])?, p(units[1])?, 0)),
            _ => Err(PamError::InvalidInput(format!("Unrecognised timedelta format: {mt}"))),
        }
    }
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

impl Add<Delta> for Time {
    type Output = Time;
    fn add(self, d: Delta) -> Time {
        Time(self.0 + d.0)
    }
}
impl Sub<Delta> for Time {
    type Output = Time;
    fn sub(self, d: Delta) -> Time {
        Time(self.0 - d.0)
    }
}
impl Sub<Time> for Time {
    type Output = Delta;
    fn sub(self, t: Time) -> Delta {
        Delta(self.0 - t.0)
    }
}
impl AddAssign<Delta> for Time {
    fn add_assign(&mut self, d: Delta) {
        self.0 += d.0
    }
}
impl Add for Delta {
    type Output = Delta;
    fn add(self, d: Delta) -> Delta {
        Delta(self.0 + d.0)
    }
}
impl Sub for Delta {
    type Output = Delta;
    fn sub(self, d: Delta) -> Delta {
        Delta(self.0 - d.0)
    }
}
impl Neg for Delta {
    type Output = Delta;
    fn neg(self) -> Delta {
        Delta(-self.0)
    }
}
impl AddAssign for Delta {
    fn add_assign(&mut self, d: Delta) {
        self.0 += d.0
    }
}

/// Convert minutes to a time of day.
pub fn minutes_to_datetime(minutes: f64) -> Time {
    Time::from_minutes_f64(minutes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats() {
        assert_eq!(Delta::from_hours(8).to_text(), "8:00:00");
        assert_eq!(Delta::from_hours(24).to_text(), "1 day, 0:00:00");
        assert_eq!(Delta::from_secs(-60).to_text(), "-1 day, 23:59:00");
        assert_eq!(Time::from_hms(25, 1, 2).matsim_str(), "25:01:02");
        assert_eq!(Time::from_hms(25, 1, 2).datetime_str(), "1900-01-02 01:01:02");
        assert_eq!(Time::parse_datetime("1900-01-01 08:30:00").unwrap(), Time::from_hms(8, 30, 0));
        assert_eq!(Time::parse_datetime("1900-03-01 00:00:00").unwrap().date_str(), "1900-03-01");
        assert_eq!(Time::parse_matsim("26:00").unwrap(), Time::from_hms(26, 0, 0));
    }
}

#[cfg(test)]
mod exact_arithmetic {
    use super::*;

    /// Cases where rounding in floating point gives a different microsecond
    /// from exact arithmetic.
    #[test]
    fn durations_round_exactly() {
        assert_eq!(Delta(97449474378).div_f64(0.4444444444444444).0, 219261317351);
        assert_eq!(Delta(78915008775).div_f64(0.4).0, 197287521937);
        assert_eq!(Delta(22986284145).mul_f64(1.1666666666666667).0, 26817331503);
        assert_eq!(Delta(96349839861).mul_f64(0.16666666666666666).0, 16058306643);
        assert_eq!(Delta(31903824322).div_f64(0.00020080049683118018).0, 158883194142805);
        assert_eq!(Delta::from_minutes_f64(31832.209706525).0, 1909932582391);
        assert_eq!(Delta::from_minutes_f64(39028.31405115833).0, 2341698843069);
        assert_eq!(Delta::from_secs_f64(0.5).0, 500_000);
        assert_eq!(Delta(3).mul_f64(0.5).0, 2);
        assert_eq!(Delta(5).mul_f64(0.5).0, 2);
        assert_eq!(Delta(5).div_f64(2.0).0, 2);
        assert_eq!(Delta(7).div_f64(2.0).0, 4);
    }
}
