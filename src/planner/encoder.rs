//! Encoders of plans as per-minute sequences of activity codes.
use crate::activity::{Activity, Leg, Plan};
use crate::error::{PamError, Result};
use crate::time::Delta;
use crate::variables::START_OF_DAY;
use indexmap::IndexMap;

fn sorted_labels(labels: &[String], travel_act: &str) -> Vec<String> {
    let mut l: Vec<String> = labels.to_vec();
    if !l.iter().any(|x| x == travel_act) {
        l.push(travel_act.to_string());
    }
    l.sort();
    l.dedup();
    l
}

/// Encodes activity labels as single characters (`A`, `B`, ...), in sorted label order.
#[derive(Debug, Clone)]
pub struct StringCharacterEncoder {
    /// The labels, in code order.
    pub labels: Vec<String>,
    /// Character for each label.
    pub label_code: IndexMap<String, char>,
    /// Label for each character.
    pub code_label: IndexMap<char, String>,
}

impl StringCharacterEncoder {
    /// An encoder giving each label its own character.
    pub fn new(labels: &[String]) -> Self {
        let labels = sorted_labels(labels, "travel");
        let label_code: IndexMap<String, char> =
            labels.iter().enumerate().map(|(i, l)| (l.clone(), char::from_u32(i as u32 + 65).unwrap_or('?'))).collect();
        let code_label = label_code.iter().map(|(k, v)| (*v, k.clone())).collect();
        StringCharacterEncoder { labels, label_code, code_label }
    }
    /// The character for a label.
    pub fn encode(&self, label: &str) -> Result<char> {
        self.label_code.get(label).copied().ok_or_else(|| PamError::NotFound(format!("'{label}'")))
    }
    /// The label for a character.
    pub fn decode(&self, code: char) -> Result<&str> {
        self.code_label.get(&code).map(|s| s.as_str()).ok_or_else(|| PamError::NotFound(format!("'{code}'")))
    }
}

/// Encodes activity labels as integers, in sorted label order.
#[derive(Debug, Clone)]
pub struct StringIntEncoder {
    /// The labels, in code order.
    pub labels: Vec<String>,
}

impl StringIntEncoder {
    /// An encoder giving each label a number, counting from 0.
    pub fn new(labels: &[String]) -> Self {
        StringIntEncoder { labels: sorted_labels(labels, "travel") }
    }
    /// The number for a label.
    pub fn encode(&self, label: &str) -> Result<usize> {
        self.labels.iter().position(|l| l == label).ok_or_else(|| PamError::NotFound(format!("'{label}'")))
    }
    /// The label for a number.
    pub fn decode(&self, code: usize) -> Result<&str> {
        self.labels.get(code).map(|s| s.as_str()).ok_or_else(|| PamError::NotFound(format!("{code}")))
    }
}

fn decode_sequence<'a>(codes: impl Iterator<Item = Result<&'a str>>) -> Result<Plan> {
    let mut plan = Plan::new();
    let mut start_time = START_OF_DAY;
    let mut current: Option<(String, i64)> = None;
    let mut seq = 0i32;
    let flush =
        |plan: &mut Plan, act: &str, minutes: i64, start_time: &mut crate::time::Time, seq: &mut i32| -> Result<()> {
            let duration = Delta::from_minutes(minutes);
            if act == "travel" {
                plan.add(Leg {
                    seq: Some(*seq),
                    start_time: *start_time,
                    end_time: *start_time + duration,
                    ..Default::default()
                })?;
            } else {
                plan.add(Activity {
                    seq: Some(*seq),
                    act: Some(act.into()),
                    start_time: *start_time,
                    end_time: *start_time + duration,
                    ..Default::default()
                })?;
            }
            *start_time += duration;
            *seq += 1;
            Ok(())
        };
    for code in codes {
        let label = code?;
        match &mut current {
            Some((l, n)) if l == label => *n += 1,
            _ => {
                if let Some((l, n)) = current.take() {
                    flush(&mut plan, &l, n, &mut start_time, &mut seq)?;
                }
                current = Some((label.to_string(), 1));
            }
        }
    }
    if let Some((l, n)) = current {
        flush(&mut plan, &l, n, &mut start_time, &mut seq)?;
    }
    Ok(plan)
}

/// Encodes a plan as a string with one character per minute.
#[derive(Debug, Clone)]
pub struct PlanCharacterEncoder {
    /// Encodes activity types (and `travel`) as characters.
    pub activity_encoder: StringCharacterEncoder,
}

impl PlanCharacterEncoder {
    /// An encoder for plans with the given activity types.
    pub fn new(labels: &[String]) -> Self {
        PlanCharacterEncoder { activity_encoder: StringCharacterEncoder::new(labels) }
    }
    /// The plan as a string with one character per minute (1,440 for a full day), each naming
    /// what is being done in that minute.
    pub fn encode(&self, plan: &Plan) -> Result<String> {
        let mut encoded = String::new();
        for c in &plan.day {
            let minutes = (c.duration().0 as f64 / Delta::from_minutes(1).0 as f64) as i64;
            let code = self.activity_encoder.encode(c.act())?;
            for _ in 0..minutes.max(0) {
                encoded.push(code);
            }
        }
        Ok(encoded)
    }
    /// A plan from its per-minute string: runs of the same character become components.
    pub fn decode(&self, encoded: &str) -> Result<Plan> {
        decode_sequence(encoded.chars().map(|c| self.activity_encoder.decode(c)))
    }
}

/// Encodes a plan as a boolean matrix of shape `(labels, minutes)`.
#[derive(Debug, Clone)]
pub struct PlanOneHotEncoder {
    /// Encodes activity types (and `travel`) as numbers.
    pub activity_encoder: StringIntEncoder,
}

impl PlanOneHotEncoder {
    /// An encoder for plans with the given activity types.
    pub fn new(labels: &[String]) -> Self {
        PlanOneHotEncoder { activity_encoder: StringIntEncoder::new(labels) }
    }
    /// The plan as a table with a row per minute and a column per activity type, true where that
    /// activity is being done.
    pub fn encode(&self, plan: &Plan) -> Result<Vec<Vec<bool>>> {
        let minute = Delta::from_minutes(1).0 as f64;
        let to_min = |t: crate::time::Time| ((t - START_OF_DAY).0 as f64 / minute) as i64;
        let duration = plan.day.last().map(|c| to_min(c.end_time())).unwrap_or(0).max(0) as usize;
        let mut encoded = vec![vec![false; duration]; self.activity_encoder.labels.len()];
        for c in &plan.day {
            let (s, e) = (to_min(c.start_time()).max(0) as usize, to_min(c.end_time()).max(0) as usize);
            let idx = self.activity_encoder.encode(c.act())?;
            for cell in encoded[idx].iter_mut().take(e.min(duration)).skip(s) {
                *cell = true;
            }
        }
        Ok(encoded)
    }
    /// A plan from its per-minute table.
    pub fn decode(&self, encoded: &[Vec<bool>]) -> Result<Plan> {
        let minutes = encoded.first().map(|r| r.len()).unwrap_or(0);
        let argmax = |m: usize| encoded.iter().position(|row| row[m]).unwrap_or(0);
        decode_sequence((0..minutes).map(|m| self.activity_encoder.decode(argmax(m))))
    }
}

/// Encodes many plans as character strings.
#[derive(Debug, Clone)]
pub struct PlansCharacterEncoder {
    /// Encodes one plan.
    pub plan_encoder: PlanCharacterEncoder,
}

impl PlansCharacterEncoder {
    /// An encoder for plans with the given activity types.
    pub fn new(activity_classes: &[String]) -> Self {
        PlansCharacterEncoder { plan_encoder: PlanCharacterEncoder::new(activity_classes) }
    }
    /// Each plan as a per-minute string.
    pub fn encode(&self, plans: &[&Plan]) -> Result<Vec<String>> {
        plans.iter().map(|p| self.plan_encoder.encode(p)).collect()
    }
}

/// Encodes many plans as one-hot matrices.
#[derive(Debug, Clone)]
pub struct PlansOneHotEncoder {
    /// Encodes one plan.
    pub plan_encoder: PlanOneHotEncoder,
}

impl PlansOneHotEncoder {
    /// An encoder for plans with the given activity types.
    pub fn new(activity_classes: &[String]) -> Self {
        PlansOneHotEncoder { plan_encoder: PlanOneHotEncoder::new(activity_classes) }
    }
    /// Each plan as a per-minute table.
    pub fn encode(&self, plans: &[&Plan]) -> Result<Vec<Vec<Vec<bool>>>> {
        plans.iter().map(|p| self.plan_encoder.encode(p)).collect()
    }
}
