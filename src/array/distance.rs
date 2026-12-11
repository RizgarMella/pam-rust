//! Distances between encoded plans.

fn argmax(row: &[f64]) -> usize {
    let mut best = 0;
    for (i, v) in row.iter().enumerate() {
        if *v > row[best] {
            best = i;
        }
    }
    best
}

/// Share of time bins where the predicted class matches the actual class.
pub fn accuracy(actual: &[Vec<f64>], predicted: &[Vec<f64>]) -> f64 {
    assert_eq!(actual.len(), predicted.len());
    let correct = actual.iter().zip(predicted).filter(|(a, b)| argmax(a) == argmax(b)).count();
    correct as f64 / predicted.len() as f64
}

/// Cross entropy between actual (one-hot) and predicted (probability) arrays.
pub fn cross_entropy(actual: &[Vec<f64>], predicted: &[Vec<f64>]) -> f64 {
    assert_eq!(actual.len(), predicted.len());
    let epsilon = 1e-12;
    let mut total = 0.0;
    for (a, p) in actual.iter().zip(predicted) {
        for (x, y) in a.iter().zip(p) {
            total += x * y.clamp(epsilon, 1.0 - epsilon).ln();
        }
    }
    -total / actual.len() as f64
}
