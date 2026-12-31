use serde_json::Value;
use soilmotif_core::SplineFidelity::{MassWeighted, Unweighted};
use soilmotif_r::mpspline::{eval_csr, fit_csr, interval_means_csr, stock_csr, Csr};

fn golden() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden/mpspline_parity.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[derive(Default)]
struct Cols {
    top: Vec<f64>,
    bottom: Vec<f64>,
    value: Vec<f64>,
    offsets: Vec<usize>,
}

impl Cols {
    fn new() -> Self {
        Cols {
            offsets: vec![0],
            ..Default::default()
        }
    }
    fn push(&mut self, rows: &[(f64, f64, f64)]) {
        for &(t, b, v) in rows {
            self.top.push(t);
            self.bottom.push(b);
            self.value.push(v);
        }
        self.offsets.push(self.value.len());
    }
    fn csr<'a>(&'a self, bd: Option<&'a [f64]>, rf: Option<&'a [f64]>) -> Csr<'a> {
        Csr {
            top: &self.top,
            bottom: &self.bottom,
            value: &self.value,
            group_offsets: &self.offsets,
            bd,
            rf,
        }
    }
}

fn rows(case: &Value) -> Vec<(f64, f64, f64)> {
    case["inputs"]["horizons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["top_cm"].as_f64().unwrap(),
                h["bottom_cm"].as_f64().unwrap(),
                h["mean"].as_f64().unwrap(),
            )
        })
        .collect()
}

const JACOBS: [(f64, f64, f64); 7] = [
    (0.0, 18.0, 7.0),
    (18.0, 43.0, 6.0),
    (43.0, 79.0, 39.0),
    (79.0, 130.0, 41.0),
    (130.0, 153.0, 51.0),
    (153.0, 156.0, 50.0),
    (156.0, 213.0, 47.0),
];

#[test]
fn parity_cases_one_csr_call() {
    let g = golden();
    let cases = g["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 6);
    let mut cols = Cols::new();
    let mut lambda = vec![];
    for c in cases {
        cols.push(&rows(c));
        lambda.push(c["inputs"]["lam"].as_f64().unwrap());
    }
    let fit = fit_csr(&cols.csr(None, None), &lambda, Unweighted).unwrap();
    let depths: Vec<f64> = (0..213).map(|i| i as f64 + 0.5).collect();
    let est = eval_csr(&fit, &depths, 0.0, 1000.0).unwrap();
    // (max abs, max rel, worst d - (1e-6 + 1e-4 |ref|)) over jacobs / toy
    let mut stats = [(0.0f64, 0.0f64, f64::MIN); 2];
    for (p, c) in cases.iter().enumerate() {
        let pred = c["expected"]["predictions_at_midpoints"]
            .as_array()
            .unwrap();
        let s = &mut stats[usize::from(c["name"].as_str().unwrap().starts_with("toy"))];
        for (j, r) in pred.iter().enumerate() {
            let r = r.as_f64().unwrap();
            let d = (est[p * depths.len() + j] - r).abs();
            assert!(d.is_finite());
            s.0 = s.0.max(d);
            s.1 = s.1.max(d / r.abs().max(1e-12));
            s.2 = s.2.max(d - (1e-6 + 1e-4 * r.abs()));
        }
    }
    println!(
        "jacobs2000 1cm: max abs {:e} max rel {:e} worst margin {:e}",
        stats[0].0, stats[0].1, stats[0].2
    );
    println!(
        "toy        1cm: max abs {:e} max rel {:e} worst margin {:e}",
        stats[1].0, stats[1].1, stats[1].2
    );
    assert!(
        stats[0].2 <= 0.0 && stats[1].2 <= 0.0,
        "exceeds 1e-6 + 1e-4*ref"
    );
    // interval means are finite inside the extent, NaN beyond it
    let iv = interval_means_csr(&fit, &[0.0, 5.0, 15.0, 400.0], 0.0, 1000.0).unwrap();
    assert!(iv[0].is_finite() && iv[1].is_finite() && iv[2].is_nan());
}

#[test]
fn gapped_profile_matches_outside_gap() {
    let mut full = Cols::new();
    full.push(&JACOBS);
    let mut gapped = Cols::new();
    let mut r = JACOBS.to_vec();
    r.remove(3); // gap 79..130
    gapped.push(&r);
    let depths: Vec<f64> = (0..213).map(|i| i as f64 + 0.5).collect();
    let a = fit_csr(&full.csr(None, None), &[0.0], Unweighted).unwrap();
    let b = fit_csr(&gapped.csr(None, None), &[0.0], Unweighted).unwrap();
    let ea = eval_csr(&a, &depths, 0.0, 1000.0).unwrap();
    let eb = eval_csr(&b, &depths, 0.0, 1000.0).unwrap();
    assert!(eb.iter().all(|x| x.is_finite()));
    // slopes use neighbours, so values shift near the gap; check the data is
    // honoured instead: retained horizon means recovered, and a loose match
    // away from the gap.
    for &(t, bt, v) in &r {
        let m: Vec<f64> = (t as usize..bt as usize).map(|i| eb[i]).collect();
        let mean = m.iter().sum::<f64>() / m.len() as f64;
        assert!((mean - v).abs() < 1e-2, "horizon {t}-{bt}: {mean} vs {v}");
    }
    for j in 0..30 {
        assert!(
            (ea[j] - eb[j]).abs() < 0.5,
            "depth {j}: {} vs {}",
            ea[j],
            eb[j]
        );
    }
}

fn stock_profile() -> (Cols, Vec<f64>, Vec<f64>, Vec<f64>) {
    let mut c = Cols::new();
    c.push(&[(0.0, 20.0, 30.0), (20.0, 50.0, 12.5), (50.0, 100.0, 4.0)]);
    let bd = vec![1.0, 1.25, 1.5];
    let rf = vec![0.0, 0.5, 0.25];
    let dm: Vec<f64> = (0..3)
        .map(|i| (c.bottom[i] - c.top[i]) * bd[i] * (1.0 - rf[i]))
        .collect();
    (c, bd, rf, dm)
}

#[test]
fn stock_conserves_whole_profile() {
    let (c, bd, rf, dm) = stock_profile();
    let expected: f64 = 0.1 * dm.iter().zip(&c.value).map(|(m, v)| m * v).sum::<f64>();
    for lam in [0.0, 0.1, 1.0] {
        let s = stock_csr(&c.csr(Some(&bd), Some(&rf)), &[lam], 0.0, 100.0).unwrap();
        let rel = (s[0] - expected).abs() / expected;
        println!("stock lambda {lam}: rel err {rel:e}");
        assert!(rel <= 1e-7, "lambda {lam}: {rel}");
    }
}

#[test]
fn stock_partial_range_constant_profile() {
    let mut c = Cols::new();
    c.push(&[(0.0, 50.0, 10.0), (50.0, 100.0, 10.0)]);
    let (bd, rf) = (vec![1.0, 1.0], vec![0.0, 0.0]);
    let s = stock_csr(&c.csr(Some(&bd), Some(&rf)), &[0.0], 10.0, 40.0).unwrap();
    // 0.1 * 10 g/kg * 1 g/cm3 * 30 cm
    assert!((s[0] - 30.0).abs() < 1e-5, "{}", s[0]);
}

#[test]
fn mass_weighted_fit_needs_bd_rf() {
    let (c, bd, rf, _) = stock_profile();
    assert!(fit_csr(&c.csr(None, None), &[0.0], MassWeighted)
        .unwrap_err()
        .0
        .contains("profile 0"));
    let f = fit_csr(&c.csr(Some(&bd), Some(&rf)), &[0.0], MassWeighted).unwrap();
    assert_eq!(f.seg_offsets, vec![0, 3]);
}

#[test]
fn csr_validation_errors_name_the_profile() {
    let mut c = Cols::new();
    c.push(&[(0.0, 10.0, 1.0)]);
    c.push(&[(0.0, 10.0, 2.0), (10.0, 20.0, 3.0)]);
    let run = |c: &Cols| {
        fit_csr(&c.csr(None, None), &[0.0], Unweighted)
            .unwrap_err()
            .0
    };
    assert!(fit_csr(&c.csr(None, None), &[0.0], Unweighted).is_ok());

    let mut b = Cols {
        offsets: vec![0, 2, 3],
        ..clone(&c)
    };
    assert!(run(&b).contains("profile 0"), "{}", run(&b)); // overlapping horizons in profile 0
    b.offsets = vec![1, 3];
    assert!(run(&b).contains("start at 0"));
    b.offsets = vec![0, 2];
    assert!(run(&b).contains("end at"));
    b.offsets = vec![0, 2, 1, 3];
    assert!(run(&b).contains("profile 1: group_offsets decrease"));
    b.offsets = vec![0, 0, 3];
    assert!(run(&b).contains("profile 0: no horizons"));
    b.offsets = vec![0];
    assert!(run(&b).contains("group_offsets"));

    let mut b = clone(&c);
    b.value[2] = f64::NAN;
    assert!(run(&b).contains("profile 1: non-finite"));
    let mut b = clone(&c);
    b.bottom.pop();
    assert!(run(&b).contains("equal length"));
    let mut b = clone(&c);
    b.bottom[0] = 0.0; // top >= bottom
    assert!(run(&b).contains("profile 0"));

    let mut big = Cols::new();
    big.push(
        &(0..65)
            .map(|i| (i as f64, i as f64 + 1.0, 1.0))
            .collect::<Vec<_>>(),
    );
    assert!(run(&big).contains("profile 0: 65 horizons"));

    assert!(fit_csr(&c.csr(None, None), &[0.0, 1.0, 2.0], Unweighted)
        .unwrap_err()
        .0
        .contains("lambda"));

    // stock: gap or non-zero origin
    let mut g = Cols::new();
    g.push(&[(0.0, 10.0, 1.0)]);
    g.push(&[(5.0, 10.0, 1.0)]);
    let (bd, rf) = (vec![1.0; 2], vec![0.0; 2]);
    let e = stock_csr(&g.csr(Some(&bd), Some(&rf)), &[0.0], 0.0, 10.0)
        .unwrap_err()
        .0;
    assert!(e.contains("profile 1") && e.contains("contiguous"), "{e}");
}

fn clone(c: &Cols) -> Cols {
    Cols {
        top: c.top.clone(),
        bottom: c.bottom.clone(),
        value: c.value.clone(),
        offsets: c.offsets.clone(),
    }
}
