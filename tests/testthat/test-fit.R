test_that("sm_optim works with all motif types", {
  # Synthetic data with known structure
  x <- c(rep(10, 50), rep(35, 100), rep(15, 50))  # Gradational pattern
  
  # Test each motif type
  motif_types <- c("uniform", "gradational", "exponential", "wetting_front", "abrupt", "peak", "minimax")
  funs <- list(sm_shape_uniform, sm_shape_gradational, 
               sm_shape_exponential, sm_shape_wetting_front,
               sm_shape_abrupt, sm_shape_peak, sm_shape_minimax)
  
  for (i in seq_along(motif_types)) {
    FUN <- funs[[i]]
    motif_type <- motif_types[i]
    initial_par <- .suggest_initial_params(x, motif_type)
    result <- sm_optim(x, initial_par, FUN = FUN)
    
    # Basic checks - result is now a list with $fitted and $params
    expect_equal(length(result$fitted), 200)
    expect_true(all(is.finite(result$fitted)))
    expect_lte(sm_optim_rmse(result$fitted, x), sm_optim_rmse(mean(x), x) + 1e-6)
    expect_true(!is.null(result$params))
  }
})

test_that("sm_motif returns consistent output for repeated calls", {
  x <- rnorm(200, mean = 30, sd = 10)
  
  result1 <- sm_motif(x, c(50, 100), FUN = sm_shape_peak)
  result2 <- sm_motif(x, c(50, 100), FUN = sm_shape_peak)
  
  expect_equal(result1, result2)
})

test_that("parameter sorting is conditional", {
  x <- rnorm(200, mean = 30, sd = 10)
  
  # For wetting_front, should sort
  result_wf <- sm_optim(x, c(100, 50), FUN = sm_shape_wetting_front)
  expect_true(result_wf$params[1] <= result_wf$params[2])
  
  # For others, should not force sort
  result_grad <- sm_optim(x, c(35, 10), FUN = sm_shape_gradational)
  # Note: optim may sort internally, but we don't force it
  expect_length(result_grad$params, 2)
})
shapes <- list(
  gradational = list(sm_shape_gradational, c(40, 120), c(30, 140)),
  sigmoid = list(sm_shape_sigmoid, c(40, 120), c(30, 140)),
  wetting_front = list(sm_shape_wetting_front, c(40, 120), c(30, 140)),
  abrupt = list(sm_shape_abrupt, c(90, 8), c(80, 10)),
  peak = list(sm_shape_peak, c(90, 25), c(80, 30)),
  uniform = list(sm_shape_uniform, 0.3, 0.5),
  exponential = list(sm_shape_exponential, c(1, 0.02), c(1, 0.03)),
  minimax = list(sm_shape_minimax, c(40, 20, 120, 25), c(45, 18, 110, 30))
)

test_that("Rust fits the shape and direction it was given", {
  for (nm in names(shapes)) {
    for (up in c(TRUE, FALSE)) {
      f <- shapes[[nm]][[1]]
      obs <- 5 + 30 * f(1:200, shapes[[nm]][[2]], ascending = up)
      if (nm == "uniform") obs <- obs + rep(c(-1, 1), 100)
      fit <- sm_optim(obs, shapes[[nm]][[3]], FUN = f, ascending = up, use_rust = TRUE)
      expect_equal(fit$shape_family, nm)
      in_r <- sm_optim(obs, shapes[[nm]][[3]], FUN = f, ascending = up)
      expect_lt(sm_optim_rmse(fit$fitted, obs), if (nm == "uniform") 1.01 else 0.01)
      for (z in list(fit, in_r)) {
        expect_equal(z$fitted, sm_motif(obs, z$params, FUN = f, ascending = up, depths = 1:200,
                                        levels = z$levels))
      }
      expect_lt(abs(sm_optim_rmse(fit$fitted, obs) - sm_optim_rmse(in_r$fitted, obs)), 0.1)
    }
  }
})

test_that("unsupported Rust requests are fitted in R with a warning", {
  obs <- 5 + 30 * sm_shape_sigmoid(1:200, c(40, 120))
  mae <- function(x, y) mean(abs(x - y))
  expect_warning(a <- sm_optim(obs, c(30, 140), OPTFUN = mae, use_rust = TRUE), "OPTFUN")
  expect_equal(a$params, sm_optim(obs, c(30, 140), OPTFUN = mae)$params)
  mine <- function(depth, params) sm_shape_sigmoid(depth, params)
  expect_warning(sm_optim(obs, c(30, 140), FUN = mine, use_rust = TRUE), "FUN")
  expect_error(sm_optim(obs, c(30, 140), algorithm = "nonsense"), "should be one of")
  expect_error(sm_optim(obs, c(30, 140), uncertainty_method = "bootstrap"), "sm_optim_bootstrap")
  expect_warning(sm_optim(obs, c(30, 140), uncertainty_method = "hessian"), "use_rust")
})

test_that("compare = TRUE compares the requested shape", {
  obs <- 5 + 30 * sm_shape_peak(1:200, c(90, 25))
  cmp <- sm_optim(obs, c(80, 30), FUN = sm_shape_peak, compare = TRUE)
  expect_null(cmp$error)
  expect_true(cmp$passed)
})

test_that("fits that used to hang or stay at the mid-range finish", {
  x <- c(10, 12, 20, 14, 18)
  for (rust in c(TRUE, FALSE)) {
    fit <- sm_optim(x, 0.5, FUN = sm_shape_uniform, use_rust = rust)
    expect_equal(fit$fitted, rep(mean(x), 5), tolerance = 1e-3)
  }
  pk <- 10 + 20 * sm_shape_peak(1:200, c(100, 30))
  auto <- sm_fit_motif_auto(pk, use_rust = TRUE)
  expect_equal(auto$best, "peak")
})

test_that("depths are used for the fit", {
  d <- seq(5, 200, by = 5)
  obs <- 10 + 30 * sm_shape_sigmoid(d, c(60, 100))
  for (rust in c(TRUE, FALSE)) {
    fit <- sm_optim(obs, c(50, 120), depths = d, use_rust = rust)
    expect_length(fit$fitted, length(d))
    expect_equal(fit$params, c(60, 100), tolerance = 0.02)
  }
})

test_that("a Rust fit without a finite curve falls back to R", {
  obs <- 5 + 30 * sm_shape_sigmoid(1:200, c(40, 120))
  fit <- suppressWarnings(sm_optim(obs, c(100, 20), FUN = sm_shape_peak,
                                   ascending = FALSE, use_rust = TRUE))
  expect_true(all(is.finite(fit$fitted)))
})

test_that("the levels are fitted, also outside the observed range", {
  set.seed(11)
  for (rust in c(TRUE, FALSE)) {
    # the noise reaches beyond the true levels
    obs <- 10 + 30 * sm_shape_sigmoid(1:200, c(75, 140)) + rnorm(200, 0, 3)
    fit <- sm_optim(obs, c(60, 150), use_rust = rust)
    expect_equal(unname(fit$levels), c(10, 40), tolerance = 0.05)
    expect_lt(max(abs(fit$params - c(75, 140))), 8)
    expect_equal(mean(fit$fitted - obs), 0, tolerance = 1e-6)
    # the profile ends before the upper level is reached
    short <- 10 + 30 * sm_shape_sigmoid(1:90, c(40, 120))
    fit <- sm_optim(short, c(30, 100), use_rust = rust)
    expect_equal(fit$params, c(40, 120), tolerance = 0.02)
    expect_equal(unname(fit$levels), c(10, 40), tolerance = 0.02)
  }
})

test_that("data against the direction give a flat curve, a warning and no convergence", {
  obs <- 5 + 30 * sm_shape_sigmoid(1:100, c(20, 60))
  for (rust in c(TRUE, FALSE)) {
    expect_warning(fit <- sm_optim(obs, c(20, 60), ascending = FALSE, use_rust = rust), "ascending")
    expect_false(fit$converged)
    expect_equal(fit$fitted, rep(mean(obs), 100))
    expect_no_warning(sm_optim(rep(4, 50), c(20, 60), use_rust = rust))
  }
  expect_warning(b <- sm_optim_bootstrap(obs, 1:100, c(20, 60), "sigmoid", n_bootstrap = 5,
                                         ascending = FALSE), "flat")
  expect_equal(b$n_successful, 0)
  expect_false(b$original_fit$converged)
})

test_that("a custom objective also sets the levels", {
  obs <- 10 + 30 * sm_shape_sigmoid(1:200, c(40, 120))
  obs[c(5, 190)] <- c(80, -40)  # outliers move least squares, not absolute error
  mae <- function(x, y) mean(abs(x - y))
  fit <- sm_optim(obs, c(30, 140), OPTFUN = mae)
  expect_equal(unname(fit$levels), c(10, 40), tolerance = 0.01)
  batch <- sm_batch_optimize_profiles(list(obs), list(c(30, 140)), objective_type = "mae")
  expect_equal(sm_batch_get(batch, "levels")[[1]], c(10, 40), tolerance = 0.01)
  expect_equal(batch$params[[1]], c(40, 120), tolerance = 0.01)
})

test_that("anchored fits keep the observed limits", {
  obs <- 10 + 30 * sm_shape_sigmoid(1:200, c(40, 120))
  fit <- sm_optim(obs, c(30, 140), scale_method = "anchored")
  expect_equal(unname(fit$levels), range(obs))
  expect_equal(fit$n_fitted, 2)
})

test_that("a batch reports a flat fit and starts in the right direction", {
  up <- seq(10, 40, length.out = 200)
  for (nm in c("gradational", "wetting_front")) {
    batch <- sm_batch_optimize_profiles(list(up, rev(up)), shape_type = nm)
    expect_equal(batch$converged, c(TRUE, FALSE))
    expect_lt(batch$rmse_values[1], 2)
    expect_output(print(batch), "Not converged or flat: 2")
  }
})

test_that("a poor start does not end in a local optimum", {
  step <- rep(c(0, 2, 0, 15), c(130, 23, 3, 44))
  for (rust in c(TRUE, FALSE)) {
    fit <- sm_optim(step, c(40, 60), use_rust = rust)
    expect_true(all(abs(fit$params - 156) < 2))
    expect_equal(unname(fit$levels[2]), 15, tolerance = 0.01)
  }
  start <- list(gradational = c(100, 20), wetting_front = c(180, 190), abrupt = c(10, 1),
                peak = c(10, 2), exponential = c(1, 0.5), minimax = c(150, 5, 20, 5))
  for (nm in names(start)) {
    f <- shapes[[nm]][[1]]
    obs <- 10 + 30 * f(1:200, shapes[[nm]][[2]])
    for (rust in c(TRUE, FALSE)) {
      fit <- sm_optim(obs, start[[nm]], FUN = f, use_rust = rust)
      expect_lt(sm_optim_rmse(fit$fitted, obs), 0.02 * diff(range(obs)))
    }
  }
})

test_that("no start value or objective reverses a shape", {
  mae <- function(x, y) mean(abs(x - y))
  set.seed(12)
  for (nm in c("exponential", "gradational", "wetting_front", "abrupt")) {
    f <- shapes[[nm]][[1]]
    obs <- 40 - 30 * f(1:200, shapes[[nm]][[2]]) + rnorm(200)
    for (start in list(c(1, 0.02), c(-1, 0.02), c(0, 0.02), c(40, 42), c(42, 40))) {
      for (objective in list(sm_optim_rmse, mae)) {
        expect_warning(fit <- sm_optim(obs, start, FUN = f, OPTFUN = objective), "ascending")
        expect_false(fit$converged)
        fit <- sm_optim(obs, start, FUN = f, OPTFUN = objective, ascending = FALSE)
        expect_lt(sm_optim_rmse(fit$fitted, obs), 1.2)
      }
    }
  }
  expect_equal(sm_optim(5, c(1, 2))$fitted, 5)
})

test_that("narrow transitions at the ends of a profile are found", {
  cases <- list(list(sm_shape_sigmoid, c(1, 3)), list(sm_shape_sigmoid, c(96, 100)),
                list(sm_shape_sigmoid, c(97.3, 100)),
                list(sm_shape_gradational, c(90, 93)), list(sm_shape_gradational, c(90, 98)),
                list(sm_shape_gradational, c(94, 96)), list(sm_shape_peak, c(98, 2)),
                list(sm_shape_peak, c(98, 8)), list(sm_shape_peak, c(2, 2)))
  for (case in cases) {
    obs <- 10 + 30 * case[[1]](1:100, case[[2]])
    for (rust in c(FALSE, TRUE)) {
      fit <- sm_optim(obs, c(20, 80), FUN = case[[1]], use_rust = rust)
      expect_lt(sm_optim_rmse(fit$fitted, obs), 1e-2)
    }
  }
})

test_that("sm_optim() takes the depths from ylim", {
  obs <- 10 + 30 * sm_shape_sigmoid(51:150, c(80, 120))
  for (rust in c(FALSE, TRUE)) {
    fit <- sm_optim(obs, c(70, 130), ylim = c(51, 150), use_rust = rust)
    expect_equal(fit$depths, 51:150)
    expect_equal(fit$params, c(80, 120), tolerance = 1e-3)
  }
  expect_error(sm_optim(obs, c(70, 130), ylim = c(1, 200)), "same length")
})

test_that("missing values and anchored fits against the data are reported", {
  for (scale in c("proportional", "anchored")) {
    expect_length(sm_motif(c(1, NA, 3, 4), c(2, 3), depths = 1:4, scale_method = scale), 4)
  }
  obs <- 40 - 30 * sm_shape_sigmoid(1:100, c(30, 60))
  expect_warning(fit <- sm_optim(obs, c(10, 50), scale_method = "anchored"), "ascending")
  expect_false(fit$converged)
})

test_that("a thin layer in the middle of a profile is found", {
  obs <- rep(c(20, 8, 24), c(65, 10, 75))
  for (rust in c(FALSE, TRUE)) {
    for (start in list(c(75, 20, 0), c(70, 15, 0), c(20, 5, 0))) {
      fit <- sm_optim(obs, start, FUN = sm_shape_peak, ascending = FALSE, use_rust = rust)
      expect_equal(fit$params[1], 70.1, tolerance = 0.01)
      expect_equal(fit$params[3], 0)
    }
  }
})
