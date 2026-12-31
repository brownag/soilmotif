# Batch processing tests for Rust backend
#
# Tests sequential batch processor, error collection, result validation, and correctness

test_that("batch_optimize_profiles requires Rust backend", {
  skip_if(!sm_rust_backend_available())
  
  profile <- c(rep(10, 50), seq(10, 40, length.out = 100), rep(40, 50))
  result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    initial_params_list = list(c(100, 20)),
    shape_type = "wetting_front"
  )
  
  expect_s3_class(result, "batch_result")
})

test_that("batch_optimize_profiles rejects empty profiles", {
  skip_if(!sm_rust_backend_available())
  
  expect_error(
    sm_batch_optimize_profiles(profiles = list()),
    "non-empty"
  )
})

test_that("batch_optimize_profiles handles single profile", {
  skip_if(!sm_rust_backend_available())
  
  profile <- rep(0.5, 200)
  result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    initial_params_list = list(c(100, 20)),
    shape_type = "uniform"
  )
  
  expect_equal(length(result$profile_ids), 1)
  expect_equal(length(result$params), 1)
  expect_equal(length(result$rmse_values), 1)
  expect_equal(length(result$converged), 1)
  expect_equal(length(result$errors), 1)
})

test_that("batch_optimize_profiles handles multiple profiles", {
  skip_if(!sm_rust_backend_available())
  
  profiles <- lapply(1:5, function(i) {
    c(
      rep(10 + i * 0.1, 30),
      seq(10 + i * 0.1, 40 + i * 0.05, length.out = 100),
      rep(40 + i * 0.05, 70)
    )
  })
  
  result <- sm_batch_optimize_profiles(
    profiles = profiles,
    initial_params_list = list(c(100, 20)),  # Recycled
    shape_type = "gradational"
  )
  
  expect_equal(length(result$profile_ids), 5)
  expect_equal(length(result$params), 5)
  expect_equal(result$failed_count, 0)
})

test_that("batch_optimize_profiles recycles single parameter set", {
  skip_if(!sm_rust_backend_available())
  
  profiles <- list(rep(0.5, 200), rep(0.6, 200))
  params_list <- list(c(100, 20))  # Only 1, but 2 profiles - should be recycled
  
  result <- sm_batch_optimize_profiles(
    profiles = profiles,
    initial_params_list = params_list,
    shape_type = "uniform"
  )
  
  expect_equal(result$failed_count, 0)
  expect_equal(length(result$params), 2)  # Both profiles should have been optimized
})

test_that("batch_optimize_profiles uses default parameters when NULL", {
  skip_if(!sm_rust_backend_available())
  
  profile <- c(rep(10, 50), seq(10, 40, length.out = 100), rep(40, 50))
  
  result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    initial_params_list = NULL,  # Use defaults
    shape_type = "wetting_front"
  )
  
  expect_s3_class(result, "batch_result")
  expect_equal(result$failed_count, 0)
})

test_that("batch_optimize_profiles returns correct S3 class", {
  skip_if(!sm_rust_backend_available())
  
  profile <- rep(0.5, 200)
  result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    shape_type = "uniform"
  )
  
  expect_true(inherits(result, "batch_result"))
  expect_true(inherits(result, "list"))
})

test_that("batch_get_successful extracts only successful profiles", {
  skip_if(!sm_rust_backend_available())
  
  profiles <- lapply(1:3, function(i) rep(0.5, 200))
  result <- sm_batch_optimize_profiles(
    profiles = profiles,
    shape_type = "uniform"
  )
  
  successful <- sm_batch_get_successful(result)
  expect_s3_class(successful, "data.frame")
  expect_equal(nrow(successful), 3)  # All should succeed for uniform
  expect_true("profile_id" %in% names(successful))
  expect_true("params" %in% names(successful))
})

test_that("batch_get_failed returns empty if all succeed", {
  skip_if(!sm_rust_backend_available())
  
  profiles <- lapply(1:3, function(i) rep(0.5, 200))
  result <- sm_batch_optimize_profiles(
    profiles = profiles,
    shape_type = "uniform"
  )
  
  failed <- sm_batch_get_failed(result)
  expect_s3_class(failed, "data.frame")
  expect_equal(nrow(failed), 0)
})

test_that("batch_get extracts components correctly", {
  skip_if(!sm_rust_backend_available())
  
  profile <- c(rep(10, 50), seq(10, 40, length.out = 100), rep(40, 50))
  result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    initial_params_list = list(c(100, 20)),
    shape_type = "wetting_front"
  )
  
  # Extract each component
  params <- sm_batch_get(result, "params")
  expect_type(params, "list")
  expect_equal(length(params), 1)
  
  rmse <- sm_batch_get(result, "rmse")
  expect_type(rmse, "double")
  expect_equal(length(rmse), 1)
  
  converged <- sm_batch_get(result, "converged")
  expect_type(converged, "logical")
  expect_equal(length(converged), 1)
})

test_that("batch optimization produces consistent results", {
  skip_if(!sm_rust_backend_available())
  
  profile <- c(rep(10, 50), seq(10, 40, length.out = 100), rep(40, 50))
  init_params <- c(100, 20)
  
  # Single profile via batch
  batch_result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    initial_params_list = list(init_params),
    shape_type = "wetting_front",
    objective_type = "rmse"
  )
  
  # Batch should return valid results
  expect_equal(length(batch_result$profile_ids), 1)
  expect_equal(length(batch_result$params), 1)
  expect_equal(batch_result$converged[1], TRUE)
  expect_equal(batch_result$failed_count, 0)
  
  # Parameters should be reasonable
  batch_params <- batch_result$params[[1]]
  expect_type(batch_params, "double")
  expect_length(batch_params, 2)
  expect_false(any(is.na(batch_params)))
  
  # RMSE should be positive and finite
  expect_true(batch_result$rmse_values[1] > 0)
  expect_false(is.na(batch_result$rmse_values[1]))
})

test_that("batch_optimize_profiles handles different objective types", {
  skip_if(!sm_rust_backend_available())
  
  profile <- c(rep(10, 50), seq(10, 40, length.out = 100), rep(40, 50))
  
  for (obj_type in c("rmse", "sse", "mae", "r2")) {
    result <- sm_batch_optimize_profiles(
      profiles = list(profile),
      initial_params_list = list(c(100, 20)),
      shape_type = "wetting_front",
      objective_type = obj_type
    )
    
    expect_s3_class(result, "batch_result")
    expect_equal(result$failed_count, 0)
    expect_true(result$converged[1])
  }
})

test_that("batch_optimize_profiles handles ascending parameter", {
  skip_if(!sm_rust_backend_available())
  
  profile_increasing <- c(rep(10, 50), seq(10, 40, length.out = 100), rep(40, 50))
  profile_decreasing <- c(rep(40, 50), seq(40, 10, length.out = 100), rep(10, 50))
  
  result_asc <- sm_batch_optimize_profiles(
    profiles = list(profile_increasing),
    initial_params_list = list(c(100, 20)),
    shape_type = "wetting_front",
    ascending = TRUE
  )
  
  result_desc <- sm_batch_optimize_profiles(
    profiles = list(profile_decreasing),
    initial_params_list = list(c(100, 20)),
    shape_type = "wetting_front",
    ascending = FALSE
  )
  
  expect_equal(result_asc$failed_count, 0)
  expect_equal(result_desc$failed_count, 0)
})

test_that("batch print method works", {
  skip_if(!sm_rust_backend_available())
  
  profile <- rep(0.5, 200)
  result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    shape_type = "uniform"
  )
  
  # Should not error
  expect_output(print(result), "Batch Optimization Result")
})

test_that("as_summary_table creates correct structure", {
  skip_if(!sm_rust_backend_available())
  
  profiles <- lapply(1:3, function(i) rep(0.5 + i * 0.05, 200))
  result <- sm_batch_optimize_profiles(
    profiles = profiles,
    shape_type = "uniform"
  )
  
  summary_df <- sm_as_summary_table(result)
  expect_s3_class(summary_df, "data.frame")
  expect_equal(nrow(summary_df), 3)
  expect_true("profile_id" %in% names(summary_df))
  expect_true("converged" %in% names(summary_df))
  expect_true("rmse" %in% names(summary_df))
  expect_true("error" %in% names(summary_df))
  expect_true("params" %in% names(summary_df))
})

test_that("batch_optimize_profiles uses custom depth vector", {
  skip_if(!sm_rust_backend_available())
  
  profile <- rep(0.5, 100)
  custom_x <- seq(0, 99, by = 1)
  
  result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    initial_params_list = list(c(50, 10)),
    x = custom_x,
    shape_type = "uniform"
  )
  
  expect_s3_class(result, "batch_result")
  expect_equal(result$failed_count, 0)
})

test_that("batch_optimize_profiles infers default depth vector", {
  skip_if(!sm_rust_backend_available())
  
  profile <- rep(0.5, 150)
  
  result <- sm_batch_optimize_profiles(
    profiles = list(profile),
    initial_params_list = list(c(75, 15)),
    x = NULL,  # Should infer 1:150
    shape_type = "uniform"
  )
  
  expect_s3_class(result, "batch_result")
  expect_equal(result$failed_count, 0)
})

test_that("one bad profile fails alone, and every default shape runs", {
  pk <- 10 + 20 * sm_shape_peak(1:200, c(100, 30))
  r <- sm_batch_optimize_profiles(list(pk, pk[1:50], pk), list(c(90, 25)), shape_type = "peak")
  expect_equal(sm_batch_get(r, "failed_ids"), 2)
  expect_equal(sm_batch_get_failed(r)$profile_id, 2)
  expect_equal(r$params[[3]], c(100, 30), tolerance = 1e-2)
  for (s in c("uniform", "gradational", "exponential", "wetting_front", "abrupt", "peak", "minimax")) {
    expect_length(sm_batch_get(sm_batch_optimize_profiles(list(pk), shape_type = s), "failed_ids"), 0)
  }
})

test_that("sm_fit_batch_profiles() fits at the depth column", {
  d <- seq(5, 200, by = 5)
  p <- data.frame(depth = d, property = 10 + 30 * sm_shape_sigmoid(d, c(60, 120)))
  fit <- sm_fit_batch_profiles(list(p, p))
  expect_equal(fit$params[[1]], c(60, 120), tolerance = 1e-3)
  expect_no_error(sm_fit_batch_profiles(list(p, transform(p, depth = as.integer(depth)))))
  p2 <- transform(p, depth = depth + 1)
  expect_error(sm_fit_batch_profiles(list(p, p2)), "same depths")
})
