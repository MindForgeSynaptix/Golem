//! Párové srovnání dvou variant na stejných úlohách.

/// Průměrný rozdíl a − b a jeho 95% interval (párový bootstrap, pevné semínko).
pub fn paired_ci(a: &[f64], b: &[f64]) -> (f64, f64, f64) {
    let d: Vec<f64> = a.iter().zip(b).map(|(x, y)| x - y).collect();
    if d.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut state = 0xD1B5_4A32_D192_ED03_u64;
    let mut below = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as usize % n
    };
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let mut m: Vec<f64> = (0..4000)
        .map(|_| {
            let s: Vec<f64> = (0..d.len()).map(|_| d[below(d.len())]).collect();
            mean(&s)
        })
        .collect();
    m.sort_by(f64::total_cmp);
    (mean(&d), m[100], m[3899])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_covers_the_difference() {
        let a: Vec<f64> = (0..30)
            .map(|i| if i % 5 == 0 { 0.0 } else { 1.0 })
            .collect();
        let b: Vec<f64> = (0..30)
            .map(|i| if i % 3 == 0 { 1.0 } else { 0.0 })
            .collect();
        let (d, lo, hi) = paired_ci(&a, &b);
        assert!(
            (d - (24.0 - 10.0) / 30.0).abs() < 1e-9 && lo > 0.0 && lo < d && d < hi,
            "{d} {lo} {hi}"
        );
        assert_eq!(paired_ci(&a, &a), (0.0, 0.0, 0.0));
        assert_eq!(paired_ci(&[], &[]), (0.0, 0.0, 0.0));
    }
}
