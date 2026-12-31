test_that("the Arrow spline bridge matches its installed build mode", {
  skip_if_not_installed("nanoarrow")
  rows <- data.frame(
    id = c(1L, 2L, 2L, 2L, 3L),
    top = c(0, 0, 10, 20, 0),
    bottom = c(10, 10, 20, 30, 10),
    value = c(5, 9, 6, 4, 2)
  )
  input <- nanoarrow::as_nanoarrow_array_stream(rows)
  features <- strsplit(Sys.getenv("SAVVY_FEATURES"), "[,[:space:]]+")[[1L]]
  if (!"arrow" %in% features) {
    expect_error(sm_mpspline_arrow(input), "built without Arrow support")
    expect_true(nanoarrow::nanoarrow_pointer_is_valid(input))
    expect_equal(nanoarrow::convert_array_stream(input), rows)
    return(invisible(NULL))
  }

  output <- sm_mpspline_arrow(input)
  expect_false(nanoarrow::nanoarrow_pointer_is_valid(input))
  expect_true(nanoarrow::nanoarrow_pointer_is_valid(output))
  schema <- nanoarrow::infer_nanoarrow_schema(output)
  expect_identical(names(schema$children), c("id", "seg_top", "seg_bottom", "c0", "c1", "c2"))
  expect_identical(unname(vapply(schema$children, function(field) field$format, "")),
                   c("i", rep("g", 5)))
  result <- nanoarrow::convert_array_stream(output)
  expect_identical(unique(result$id), c(1L, 2L, 3L))
  if (nanoarrow::nanoarrow_pointer_is_valid(output)) {
    nanoarrow::nanoarrow_pointer_release(output)
  }
  expect_false(nanoarrow::nanoarrow_pointer_is_valid(output))

  fit <- sm_mpspline_csr(rows$top, rows$bottom, rows$value, c(0, 1, 4, 5))$fit
  segments <- diff(fit$seg_offsets)
  expect_equal(result$id, rep(c(1L, 2L, 3L), segments))
  bounds <- split(fit$bounds, rep(seq_along(segments), segments + 1L))
  expect_equal(result$seg_top, unlist(lapply(bounds, head, -1L), use.names = FALSE))
  expect_equal(result$seg_bottom, unlist(lapply(bounds, tail, -1L), use.names = FALSE))
  expect_equal(result$c0, fit$c0)
  expect_equal(result$c1, fit$c1)
  expect_equal(result$c2, fit$c2)

  batches <- list(rows[1:2, ], rows[FALSE, ], rows[3, ], rows[4:5, ])
  input <- nanoarrow::basic_array_stream(lapply(batches, nanoarrow::as_nanoarrow_array))
  output <- sm_mpspline_arrow(input)
  expect_false(nanoarrow::nanoarrow_pointer_is_valid(input))
  expect_equal(nanoarrow::convert_array_stream(output), result)

  input <- nanoarrow::as_nanoarrow_array_stream(rows["id"])
  output <- nanoarrow::nanoarrow_allocate_array_stream()
  expect_error(mpspline_fit_arrow_stream(input, output, 0.1), "missing required column 'top'")
  expect_false(nanoarrow::nanoarrow_pointer_is_valid(input))
  expect_false(nanoarrow::nanoarrow_pointer_is_valid(output))

  output <- sm_mpspline_arrow(rows)
  nanoarrow::nanoarrow_pointer_release(output)
  expect_false(nanoarrow::nanoarrow_pointer_is_valid(output))
})
