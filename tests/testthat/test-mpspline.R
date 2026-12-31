mp_data <- function() {
  data.frame(
    id = c("a", "a", "a", "b", "b"),
    top = c(0, 15, 40, 0, 30), bottom = c(15, 40, 90, 30, 80),
    oc = c(12, 20, 35, 10, 25),
    bd = c(1.1, 1.3, 1.4, 1.2, 1.5), rf = c(0, 0.1, 0.2, 0, 0.05)
  )
}

test_that("sm_mpspline returns mpspline2-style tables for both fidelities", {
  x <- mp_data()
  for (f in c("unweighted", "mass_weighted")) {
    r <- sm_mpspline(x, "oc", fidelity = f, bd = "bd", rf = "rf")
    expect_named(r$est_1cm, c("id", "UD", "LD", "SPLINED_VALUE"))
    expect_equal(nrow(r$est_1cm), 90 + 80)
    expect_equal(r$est_1cm$LD, r$est_1cm$UD + 1L)
    expect_true(all(is.finite(r$est_1cm$SPLINED_VALUE)))
    expect_true(all(r$est_1cm$SPLINED_VALUE >= 0 & r$est_1cm$SPLINED_VALUE <= 1000))
    expect_equal(r$est_icm[, c("id", "UD", "LD")],
                 data.frame(id = x$id, UD = x$top, LD = x$bottom))
    expect_equal(nrow(r$est_dcm), 12)
    expect_named(r$est_dcm, c("id", "UD", "LD", "SPLINED_VALUE"))
  }
})

test_that("sm_stock matches the hand-computed value for a constant profile", {
  x <- mp_data()
  x$oc <- 5
  fit <- sm_mpspline(x, "oc", bd = "bd", rf = "rf")
  s <- sm_stock(fit, 0, 50)
  mass <- function(t, b, i) (b - t) * x$bd[i] * (1 - x$rf[i])
  # first profile: horizons 1-3; 0-15, 15-40, 40-50 partial
  m <- mass(0, 15, 1) + mass(15, 40, 2) + mass(40, 50, 3)
  expect_equal(s$stock[1], 5 * m * 0.1, tolerance = 1e-5)
  expect_equal(s$id, c("a", "b"))
})

test_that("mass_weighted conserves horizon totals through R", {
  x <- mp_data()
  fit <- sm_mpspline(x, "oc", bd = "bd", rf = "rf", fidelity = "mass_weighted")
  s <- sm_stock(fit, 0, 90)
  tot <- 0.1 * sum(with(x[x$id == "a", ], oc * (bottom - top) * bd * (1 - rf)))
  expect_lt(abs(s$stock[1] - tot) / tot, 1e-7)
})

test_that("CSR validation errors are informative", {
  ok <- list(top = c(0, 10), bottom = c(10, 30), value = c(1, 2))
  call <- function(...) do.call(sm_mpspline_csr, c(ok, list(...)))
  expect_error(call(group_offsets = c(0, 1)), "end at length")
  expect_error(call(group_offsets = c(1, 2)), "start at 0")
  expect_error(call(group_offsets = c(0, 2, 1)), "nondecreasing")
  expect_error(call(group_offsets = c(0, 2), lambda = c(1, 2)), "lambda")
  expect_error(call(group_offsets = c(0, 2), fidelity = "mass_weighted"), "bd and rf")
  expect_error(sm_mpspline_csr(c(0, NaN), c(10, 30), c(1, 2), c(0, 2)), "finite")
  expect_error(sm_mpspline_csr(0, c(1, 2), 1, c(0, 1)), "equal length")
  expect_error(sm_mpspline_csr(0:64, 1:65, rep(1, 65), c(0, 65)), "profile 0")
  gap <- data.frame(id = "a", top = c(0, 30), bottom = c(20, 50), oc = c(1, 2))
  fit <- sm_mpspline(gap, "oc")
  expect_error(sm_stock(fit, 0, 50, bd = c(1, 1), rf = c(0, 0)), "profile 0")
  expect_error(sm_stock(fit, 0, 50), "bd and rf")
})

test_that("est_dcm rows belong to their profile and interval", {
  x <- data.frame(
    id = c("a", "a", "a", "b", "b"),
    top = c(0, 15, 40, 0, 30), bottom = c(15, 40, 90, 30, 80),
    clay = c(12, 20, 35, 10, 25)
  )
  both <- sm_mpspline(x, "clay")$est_dcm
  alone <- lapply(split(x, x$id), function(p) sm_mpspline(p, "clay")$est_dcm)
  alone <- do.call(rbind, unname(alone))
  expect_equal(both, alone)
})
