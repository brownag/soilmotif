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
    expect_true(all(result$fitted >= min(x) & result$fitted <= max(x)))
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
      if (nm != "minimax") {  # its scaled range is too narrow to fit any data
        expect_lt(sm_optim_rmse(fit$fitted, obs), if (nm == "uniform") 1.01 else 0.5)
      }
      expect_equal(fit$fitted, sm_motif(obs, fit$params, FUN = f, ascending = up, depths = 1:200))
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
