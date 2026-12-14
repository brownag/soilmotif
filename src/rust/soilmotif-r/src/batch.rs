//! Batch processing for multiple soil profiles
//!
//! # Architecture
//!
//! - `batch_optimize_sequential()` - sequential batch optimization
//! - `BatchResultBuilder` for convenient struct creation from components

use crate::optimizer::optimize_with_fallback;
use std::sync::Arc;

/// Aggregated batch optimization results
///
/// Can be built incrementally or via BatchResultBuilder
#[derive(Debug, Clone)]
pub struct BatchResult {
    pub profile_ids: Vec<usize>,
    pub params: Vec<Option<Vec<f64>>>,
    pub rmse_values: Vec<f64>,
    pub converged: Vec<bool>,
    pub errors: Vec<Option<String>>,
    pub method: String,
    pub failed_count: usize,
}

impl BatchResult {
    /// Get successfully optimized profiles (without errors)
    pub fn successful_ids(&self) -> Vec<usize> {
        self.profile_ids
            .iter()
            .zip(self.errors.iter())
            .filter_map(|(id, err)| if err.is_none() { Some(*id) } else { None })
            .collect()
    }

    /// Summary statistics
    pub fn summary(&self) -> String {
        format!(
            "Batch result: {} profiles, {} successful, {} failed, method: {}",
            self.profile_ids.len(),
            self.successful_ids().len(),
            self.failed_count,
            self.method
        )
    }
}

/// Builder for convenient BatchResult construction
pub struct BatchResultBuilder {
    profile_ids: Vec<usize>,
    params: Vec<Option<Vec<f64>>>,
    rmse_values: Vec<f64>,
    converged: Vec<bool>,
    errors: Vec<Option<String>>,
    method: String,
}

impl BatchResultBuilder {
    pub fn new() -> Self {
        Self {
            profile_ids: Vec::new(),
            params: Vec::new(),
            rmse_values: Vec::new(),
            converged: Vec::new(),
            errors: Vec::new(),
            method: String::from("Sequential"),
        }
    }

    pub fn add_success(mut self, profile_id: usize, params: Vec<f64>, rmse: f64) -> Self {
        self.profile_ids.push(profile_id);
        self.params.push(Some(params));
        self.rmse_values.push(rmse);
        self.converged.push(true);
        self.errors.push(None);
        self
    }

    pub fn add_failure(mut self, profile_id: usize, error: String) -> Self {
        self.profile_ids.push(profile_id);
        self.params.push(None);
        self.rmse_values.push(f64::NAN);
        self.converged.push(false);
        self.errors.push(Some(error));
        self
    }

    pub fn method(mut self, method: &str) -> Self {
        self.method = method.to_string();
        self
    }

    pub fn build(self) -> BatchResult {
        let failed_count = self.errors.iter().filter(|e| e.is_some()).count();
        BatchResult {
            profile_ids: self.profile_ids,
            params: self.params,
            rmse_values: self.rmse_values,
            converged: self.converged,
            errors: self.errors,
            method: self.method,
            failed_count,
        }
    }
}

/// Sequential batch optimization (baseline, always available)
///
/// Processes profiles one-by-one without parallelization.
/// Collects errors for each profile rather than halting on first failure.
///
/// # Arguments
/// * `profiles` - Multiple soil property depth profiles
/// * `initial_params_list` - Initial parameters for each profile (can be single shared params)
/// * `x` - Depth/position vector OR per-profile vectors (see `x_per_profile`)
/// * `shape_type` - Which shape function to fit
/// * `ascending` - Direction flag
/// * `objective` - Objective function trait object
/// * `x_per_profile` - If true, `x` is Vec<Vec<f64>>; if false, single shared vector
///
/// # Returns
/// BatchResult with all fitted parameters, RMSE values, convergence flags, and error details
pub fn batch_optimize_sequential(
    profiles: &[Vec<f64>],
    initial_params_list: &[Vec<f64>],
    x: &[f64],
    shape_type: &str,
    ascending: bool,
    objective: Arc<dyn crate::optimizer::ObjectiveFunction>,
    _x_per_profile: bool,
) -> Result<BatchResult, String> {
    if profiles.is_empty() {
        return Err("profiles list is empty".to_string());
    }

    if initial_params_list.len() != profiles.len() {
        return Err(format!(
            "profiles and initial_params_list length mismatch: {} vs {}",
            profiles.len(),
            initial_params_list.len()
        ));
    }

    let mut builder = BatchResultBuilder::new().method("Sequential");

    // Process each profile
    for (i, (profile, init_params)) in profiles.iter().zip(initial_params_list).enumerate() {
        match optimize_with_fallback(
            profile,
            x,
            init_params,
            shape_type,
            ascending,
            objective.clone(),
        ) {
            Ok(result) => {
                builder = builder.add_success(i, result.params.clone(), result.final_cost);
            }
            Err(e) => {
                let error_msg = format!("Optimization failed: {}", e);
                eprintln!("Profile {}: {}", i, error_msg);
                builder = builder.add_failure(i, error_msg);
            }
        }
    }

    Ok(builder.build())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Simple test objective for testing batch processing logic
    struct TestObjective;
    impl crate::optimizer::ObjectiveFunction for TestObjective {
        fn cost(&self, observed: &[f64], predicted: &[f64], _depths: &[f64]) -> f64 {
            (observed
                .iter()
                .zip(predicted)
                .map(|(o, p)| (o - p).powi(2))
                .sum::<f64>()
                / observed.len() as f64)
                .sqrt()
        }
        fn name(&self) -> &'static str {
            "Test"
        }
    }

    #[test]
    fn test_batch_sequential_empty() {
        let profiles: Vec<Vec<f64>> = vec![];
        let init_params: Vec<Vec<f64>> = vec![];
        let x: Vec<f64> = (1..=200).map(|i| i as f64).collect();
        let objective = Arc::new(TestObjective);

        let result = batch_optimize_sequential(
            &profiles,
            &init_params,
            &x,
            "uniform",
            true,
            objective,
            false,
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_batch_sequential_length_mismatch() {
        let profiles = vec![vec![0.5; 200]];
        let init_params: Vec<Vec<f64>> = vec![];
        let x: Vec<f64> = (1..=200).map(|i| i as f64).collect();
        let objective = Arc::new(TestObjective);

        let result = batch_optimize_sequential(
            &profiles,
            &init_params,
            &x,
            "uniform",
            true,
            objective,
            false,
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_batch_result_builder_success() {
        let builder = BatchResultBuilder::new()
            .add_success(0, vec![10.0, 20.0], 0.5)
            .add_success(1, vec![15.0, 25.0], 0.6)
            .method("Test Sequential");

        let result = builder.build();
        assert_eq!(result.profile_ids.len(), 2);
        assert_eq!(result.failed_count, 0);
        assert_eq!(result.successful_ids().len(), 2);
    }

    #[test]
    fn test_batch_result_builder_mixed() {
        let builder = BatchResultBuilder::new()
            .add_success(0, vec![10.0], 0.5)
            .add_failure(1, "Test error".to_string())
            .add_success(2, vec![15.0], 0.6);

        let result = builder.build();
        assert_eq!(result.profile_ids.len(), 3);
        assert_eq!(result.failed_count, 1);
        assert_eq!(result.successful_ids().len(), 2);
    }

    #[test]
    fn test_batch_result_summary() {
        let result = BatchResultBuilder::new()
            .add_success(0, vec![10.0], 0.5)
            .add_failure(1, "Error".to_string())
            .build();

        let summary = result.summary();
        assert!(summary.contains("2 profiles"));
        assert!(summary.contains("1 successful"));
        assert!(summary.contains("1 failed"));
    }
}
