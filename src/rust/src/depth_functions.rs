//! Physical depth functions as R rows: values, interval means and integrals.
//!
//! The row rules follow the R contract: a row with a missing (NaN) input is
//! missing; otherwise an infinite input, `top > bottom`, or a bad parameter
//! (`length`/`width` <= 0, or any non-finite parameter) is invalid. Missing
//! and invalid rows and zero-thickness means are `NaN` here; the R layer turns
//! them into `NA`. Only invalid rows are counted. Each row goes through the
//! core one at a time, so a row's value never depends on the other rows.

use soilmotif_core::depth_function::{self as core, DepthFunctionKind as Kind};

/// What to evaluate at each row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quantity {
    /// Point value at `first` (depths); `second` must be `None`.
    Value,
    /// Interval mean over `[first, second]`.
    Mean,
    /// Interval integral over `[first, second]`.
    Integral,
}

/// Row results and the count of invalid rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Rows {
    pub values: Vec<f64>,
    pub invalid: usize,
}

/// Family name from the R contract to its core kind.
pub fn family_kind(family: &str) -> Option<Kind> {
    match family {
        "constant" => Some(Kind::Constant),
        "linear" => Some(Kind::Linear),
        "decay" => Some(Kind::Exponential),
        "bell" => Some(Kind::Gaussian),
        _ => None,
    }
}

fn parameter_names(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Constant => &["value"],
        Kind::Linear => &["surface", "slope"],
        Kind::Exponential => &["baseline", "amplitude", "length"],
        Kind::Gaussian => &["baseline", "amplitude", "center", "width"],
    }
}

/// Evaluate `quantity` for each row.
///
/// `params` holds one slice per parameter in core order. Each argument has
/// length 1 (recycled) or `n`; if any argument has length 0, the result is
/// empty when every other argument has length 0 or 1.
pub fn eval_rows(
    quantity: Quantity,
    kind: Kind,
    first: &[f64],
    second: Option<&[f64]>,
    params: &[&[f64]],
) -> Result<Rows, String> {
    match (quantity, second.is_some()) {
        (Quantity::Value, true) => return Err("bottoms must be NULL for \"value\"".into()),
        (Quantity::Mean | Quantity::Integral, false) => {
            return Err("bottoms are required for \"mean\" and \"integral\"".into())
        }
        _ => {}
    }
    if params.len() != kind.parameter_count() {
        return Err(format!(
            "expected {} parameters, got {}",
            kind.parameter_count(),
            params.len()
        ));
    }

    let first_name = if quantity == Quantity::Value {
        "depths"
    } else {
        "tops"
    };
    let mut args: Vec<(&str, usize)> = vec![(first_name, first.len())];
    if let Some(bottoms) = second {
        args.push(("bottoms", bottoms.len()));
    }
    for (name, p) in parameter_names(kind).iter().zip(params) {
        args.push((name, p.len()));
    }
    let n = args.iter().map(|a| a.1).max().unwrap_or(0);
    let length_error = || {
        let listed: Vec<String> = args
            .iter()
            .map(|(name, len)| format!("{name} {len}"))
            .collect();
        format!(
            "argument lengths must each be 1 or {n}, got {}",
            listed.join(", ")
        )
    };
    if args.iter().any(|a| a.1 == 0) {
        if n <= 1 {
            return Ok(Rows {
                values: Vec::new(),
                invalid: 0,
            });
        }
        return Err(length_error());
    }
    if args.iter().any(|a| a.1 != 1 && a.1 != n) {
        return Err(length_error());
    }

    let at = |v: &[f64], i: usize| if v.len() == 1 { v[0] } else { v[i] };
    let mut values = Vec::with_capacity(n);
    let mut invalid = 0;
    let mut row = vec![0.0; kind.parameter_count()];
    let mut out = [0.0];
    for i in 0..n {
        let a = at(first, i);
        let b = second.map(|s| at(s, i));
        let missing =
            a.is_nan() || b.is_some_and(f64::is_nan) || params.iter().any(|p| at(p, i).is_nan());
        if missing {
            values.push(f64::NAN);
            continue;
        }
        let limits_finite = a.is_finite() && b.map_or(true, f64::is_finite);
        let ordered = b.map_or(true, |b| a <= b);
        if !limits_finite || !ordered {
            invalid += 1;
            values.push(f64::NAN);
            continue;
        }
        for (slot, p) in row.iter_mut().zip(params) {
            *slot = at(p, i);
        }
        let result = match (quantity, b) {
            (Quantity::Value, _) => core::evaluate(kind, &[a], &row, &mut out).map(|()| out[0]),
            (Quantity::Mean, Some(b)) => {
                core::interval_mean(kind, &[a], &[b], &row, &mut out).map(|()| out[0])
            }
            (Quantity::Integral, Some(b)) => {
                core::interval_integral(kind, &[a], &[b], &row, &mut out).map(|()| out[0])
            }
            // Unreachable: the pairing check above guarantees `b` for mean and integral.
            _ => Err(core::DepthFunctionError::InvalidDimensions),
        };
        match result {
            Ok(v) => values.push(v),
            Err(_) => {
                invalid += 1;
                values.push(f64::NAN);
            }
        }
    }
    Ok(Rows { values, invalid })
}

#[cfg(feature = "ffi")]
mod ffi {
    use super::*;
    use savvy::{
        savvy, ListSexp, NumericSexp, OwnedIntegerSexp, OwnedListSexp, OwnedRealSexp, Sexp,
    };

    fn named_list(items: Vec<(&str, Sexp)>) -> savvy::Result<Sexp> {
        let mut out = OwnedListSexp::new(items.len(), true)?;
        for (i, (name, value)) in items.into_iter().enumerate() {
            out.set_name_and_value(i, name, value)?;
        }
        Ok(out.into())
    }

    /// Optional numeric argument: NULL -> None.
    fn opt(v: Sexp) -> savvy::Result<Option<Vec<f64>>> {
        if v.is_null() {
            Ok(None)
        } else {
            Ok(Some(NumericSexp::try_from(v)?.as_slice_f64().to_vec()))
        }
    }

    fn list_of_vecs(l: &ListSexp) -> savvy::Result<Vec<Vec<f64>>> {
        let mut out = Vec::with_capacity(l.len());
        for v in l.values_iter() {
            match NumericSexp::try_from(v) {
                Ok(n) => out.push(n.as_slice_f64().to_vec()),
                Err(_) => {
                    return Err(savvy::Error::new(
                        "params must be a list of numeric vectors",
                    ))
                }
            }
        }
        Ok(out)
    }

    /// Evaluate physical depth functions for R.
    ///
    /// `quantity` is "value", "mean" or "integral"; `family` is one of
    /// "constant", "linear", "decay" or "bell"; `second` is NULL for "value".
    /// `params` is a list of numeric vectors in core order. Returns
    /// `list(values, invalid)`.
    ///
    /// @keywords internal
    #[savvy]
    fn depth_function_rust(
        quantity: &str,
        family: &str,
        first: Sexp,
        second: Sexp,
        params: Sexp,
    ) -> savvy::Result<Sexp> {
        let quantity = match quantity {
            "value" => Quantity::Value,
            "mean" => Quantity::Mean,
            "integral" => Quantity::Integral,
            _ => {
                return Err(savvy::Error::new(
                    "quantity must be \"value\", \"mean\" or \"integral\"",
                ))
            }
        };
        let kind = family_kind(family).ok_or_else(|| {
            savvy::Error::new("family must be \"constant\", \"linear\", \"decay\" or \"bell\"")
        })?;
        let first = NumericSexp::try_from(first)?;
        let second = opt(second)?;
        let params = list_of_vecs(&ListSexp::try_from(params)?)?;
        let param_refs: Vec<&[f64]> = params.iter().map(Vec::as_slice).collect();
        let rows = eval_rows(
            quantity,
            kind,
            first.as_slice_f64(),
            second.as_deref(),
            &param_refs,
        )
        .map_err(savvy::Error::new)?;
        named_list(vec![
            (
                "values",
                OwnedRealSexp::try_from_slice(&rows.values)?.into(),
            ),
            (
                "invalid",
                OwnedIntegerSexp::try_from_scalar(rows.invalid as i32)?.into(),
            ),
        ])
    }
}
