parity_compare <- function(h, label) {
  ref <- suppressMessages(mpspline2::mpspline_tidy(
    h, var_name = "clay", lam = 0.1, vlow = 0, vhigh = 1000))$est_1cm
  ours <- suppressMessages(sm_mpspline(h, "clay", lambda = 0.1))$est_1cm
  m <- merge(ref, ours, by = c("id", "UD"), suffixes = c(".ref", ".ours"))
  expect_equal(nrow(m), nrow(ref))
  expect_equal(nrow(m), nrow(ours))
  err <- abs(m$SPLINED_VALUE.ours - m$SPLINED_VALUE.ref)
  message(sprintf("%s: max abs error %.3e, max rel error %.3e", label, max(err),
                  max((err / abs(m$SPLINED_VALUE.ref))[m$SPLINED_VALUE.ref > 1])))
  expect_true(all(err <= 1e-6 + 1e-4 * abs(m$SPLINED_VALUE.ref)))
}

jacobs_df <- function() {
  data(jacobs2000, package = "aqp", envir = environment())
  h <- as.data.frame(aqp::horizons(jacobs2000))
  h[, c("id", "top", "bottom", "clay")]
}

test_that("Unweighted 1 cm estimates match mpspline2 on jacobs2000 clay", {
  parity_compare(jacobs_df(), "jacobs2000")
})

test_that("SoilProfileCollection input gives the same fit as the data.frame", {
  data(jacobs2000, package = "aqp", envir = environment())
  a <- suppressMessages(sm_mpspline(jacobs2000, "clay"))$est_1cm
  b <- suppressMessages(sm_mpspline(jacobs_df(), "clay"))$est_1cm
  expect_equal(a, b)
})

test_that("a message reports the dropped NA horizon", {
  expect_message(sm_mpspline(jacobs_df(), "clay"), "92-5")
})

test_that("Unweighted estimates match mpspline2 for a gapped profile", {
  h <- jacobs_df()
  h <- h[!(h$id == "92-1" & h$top == 43), ]
  parity_compare(h, "jacobs2000 gapped")
})
