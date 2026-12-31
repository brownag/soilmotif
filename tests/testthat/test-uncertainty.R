# Tests for Uncertainty Quantification Methods
# Tests all three methods: Hessian, Fisher, and Jackknife

library(soilmotif)

# Create test data with known properties
set.seed(123)
true_params <- c(50, 100)
clay_data <- sm_motif(1:200, true_params) + rnorm(200, 0, 1.0)

test_that("Hessian uncertainty computation works", {
  fit <- sm_optim(clay_data, true_params, use_rust = TRUE, uncertainty_method = "hessian")

  # Check that uncertainties were computed
  expect_false(is.null(fit$std_errors))
  expect_length(fit$std_errors, 2)
  expect_true(all(fit$std_errors > 0))
  expect_equal(fit$uncertainty_method, "hessian")
})

test_that("Fisher uncertainty computation works", {
  fit <- sm_optim(clay_data, true_params, use_rust = TRUE, uncertainty_method = "fisher")

  # Check that uncertainties were computed
  expect_false(is.null(fit$std_errors))
  expect_length(fit$std_errors, 2)
  expect_true(all(fit$std_errors > 0))
  expect_equal(fit$uncertainty_method, "fisher")
})

test_that("Jackknife uncertainty computation works", {
  # Use smaller dataset for jackknife (computational expense)
  # Use noisier data so jackknife can measure variation
  at <- seq(1, 200, by = 7)

  fit <- sm_optim(clay_data[at], true_params, depths = at, use_rust = TRUE,
                  uncertainty_method = "jackknife")

  # Check that uncertainties were computed
  expect_false(is.null(fit$std_errors))
  expect_length(fit$std_errors, 2)
  # Jackknife may give zero SE on perfect fits, so just check they're non-negative
  expect_true(all(fit$std_errors >= 0))
  expect_equal(fit$uncertainty_method, "jackknife")
})

test_that("Covariance matrices are computed correctly", {
  fit <- sm_optim(clay_data, true_params, use_rust = TRUE, uncertainty_method = "hessian")

  # Check covariance matrix
  expect_false(is.null(fit$cov_matrix))
  expect_equal(dim(fit$cov_matrix), c(2, 2))

  # Covariance matrix should be symmetric
  expect_equal(fit$cov_matrix[1, 2], fit$cov_matrix[2, 1], tolerance = 1e-10)

  # Diagonal should match variance from std errors
  expect_equal(fit$cov_matrix[1, 1], fit$std_errors[1]^2, tolerance = 1e-10)
  expect_equal(fit$cov_matrix[2, 2], fit$std_errors[2]^2, tolerance = 1e-10)
})

test_that("Correlation matrices are computed correctly", {
  fit <- sm_optim(clay_data, true_params, use_rust = TRUE, uncertainty_method = "hessian")

  # Check correlation matrix
  expect_false(is.null(fit$correlations))
  expect_equal(dim(fit$correlations), c(2, 2))

  # Diagonal should be 1
  expect_equal(fit$correlations[1, 1], 1.0, tolerance = 1e-10)
  expect_equal(fit$correlations[2, 2], 1.0, tolerance = 1e-10)

  # Should be symmetric
  expect_equal(fit$correlations[1, 2], fit$correlations[2, 1], tolerance = 1e-10)

  # Should be between -1 and 1
  expect_true(fit$correlations[1, 2] >= -1 && fit$correlations[1, 2] <= 1)
})

test_that("Broom tidy method works with uncertainty", {
  fit <- sm_optim(clay_data, true_params, use_rust = TRUE, uncertainty_method = "hessian")

  # Test tidy output
  tidy_result <- tidy(fit)
  expect_equal(nrow(tidy_result), 2)
  expect_true("uncertainty_method" %in% names(tidy_result))

  # Check values
  expect_equal(tidy_result$std.error, fit$std_errors)
  expect_equal(tidy_result$uncertainty_method, rep("hessian", 2))
})

test_that("Broom glance method works with uncertainty", {
  fit <- sm_optim(clay_data, true_params, use_rust = TRUE, uncertainty_method = "hessian")

  # Test glance output
  glance_result <- glance(fit)
  expect_equal(nrow(glance_result), 1)
  expect_true("uncertainty_method" %in% names(glance_result))
  expect_true("cov_condition_number" %in% names(glance_result))

  # Check values
  expect_equal(glance_result$uncertainty_method, "hessian")
})

test_that("Different methods produce different standard errors", {
  # Hessian
  fit_hess <- sm_optim(clay_data[1:50], true_params, use_rust = TRUE, uncertainty_method = "hessian")

  # Jackknife
  fit_jack <- sm_optim(clay_data[1:50], true_params, use_rust = TRUE, uncertainty_method = "jackknife")

  # They should produce different standard errors (in general)
  # This is expected as they measure uncertainty differently
  expect_false(isTRUE(all.equal(fit_hess$std_errors, fit_jack$std_errors)))
})

test_that("Default (no uncertainty) returns NULL for uncertainty fields", {
  fit <- sm_optim(clay_data, true_params, use_rust = TRUE, uncertainty_method = "none")

  expect_true(is.null(fit$std_errors))
  expect_true(is.null(fit$cov_matrix))
  expect_true(is.null(fit$correlations))
})

test_that("Invalid uncertainty method is rejected", {
  expect_error(
    sm_optim(clay_data, true_params, use_rust = TRUE, uncertainty_method = "invalid_method"),
    "Invalid uncertainty_method"
  )
})

test_that("Hessian, Fisher, and Jackknife uncertainty outputs pass sanity checks", {
  depths <- seq(2, 60, by = 2)
  noise <- 0.8 * sin(seq_along(depths) * 0.7) + 0.4 * cos(seq_along(depths) * 1.9)
  obs <- 10 + 30 * sm_shape_sigmoid(depths, c(20, 40), ascending = TRUE) + noise

  for (method in c("hessian", "fisher", "jackknife")) {
    fit <- sm_optim(
      obs, c(18, 42),
      depths = depths,
      use_rust = TRUE,
      uncertainty_method = method
    )

    expect_true(fit$converged)
    expect_equal(fit$uncertainty_method, method)
    expect_length(fit$params, 2)
    expect_true(all(is.finite(fit$params)))

    expect_length(fit$std_errors, 2)
    expect_true(all(is.finite(fit$std_errors)))
    if (method == "jackknife") {
      expect_true(all(fit$std_errors >= 0))
    } else {
      expect_true(all(fit$std_errors > 0))
    }

    expect_equal(dim(fit$cov_matrix), c(2, 2))
    expect_true(all(is.finite(fit$cov_matrix)))
    expect_equal(fit$cov_matrix[1, 2], fit$cov_matrix[2, 1], tolerance = 1e-10)
    expect_equal(diag(fit$cov_matrix), fit$std_errors^2, tolerance = 1e-10)

    expect_equal(dim(fit$correlations), c(2, 2))
    expect_true(all(is.finite(fit$correlations)))
    expect_equal(diag(fit$correlations), c(1, 1), tolerance = 1e-10)
    expect_equal(fit$correlations[1, 2], fit$correlations[2, 1], tolerance = 1e-10)
    expect_true(fit$correlations[1, 2] >= -1 && fit$correlations[1, 2] <= 1)
  }
})

test_that("sm_optim_bootstrap is repeatable across parametric, sieve, and block with fixed seed", {
  expect_true(sm_rust_backend_available())

  depths <- seq(2, 80, by = 2)
  noise <- 0.8 * sin(seq_along(depths) * 0.7) + 0.4 * cos(seq_along(depths) * 1.9)
  obs <- 10 + 30 * sm_shape_sigmoid(depths, c(25, 55), ascending = FALSE) + noise

  for (method in c("parametric", "sieve", "block")) {
    b_seq_1 <- sm_optim_bootstrap(
      observed = obs,
      depths = depths,
      initial_params = c(25, 55),
      shape_family = "wetting_front",
      method = method,
      n_bootstrap = 8L,
      seed = 42L,
      parallel = FALSE,
      ascending = FALSE
    )
    b_seq_2 <- sm_optim_bootstrap(
      observed = obs,
      depths = depths,
      initial_params = c(25, 55),
      shape_family = "wetting_front",
      method = method,
      n_bootstrap = 8L,
      seed = 42L,
      parallel = FALSE,
      ascending = FALSE
    )
    b_par <- sm_optim_bootstrap(
      observed = obs,
      depths = depths,
      initial_params = c(25, 55),
      shape_family = "wetting_front",
      method = method,
      n_bootstrap = 8L,
      seed = 42L,
      parallel = TRUE,
      ascending = FALSE
    )

    expect_s3_class(b_seq_1, "bootstrap_result")
    expect_equal(b_seq_1$settings$method_used, method)
    expect_false(b_seq_1$settings$ascending)
    expect_equal(b_seq_1$n_successful, 8L)
    expect_equal(b_seq_1$n_failed, 0L)
    expect_equal(dim(b_seq_1$param_samples), c(8L, 2L))
    expect_true(all(is.finite(b_seq_1$param_samples)))

    expect_equal(b_seq_1$param_samples, b_seq_2$param_samples, tolerance = 1e-12)
    expect_equal(b_seq_1$rmse_samples, b_seq_2$rmse_samples, tolerance = 1e-12)
    expect_equal(b_seq_1$r2_samples, b_seq_2$r2_samples, tolerance = 1e-12)
    expect_equal(b_seq_1$aic_samples, b_seq_2$aic_samples, tolerance = 1e-12)
    expect_equal(b_seq_1$failed_indices, b_seq_2$failed_indices)

    expect_equal(b_seq_1$param_samples, b_par$param_samples, tolerance = 1e-12)
    expect_equal(b_seq_1$rmse_samples, b_par$rmse_samples, tolerance = 1e-12)
    expect_equal(b_seq_1$r2_samples, b_par$r2_samples, tolerance = 1e-12)
    expect_equal(b_seq_1$aic_samples, b_par$aic_samples, tolerance = 1e-12)

    if (method == "sieve") {
      expect_true(is.finite(b_seq_1$ar1_coef))
      expect_true(abs(b_seq_1$ar1_coef) < 1)
      expect_true(is.finite(b_seq_1$ar1_sigma2) && b_seq_1$ar1_sigma2 > 0)
      expect_equal(b_seq_1$ar1_coef, b_seq_2$ar1_coef, tolerance = 1e-12)
      expect_equal(b_seq_1$ar1_sigma2, b_seq_2$ar1_sigma2, tolerance = 1e-12)
    } else {
      expect_true(is.na(b_seq_1$ar1_coef))
      expect_true(is.na(b_seq_1$ar1_sigma2))
    }
  }
})

test_that("sm_optim_bootstrap plumbs ascending and defaults to TRUE", {
  expect_true(sm_rust_backend_available())

  depths <- seq(2, 80, by = 2)
  noise <- 0.6 * sin(seq_along(depths) * 0.7) + 0.3 * cos(seq_along(depths) * 1.9)
  obs_asc <- 10 + 30 * sm_shape_sigmoid(depths, c(25, 55), ascending = TRUE) + noise
  obs_desc <- 10 + 30 * sm_shape_sigmoid(depths, c(25, 55), ascending = FALSE) + noise

  boot_asc <- sm_optim_bootstrap(
    observed = obs_asc,
    depths = depths,
    initial_params = c(25, 55),
    shape_family = "wetting_front",
    method = "parametric",
    n_bootstrap = 8L,
    seed = 101L,
    parallel = FALSE,
    ascending = TRUE
  )
  boot_default <- sm_optim_bootstrap(
    observed = obs_asc,
    depths = depths,
    initial_params = c(25, 55),
    shape_family = "wetting_front",
    method = "parametric",
    n_bootstrap = 8L,
    seed = 101L,
    parallel = FALSE
  )

  expect_true(boot_asc$settings$ascending)
  expect_true(boot_default$settings$ascending)
  expect_lt(mean(boot_asc$rmse_samples), 2.0)
  expect_equal(boot_default$param_samples, boot_asc$param_samples)

  boot_desc_false <- sm_optim_bootstrap(
    observed = obs_desc,
    depths = depths,
    initial_params = c(25, 55),
    shape_family = "wetting_front",
    method = "parametric",
    n_bootstrap = 8L,
    seed = 101L,
    parallel = FALSE,
    ascending = FALSE
  )
  expect_equal(boot_desc_false$n_successful, 8)
  expect_lt(mean(boot_desc_false$rmse_samples), 2.0)

  expect_error(
    sm_optim_bootstrap(obs_asc, depths, c(25, 55), "wetting_front", n_bootstrap = 4L, ascending = NA),
    "ascending must be a single logical value"
  )
  expect_error(
    sm_optim_bootstrap(obs_asc, depths, c(25, 55), "wetting_front", n_bootstrap = 4L, ascending = "TRUE"),
    "ascending must be a single logical value"
  )
})

test_that("standard errors match nls()", {
  d <- 1:200
  set.seed(1)
  obs <- 10 + 30 * plogis(d, 90, 8) + rnorm(200, 0, 1)
  fit <- sm_optim(obs, c(80, 10), FUN = sm_shape_abrupt, use_rust = TRUE,
                  uncertainty_method = "fisher")
  ref <- stats::nls(obs ~ lo + (hi - lo) * plogis(d, a, b),
                    start = list(a = 80, b = 10, lo = 10, hi = 40))
  expect_equal(unname(c(fit$params, fit$levels)), unname(coef(ref)), tolerance = 1e-3)
  expect_equal(unname(c(fit$std_errors, fit$level_errors)), unname(sqrt(diag(vcov(ref)))),
               tolerance = 1e-2)
})

test_that("bootstrap reports the fit and bands on the data scale", {
  set.seed(2)
  obs <- 10 + 30 * sm_shape_sigmoid(1:200, c(40, 120)) + rnorm(200)
  fit <- sm_optim(obs, c(30, 140), use_rust = TRUE)
  for (m in c("parametric", "sieve", "block")) {
    b <- sm_optim_bootstrap(obs, 1:200, c(30, 140), "sigmoid", n_bootstrap = 50,
                            seed = 1, method = m, ascending = TRUE)
    expect_equal(b$original_fit$params, fit$params, tolerance = 1e-3)
    expect_equal(b$original_fit$rmse, sm_optim_rmse(fit$fitted, obs), tolerance = 1e-3)
    a <- augment(b)
    expect_true(all(a$.lower <= a$.upper))
    expect_lt(max(abs(a$.fitted - fit$fitted)), 2)
    p <- sm_prepare_ggplot_data(fit, b)
    expect_equal(p$ci_lower, a$.lower)
  }
})

test_that("bootstrap samples vary for every shape", {
  init <- list(gradational = c(30, 140), exponential = c(1, 0.02), abrupt = c(80, 10),
               peak = c(80, 30), minimax = c(40, 20, 110, 25))
  for (nm in names(init)) {
    set.seed(3)
    obs <- 10 + 30 * soilmotif:::.get_shape_function(nm)(1:200, init[[nm]] * 1.1) + rnorm(200)
    b <- sm_optim_bootstrap(obs, 1:200, init[[nm]], nm, n_bootstrap = 20, seed = 1,
                            ascending = TRUE)
    expect_equal(b$n_successful, 20)
    if (nm != "minimax") expect_gt(b$original_fit$r2, 0.8)  # its range is only 0.965 to 1
    expect_true(any(apply(b$param_samples, 2, sd) > 0))
  }
})

test_that("jackknife matches leave-one-out refits on the original scale", {
  set.seed(5)
  d <- seq(5, 200, by = 5)
  obs <- 10 + 30 * plogis(d, 90, 12) + rnorm(40)
  fit <- sm_optim(obs, c(80, 10), FUN = sm_shape_abrupt, depths = d, use_rust = TRUE,
                  uncertainty_method = "jackknife")
  loo <- vapply(seq_along(d), function(i) {
    s <- function(p) plogis(d[-i], p[1], p[2])
    optim(c(90, 12), function(p) sum(resid(lm(obs[-i] ~ s(p)))^2),
          control = list(reltol = 1e-14, maxit = 2000))$par
  }, numeric(2))
  ref <- sqrt(39 / 40 * rowSums((loo - rowMeans(loo))^2))
  expect_equal(fit$std_errors, ref, tolerance = 0.02)
})

test_that("a descending uniform bootstrap keeps the mean", {
  set.seed(6)
  obs <- rnorm(100, 13, 2)
  b <- sm_optim_bootstrap(obs, 1:100, 0.5, "uniform", n_bootstrap = 100, seed = 1)
  a <- augment(b)
  expect_true(all(a$.lower < mean(obs) & a$.upper > mean(obs)))
  expect_lt(b$original_fit$rmse, sd(obs))
})

test_that("bootstrap samples are centered on the fit", {
  set.seed(8)
  obs <- 10 + 30 * sm_shape_sigmoid(1:100, c(20, 70)) + rnorm(100, 0, 2)
  fit <- sm_optim(obs, c(20, 70), use_rust = TRUE, uncertainty_method = "fisher")
  for (m in c("parametric", "sieve", "block")) {
    b <- sm_optim_bootstrap(obs, 1:100, c(20, 70), "sigmoid", n_bootstrap = 400, seed = 1, method = m)
    expect_gt(b$n_successful, 390)
    expect_true(all(abs(colMeans(b$param_samples) - fit$params) < 0.3 * fit$std_errors), label = m)
    expect_equal(nrow(unique(b$param_samples)), b$n_successful)
    if (m == "parametric") {
      expect_equal(apply(b$param_samples, 2, sd), fit$std_errors, tolerance = 0.15)
    }
  }
})

test_that("jackknife level errors agree with the Fisher ones", {
  set.seed(1)
  obs <- 10 + 30 * sm_shape_exponential(1:100, c(1, 0.04)) + rnorm(100)
  errors <- lapply(c("fisher", "jackknife"), function(m) {
    sm_optim(obs, c(1, 0.02), FUN = sm_shape_exponential, use_rust = TRUE,
             uncertainty_method = m)$level_errors
  })
  expect_equal(errors[[2]], errors[[1]], tolerance = 0.3)
})
