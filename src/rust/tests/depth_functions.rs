use soilmotif_core::depth_function::{self as core, DepthFunctionKind as Kind};
use soilmotif_r::depth_functions::{eval_rows, family_kind, Quantity, Rows};

const QUANTITIES: [Quantity; 3] = [Quantity::Value, Quantity::Mean, Quantity::Integral];

/// One valid parameter set per family, in core order.
fn families() -> [(Kind, Vec<f64>); 4] {
    [
        (Kind::Constant, vec![5.0]),
        (Kind::Linear, vec![2.0, 0.5]),
        (Kind::Exponential, vec![3.0, 4.0, 30.0]),
        (Kind::Gaussian, vec![3.0, 4.0, 60.0, 10.0]),
    ]
}

/// Position of the `length` or `width` parameter, where one exists.
fn scale_index(kind: Kind) -> Option<usize> {
    match kind {
        Kind::Exponential => Some(2),
        Kind::Gaussian => Some(3),
        Kind::Constant | Kind::Linear => None,
    }
}

fn cols(params: &[f64]) -> Vec<Vec<f64>> {
    params.iter().map(|&v| vec![v]).collect()
}

fn refs(cols: &[Vec<f64>]) -> Vec<&[f64]> {
    cols.iter().map(Vec::as_slice).collect()
}

/// One row. `top` is the depth for `Value`; `bottom` is ignored for `Value`.
fn row(q: Quantity, kind: Kind, top: f64, bottom: f64, params: &[f64]) -> Rows {
    let c = cols(params);
    let r = refs(&c);
    let bottoms = [bottom];
    let second = (q != Quantity::Value).then_some(&bottoms[..]);
    eval_rows(q, kind, &[top], second, &r).unwrap()
}

/// Direct core call for the same row, the source of truth for valid rows.
fn core_row(q: Quantity, kind: Kind, top: f64, bottom: f64, params: &[f64]) -> f64 {
    let mut out = [0.0];
    match q {
        Quantity::Value => core::evaluate(kind, &[top], params, &mut out),
        Quantity::Mean => core::interval_mean(kind, &[top], &[bottom], params, &mut out),
        Quantity::Integral => core::interval_integral(kind, &[top], &[bottom], params, &mut out),
    }
    .unwrap();
    out[0]
}

fn expect(got: Rows, value: f64, invalid: usize, label: &str) {
    assert_eq!(got.values.len(), 1, "{label}");
    let v = got.values[0];
    assert!(
        (v.is_nan() && value.is_nan()) || v.to_bits() == value.to_bits(),
        "{label}: got {v}, want {value}"
    );
    assert_eq!(got.invalid, invalid, "{label}");
}

#[test]
fn golden_in_scope_rows_match_through_eval_rows() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden/motif_reference.csv"
    );
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some("motif,case,row,parameters,depth,point,a,b,integral,average")
    );
    let mut rows = 0;
    // Largest scaled error per column: point, integral, average.
    let mut worst = [0.0_f64; 3];
    for line in lines {
        let f: Vec<&str> = line.split(',').collect();
        let Some((family, params)) = golden_case(f[0], f[3]) else {
            continue;
        };
        rows += 1;
        let num = |i: usize| f[i].parse::<f64>().unwrap();
        let kind = family_kind(family).unwrap();
        let c = cols(&params);
        let r = refs(&c);
        let (depth, a, b) = (num(4), num(6), num(7));
        let got = [
            eval_rows(Quantity::Value, kind, &[depth], None, &r).unwrap(),
            eval_rows(Quantity::Integral, kind, &[a], Some(&[b][..]), &r).unwrap(),
            eval_rows(Quantity::Mean, kind, &[a], Some(&[b][..]), &r).unwrap(),
        ];
        let want = [num(5), num(8), num(9)];
        for (column, (g, w)) in got.iter().zip(want).enumerate() {
            assert_eq!(g.invalid, 0, "{line}");
            let scaled = (g.values[0] - w).abs() / w.abs().max(1.0);
            assert!(
                scaled <= 1e-10,
                "{line}: column {column}: {} vs {w}",
                g.values[0]
            );
            worst[column] = worst[column].max(scaled);
        }
    }
    assert_eq!(rows, 30);
    eprintln!(
        "largest scaled error over {rows} rows: point {:e}, integral {:e}, average {:e}",
        worst[0], worst[1], worst[2]
    );
}

/// Golden motif and parameter string to a family and parameters in core order.
/// Returns `None` for motifs outside the 30 in-scope rows.
fn golden_case(motif: &str, parameters: &str) -> Option<(&'static str, Vec<f64>)> {
    let value = |key: &str| -> f64 {
        parameters
            .split(';')
            .find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                (k == key).then(|| v.parse::<f64>().unwrap())
            })
            .unwrap_or_else(|| panic!("missing `{key}` in `{parameters}`"))
    };
    Some(match motif {
        "M0" => ("constant", vec![value("B")]),
        "M1" => ("linear", vec![value("B"), value("s")]),
        "M2" => ("linear", vec![value("B"), -value("s")]),
        "M3" => ("decay", vec![value("B"), value("A"), value("L")]),
        "M5" => ("bell", vec![value("B"), value("A"), value("c"), value("w")]),
        "M6" => (
            "bell",
            vec![value("B"), -value("A"), value("c"), value("w")],
        ),
        _ => return None,
    })
}

#[test]
fn valid_rows_equal_the_core_for_every_family() {
    for (kind, base) in families() {
        for q in QUANTITIES {
            let (top, bottom) = match q {
                Quantity::Value => (15.0, 15.0),
                _ => (10.0, 20.0),
            };
            let want = core_row(q, kind, top, bottom, &base);
            expect(
                row(q, kind, top, bottom, &base),
                want,
                0,
                &format!("{kind:?} {q:?} valid"),
            );
        }
    }
}

#[test]
fn nan_in_any_input_is_missing_and_not_counted() {
    for (kind, base) in families() {
        for q in QUANTITIES {
            let label = format!("{kind:?} {q:?}");
            // Depth or top.
            expect(
                row(q, kind, f64::NAN, 20.0, &base),
                f64::NAN,
                0,
                &format!("{label} NaN top"),
            );
            if q != Quantity::Value {
                expect(
                    row(q, kind, 10.0, f64::NAN, &base),
                    f64::NAN,
                    0,
                    &format!("{label} NaN bottom"),
                );
            }
            for p in 0..base.len() {
                let mut bad = base.clone();
                bad[p] = f64::NAN;
                expect(
                    row(q, kind, 10.0, 20.0, &bad),
                    f64::NAN,
                    0,
                    &format!("{label} NaN param {p}"),
                );
            }
        }
    }
}

#[test]
fn infinite_limits_are_invalid_and_counted() {
    for (kind, base) in families() {
        for q in QUANTITIES {
            for inf in [f64::INFINITY, f64::NEG_INFINITY] {
                let label = format!("{kind:?} {q:?} {inf}");
                expect(
                    row(q, kind, inf, 20.0, &base),
                    f64::NAN,
                    1,
                    &format!("{label} top"),
                );
                if q != Quantity::Value {
                    // Top finite and below bottom, so only the bottom is infinite.
                    expect(
                        row(q, kind, 10.0, inf, &base),
                        f64::NAN,
                        1,
                        &format!("{label} bottom"),
                    );
                }
            }
        }
    }
}

#[test]
fn infinite_parameters_are_invalid_in_every_position() {
    for (kind, base) in families() {
        for q in QUANTITIES {
            for p in 0..base.len() {
                for inf in [f64::INFINITY, f64::NEG_INFINITY] {
                    let mut bad = base.clone();
                    bad[p] = inf;
                    expect(
                        row(q, kind, 10.0, 20.0, &bad),
                        f64::NAN,
                        1,
                        &format!("{kind:?} {q:?} param {p} = {inf}"),
                    );
                }
            }
        }
    }
}

#[test]
fn top_above_bottom_is_invalid_for_mean_and_integral() {
    for (kind, base) in families() {
        for q in [Quantity::Mean, Quantity::Integral] {
            expect(
                row(q, kind, 20.0, 10.0, &base),
                f64::NAN,
                1,
                &format!("{kind:?} {q:?} reversed"),
            );
        }
    }
}

#[test]
fn zero_thickness_mean_is_nan_and_integral_is_zero() {
    for (kind, base) in families() {
        expect(
            row(Quantity::Mean, kind, 12.0, 12.0, &base),
            f64::NAN,
            0,
            &format!("{kind:?} mean"),
        );
        expect(
            row(Quantity::Integral, kind, 12.0, 12.0, &base),
            0.0,
            0,
            &format!("{kind:?} integral"),
        );
    }
}

#[test]
fn bad_scale_is_invalid_for_every_quantity_and_zero_thickness() {
    for (kind, base) in families() {
        let Some(p) = scale_index(kind) else { continue };
        for bad_scale in [0.0, -1.0] {
            let mut bad = base.clone();
            bad[p] = bad_scale;
            for q in QUANTITIES {
                let label = format!("{kind:?} {q:?} scale {bad_scale}");
                expect(row(q, kind, 10.0, 20.0, &bad), f64::NAN, 1, &label);
                if q != Quantity::Value {
                    // Invalid wins over zero thickness, for mean and integral alike.
                    expect(
                        row(q, kind, 12.0, 12.0, &bad),
                        f64::NAN,
                        1,
                        &format!("{label} zero-thickness"),
                    );
                }
            }
        }
    }
}

#[test]
fn missing_scale_with_bad_limits_is_missing() {
    // NaN wins over every other problem in the same row.
    for (kind, base) in families() {
        let Some(p) = scale_index(kind) else { continue };
        for q in QUANTITIES {
            let mut bad = base.clone();
            bad[p] = f64::NAN;
            expect(
                row(q, kind, f64::INFINITY, 20.0, &bad),
                f64::NAN,
                0,
                &format!("{kind:?} {q:?} NaN scale, inf top"),
            );
            bad[p] = 0.0;
            expect(
                row(q, kind, f64::NAN, 20.0, &bad),
                f64::NAN,
                0,
                &format!("{kind:?} {q:?} NaN top, zero scale"),
            );
        }
    }
}

#[test]
fn valid_row_that_overflows_is_not_invalid() {
    let r = row(Quantity::Value, Kind::Linear, 10.0, 0.0, &[1e308, 1e308]);
    assert!(r.values[0].is_infinite());
    assert_eq!(r.invalid, 0);
    let r = row(Quantity::Mean, Kind::Linear, 10.0, 20.0, &[1e308, 1e308]);
    assert!(r.values[0].is_infinite());
    assert_eq!(r.invalid, 0);
}

#[test]
fn bad_rows_do_not_change_valid_rows() {
    for (kind, base) in families() {
        for q in QUANTITIES {
            let alone = row(q, kind, 10.0, 20.0, &base);
            // Rows 0 and 2 are valid and identical; row 1 is infinite; row 3 is
            // reversed for mean and integral; row 4 has a NaN bottom for mean and
            // integral. Value ignores bottoms, so row 3 is valid there.
            let tops = [10.0, f64::INFINITY, 10.0, 25.0, 10.0];
            let bottoms = [20.0, 30.0, 20.0, 20.0, f64::NAN];
            let c = cols(&base);
            let r = refs(&c);
            let second = (q != Quantity::Value).then_some(&bottoms[..]);
            let mixed = eval_rows(q, kind, &tops, second, &r).unwrap();
            let want_invalid = if q == Quantity::Value { 1 } else { 2 };
            assert_eq!(mixed.invalid, want_invalid, "{kind:?} {q:?}");
            assert_eq!(
                mixed.values[0].to_bits(),
                alone.values[0].to_bits(),
                "{kind:?} {q:?}"
            );
            assert_eq!(
                mixed.values[2].to_bits(),
                alone.values[0].to_bits(),
                "{kind:?} {q:?}"
            );
        }
    }
}

#[test]
fn scalar_and_per_row_params_agree() {
    for (kind, base) in families() {
        let tops = [10.0, 11.0, 12.0];
        let bottoms = [20.0, 21.0, 22.0];
        let per_row: Vec<Vec<f64>> = (0..base.len())
            .map(|j| (0..3).map(|i| base[j] * (1.0 + 0.1 * i as f64)).collect())
            .collect();
        let per_row_refs = refs(&per_row);
        let scalar = cols(&base);
        let scalar_refs = refs(&scalar);
        for q in QUANTITIES {
            let second = (q != Quantity::Value).then_some(&bottoms[..]);
            let vec_out = eval_rows(q, kind, &tops, second, &per_row_refs).unwrap();
            assert_eq!(vec_out.invalid, 0);
            for i in 0..3 {
                let p_i: Vec<f64> = per_row.iter().map(|col| col[i]).collect();
                let single = row(q, kind, tops[i], bottoms[i], &p_i);
                assert_eq!(
                    vec_out.values[i].to_bits(),
                    single.values[0].to_bits(),
                    "{kind:?} {q:?} row {i}"
                );
            }
            let scalar_out = eval_rows(q, kind, &tops, second, &scalar_refs).unwrap();
            for i in 0..3 {
                let single = row(q, kind, tops[i], bottoms[i], &base);
                assert_eq!(
                    scalar_out.values[i].to_bits(),
                    single.values[0].to_bits(),
                    "{kind:?} {q:?} scalar {i}"
                );
            }
        }
    }
}

#[test]
fn length_rules_recycle_and_reject() {
    let (kind, base) = (Kind::Linear, vec![2.0, 0.5]);
    let c = cols(&base);
    let r = refs(&c);
    // Length 1 recycles.
    let got = eval_rows(Quantity::Value, kind, &[1.0, 2.0, 3.0], None, &r).unwrap();
    assert_eq!(got.values.len(), 3);
    // Zero length with others 0 or 1 gives an empty result.
    let empty: [f64; 0] = [];
    assert_eq!(
        eval_rows(Quantity::Value, kind, &empty, None, &r)
            .unwrap()
            .values
            .len(),
        0
    );
    let slope_one = [0.5];
    let empty_params = [&[][..], &slope_one[..]];
    let got = eval_rows(Quantity::Value, kind, &[1.0], None, &empty_params).unwrap();
    assert!(got.values.is_empty());
    assert_eq!(got.invalid, 0);
    let got = eval_rows(Quantity::Mean, kind, &empty, Some(&empty[..]), &r).unwrap();
    assert!(got.values.is_empty());

    // Zero length with a length greater than one is an error naming the lengths.
    let three = [1.0, 2.0, 3.0];
    let err = eval_rows(
        Quantity::Value,
        kind,
        &empty,
        None,
        &[&three[..], &slope_one[..]],
    )
    .unwrap_err();
    assert!(
        err.contains("depths 0") && err.contains("surface 3"),
        "{err}"
    );

    // Mismatched lengths name the arguments and their lengths.
    let two = [1.0, 2.0];
    let err = eval_rows(Quantity::Mean, kind, &three, Some(&two[..]), &r).unwrap_err();
    assert!(err.contains("tops 3") && err.contains("bottoms 2"), "{err}");
    let err = eval_rows(Quantity::Value, kind, &two, None, &[&three[..], &[0.5][..]]).unwrap_err();
    assert!(
        err.contains("surface 3") && err.contains("depths 2"),
        "{err}"
    );
    let err = eval_rows(
        Quantity::Value,
        kind,
        &three,
        None,
        &[&[1.0, 2.0][..], &[0.5][..]],
    )
    .unwrap_err();
    assert!(
        err.contains("surface 2") && err.contains("depths 3"),
        "{err}"
    );
}

#[test]
fn pairing_and_parameter_count_are_errors() {
    let (kind, base) = (Kind::Linear, vec![2.0, 0.5]);
    let c = cols(&base);
    let r = refs(&c);
    assert!(eval_rows(Quantity::Value, kind, &[10.0], Some(&[20.0][..]), &r).is_err());
    assert!(eval_rows(Quantity::Mean, kind, &[10.0], None, &r).is_err());
    assert!(eval_rows(Quantity::Integral, kind, &[10.0], None, &r).is_err());
    let one = [2.0];
    assert!(eval_rows(Quantity::Value, kind, &[10.0], None, &[&one[..]]).is_err());
    assert!(eval_rows(
        Quantity::Value,
        kind,
        &[10.0],
        None,
        &[&one[..], &one[..], &one[..]]
    )
    .is_err());
}

#[test]
fn family_names_map_to_core_kinds() {
    assert_eq!(family_kind("constant"), Some(Kind::Constant));
    assert_eq!(family_kind("linear"), Some(Kind::Linear));
    assert_eq!(family_kind("decay"), Some(Kind::Exponential));
    assert_eq!(family_kind("bell"), Some(Kind::Gaussian));
    for bad in ["exponential", "peak", "dec", ""] {
        assert_eq!(family_kind(bad), None, "{bad}");
    }
}
