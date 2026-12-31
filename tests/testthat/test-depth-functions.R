depth_fixture_path <- function() testthat::test_path("fixtures", "motif_reference.csv")

depth_families <- c("constant", "linear", "decay", "bell")
depth_quantities <- c("value", "mean", "integral")

depth_base_params <- list(
  constant = list(value = 5),
  linear = list(surface = 10, slope = -0.1),
  decay = list(baseline = 2, amplitude = 3, length = 20),
  bell = list(baseline = 2, amplitude = 3, center = 40, width = 10)
)

depth_run <- function(quantity, family, a, b, params) {
  switch(quantity,
         value = sm_depth_value(family, a, params),
         mean = sm_depth_mean(family, a, b, params),
         integral = sm_depth_integral(family, a, b, params))
}

# Value plus the messages of every warning raised by `expr`.
depth_capture <- function(expr) {
  msgs <- character()
  value <- withCallingHandlers(expr, warning = function(w) {
    msgs <<- c(msgs, conditionMessage(w))
    invokeRestart("muffleWarning")
  })
  list(value = value, msgs = msgs)
}

depth_scaled <- function(actual, expected) {
  abs(actual - expected) / pmax(1, abs(expected))
}

depth_kv <- function(s) {
  parts <- strsplit(strsplit(s, ";", fixed = TRUE)[[1]], "=", fixed = TRUE)
  stats::setNames(as.numeric(vapply(parts, `[`, "", 2L)),
                  vapply(parts, `[`, "", 1L))
}

# Fixture motifs to the R family and parameters, as in the Rust test.
depth_fixture_call <- function(motif, parameters) {
  p <- depth_kv(parameters)
  switch(motif,
         M0 = list("constant", list(value = unname(p["B"]))),
         M1 = list("linear", list(surface = unname(p["B"]), slope = unname(p["s"]))),
         M2 = list("linear", list(surface = unname(p["B"]), slope = -unname(p["s"]))),
         M3 = list("decay", list(baseline = unname(p["B"]), amplitude = unname(p["A"]),
                                 length = unname(p["L"]))),
         M5 = list("bell", list(baseline = unname(p["B"]), amplitude = unname(p["A"]),
                                center = unname(p["c"]), width = unname(p["w"]))),
         M6 = list("bell", list(baseline = unname(p["B"]), amplitude = -unname(p["A"]),
                                center = unname(p["c"]), width = unname(p["w"]))),
         NULL)
}

# Exact-R integral of `f` over [a, b] with formulas written here, not taken
# from the package.
depth_truth_fn <- function(family, p) {
  switch(family,
         constant = function(z) p$value + 0 * z,
         linear = function(z) p$surface + p$slope * z,
         decay = function(z) p$baseline + p$amplitude * exp(-z / p$length),
         bell = function(z) p$baseline +
           p$amplitude * exp(-(z - p$center)^2 / (2 * p$width^2)))
}

depth_truth_integral <- function(family, p, a, b) {
  integrate(depth_truth_fn(family, p), a, b, rel.tol = 1e-10)$value
}

test_that("reference fixture rows match at 1e-10 for value, integral and mean", {
  expect_identical(unname(tools::md5sum(depth_fixture_path())),
                   "3755001d1961668511fd876e2e1626fe")
  x <- utils::read.csv(depth_fixture_path(), stringsAsFactors = FALSE)
  x <- x[x$motif %in% c("M0", "M1", "M2", "M3", "M5", "M6"), ]
  expect_equal(nrow(x), 30L)
  worst <- c(value = 0, integral = 0, mean = 0)
  for (i in seq_len(nrow(x))) {
    spec <- depth_fixture_call(x$motif[i], x$parameters[i])
    family <- spec[[1]]
    p <- spec[[2]]
    a <- x$a[i]
    b <- x$b[i]
    actual <- c(
      value = sm_depth_value(family, x$depth[i], p),
      integral = sm_depth_integral(family, a, b, p),
      mean = sm_depth_mean(family, a, b, p)
    )
    expected <- c(value = x$point[i], integral = x$integral[i], mean = x$average[i])
    scaled <- depth_scaled(actual, expected)
    worst <- pmax(worst, scaled)
    expect_lte(scaled[["value"]], 1e-10)
    expect_lte(scaled[["integral"]], 1e-10)
    expect_lte(scaled[["mean"]], 1e-10)
  }
  message("largest scaled error: ", paste(names(worst), signif(worst, 3), sep = " ", collapse = ", "))
})

test_that("integrals and means agree with integrate() on written formulas", {
  cases <- list(
    list("constant", list(value = 5)),
    list("linear", list(surface = 10, slope = -0.1)),
    list("linear", list(surface = -3, slope = 0.25)),
    list("decay", list(baseline = 2, amplitude = 3, length = 20)),
    list("decay", list(baseline = -1, amplitude = -4, length = 0.5)),
    list("bell", list(baseline = 2, amplitude = 3, center = 40, width = 10)),
    list("bell", list(baseline = 0.5, amplitude = -2, center = -5, width = 0.7))
  )
  intervals <- list(c(0, 30), c(10, 95), c(-10, 10), c(0, 200))
  for (cs in cases) {
    family <- cs[[1]]
    p <- cs[[2]]
    for (iv in intervals) {
      a <- iv[1]
      b <- iv[2]
      truth <- depth_truth_integral(family, p, a, b)
      integral <- sm_depth_integral(family, a, b, p)
      mean <- sm_depth_mean(family, a, b, p)
      expect_lte(depth_scaled(integral, truth), 1e-9, label = paste(family, a, b))
      expect_lte(depth_scaled(mean, truth / (b - a)), 1e-9, label = paste(family, a, b))
      m <- (a + b) / 2
      split <- sm_depth_integral(family, a, m, p) + sm_depth_integral(family, m, b, p)
      expect_lte(depth_scaled(split, integral), 1e-10, label = paste(family, "split", a, b))
    }
    # thin interval against the value at its midpoint
    for (z in c(-4, 20, 60)) {
      h <- 1e-6
      thin <- sm_depth_mean(family, z, z + h, p)
      mid <- sm_depth_value(family, z + h / 2, p)
      expect_lte(depth_scaled(thin, mid), 1e-9, label = paste(family, "thin", z))
    }
  }
})

test_that("integrals and means reach the limits of zero slope, zero amplitude and large scales", {
  expect_equal(sm_depth_mean("linear", 0, 50, list(surface = 7, slope = 0)), 7, tolerance = 1e-12)
  expect_equal(sm_depth_integral("linear", 0, 50, list(surface = 7, slope = 0)), 350, tolerance = 1e-12)
  expect_equal(sm_depth_mean("decay", 0, 50, list(baseline = 2, amplitude = 0, length = 20)), 2,
               tolerance = 1e-12)
  expect_equal(sm_depth_mean("bell", 0, 50, list(baseline = 2, amplitude = 0, center = 25, width = 9)),
               2, tolerance = 1e-12)
  big_length <- list(baseline = 2, amplitude = 3, length = 1e12)
  big_width <- list(baseline = 2, amplitude = 3, center = 25, width = 1e6)
  for (cs in list(list("decay", big_length), list("bell", big_width))) {
    truth <- depth_truth_integral(cs[[1]], cs[[2]], 0, 50)
    expect_lte(depth_scaled(sm_depth_integral(cs[[1]], 0, 50, cs[[2]]), truth), 1e-9)
    expect_lte(depth_scaled(sm_depth_mean(cs[[1]], 0, 50, cs[[2]]), truth / 50), 1e-9)
  }
})

test_that("missing inputs give NA (not NaN) with no warning, for every family and quantity", {
  for (family in depth_families) {
    for (q in depth_quantities) {
      slots <- c(if (q != "value") "b", "a", names(depth_base_params[[family]]))
      for (slot in slots) {
        for (miss in list(NA_real_, NaN)) {
          a <- 10
          b <- 30
          p <- depth_base_params[[family]]
          if (slot == "a") a <- miss
          if (slot == "b") b <- miss
          if (!(slot %in% c("a", "b"))) p[[slot]] <- miss
          r <- depth_capture(depth_run(q, family, a, b, p))
          label <- paste(family, q, slot)
          expect_true(all(is.na(r$value) & !is.nan(r$value)), label = label)
          expect_length(r$msgs, 0L)
        }
      }
    }
  }
})

test_that("each invalid row kind gives NA and one warning counting one invalid row", {
  for (family in depth_families) {
    for (q in depth_quantities) {
      base <- depth_base_params[[family]]
      cases <- list()
      cases$inf_top <- list(a = -Inf, b = 30, p = base)
      for (nm in names(base)) {
        for (bad in c(Inf, -Inf)) {
          p <- base
          p[[nm]] <- bad
          cases[[paste("inf", nm, bad)]] <- list(a = 10, b = 30, p = p)
        }
      }
      if (family %in% c("decay", "bell")) {
        for (nm in intersect(c("length", "width"), names(base))) {
          for (bad in c(0, -1)) {
            p <- base
            p[[nm]] <- bad
            cases[[paste(nm, bad)]] <- list(a = 10, b = 30, p = p)
          }
        }
      }
      if (q != "value") {
        cases$inf_bottom <- list(a = 10, b = Inf, p = base)
        cases$top_above_bottom <- list(a = 30, b = 10, p = base)
      }
      for (nm in names(cases)) {
        cs <- cases[[nm]]
        r <- depth_capture(depth_run(q, family, cs$a, cs$b, cs$p))
        label <- paste(family, q, nm)
        expect_true(all(is.na(r$value) & !is.nan(r$value)), label = label)
        expect_length(r$msgs, 1L)
        expect_match(r$msgs, "^1 of 1 rows are invalid", label = label)
      }
    }
  }
})

test_that("a zero-thickness interval has mean NA and integral 0 with no warning", {
  for (family in depth_families) {
    p <- depth_base_params[[family]]
    m <- depth_capture(sm_depth_mean(family, 15, 15, p))
    expect_true(is.na(m$value) && !is.nan(m$value), label = family)
    expect_length(m$msgs, 0L)
    i <- depth_capture(sm_depth_integral(family, 15, 15, p))
    expect_identical(i$value, 0)
    expect_length(i$msgs, 0L)
  }
  # the parameter rules still apply at zero thickness
  r <- depth_capture(sm_depth_integral("decay", 15, 15,
                                       list(baseline = 2, amplitude = 3, length = 0)))
  expect_true(is.na(r$value))
  expect_length(r$msgs, 1L)
})

test_that("several bad rows for different reasons give one warning with exact counts", {
  # rows: valid, length 0, missing, length -5, Inf depth
  r <- depth_capture(sm_depth_value("decay", c(0, 0, NA, 0, Inf), list(
    baseline = 2, amplitude = 3, length = c(20, 0, NA, -5, 20))))
  expect_length(r$msgs, 1L)
  expect_match(r$msgs, "3 of 5 rows")
  expect_equal(r$value[1], 2 + 3)
  expect_true(all(is.na(r$value[-1]) & !is.nan(r$value[-1])))

  # rows: missing a, valid, infinite top, top above bottom, zero thickness, missing NaN b
  r <- depth_capture(sm_depth_mean("linear",
    top = c(NA, 10, Inf, 30, 10, 10, 10), bottom = c(20, 20, 20, 10, 10, NaN, 20),
    params = list(surface = 10, slope = 0)))
  expect_length(r$msgs, 1L)
  expect_match(r$msgs, "2 of 7 rows")
  expect_equal(r$value[2], 10)
  expect_true(all(is.na(r$value[c(1, 3, 4, 5, 6)]) & !is.nan(r$value[c(1, 3, 4, 5, 6)])))
})

test_that("rows with only missing values give no warning", {
  r <- depth_capture(sm_depth_integral("bell", c(NA, 0, NaN), c(10, NA, 30),
                                       list(baseline = 1, amplitude = 1, center = 5, width = NA)))
  expect_length(r$msgs, 0L)
  expect_true(all(is.na(r$value) & !is.nan(r$value)))
})

test_that("results do not depend on the other rows", {
  family <- "bell"
  top <- c(0, 10, NA, 30, 5, 20)
  bottom <- c(30, 40, 60, 10, 5, 80)
  p <- list(baseline = c(1, 2, 3, 4, 5, 6), amplitude = 2, center = c(10, 20, 30, 40, 50, 60),
            width = c(5, 0, 5, 5, 5, 8))
  full <- suppressWarnings(sm_depth_mean(family, top, bottom, p))
  perm <- c(6, 2, 5, 1, 4, 3)
  permuted_p <- lapply(p, function(v) if (length(v) == 1L) v else v[perm])
  reordered <- suppressWarnings(sm_depth_mean(family, top[perm], bottom[perm], permuted_p))
  expect_identical(reordered, full[perm])

  # add an extra leading row, then remove it again
  extra_p <- lapply(p, function(v) if (length(v) == 1L) v else c(99, v))
  with_extra <- suppressWarnings(sm_depth_mean(family, c(-50, top), c(-40, bottom), extra_p))
  expect_identical(with_extra[-1], full)
  without <- suppressWarnings(sm_depth_mean(family, top[-2], bottom[-2],
                                            lapply(p, function(v) if (length(v) == 1L) v else v[-2])))
  expect_identical(without, full[-2])
})

test_that("the three parameter forms give identical results", {
  as_list <- list(baseline = 2, amplitude = c(3, 4), length = 20)
  as_df <- data.frame(baseline = 2, amplitude = c(3, 4), length = 20)
  depths <- c(0, 15)
  r1 <- sm_depth_value("decay", depths, as_list)
  r2 <- sm_depth_value("decay", depths, as_df)
  expect_identical(r1, r2)
  reordered <- list(length = 20, amplitude = c(3, 4), baseline = 2)
  expect_identical(sm_depth_value("decay", depths, reordered), r1)

  one <- sm_depth_value("decay", 5, c(baseline = 2, amplitude = 3, length = 20))
  expect_identical(one, sm_depth_value("decay", 5, list(baseline = 2, amplitude = 3, length = 20)))
  expect_identical(sm_depth_value("decay", 5, c(length = 20, baseline = 2, amplitude = 3)), one)
})

test_that("integer and logical NA inputs behave like the double inputs", {
  p <- list(surface = 10, slope = -0.1)
  expect_identical(sm_depth_value("linear", 5L, p), sm_depth_value("linear", 5, p))
  expect_identical(sm_depth_value("linear", NA, p), NA_real_)
  expect_identical(sm_depth_value("linear", NA_integer_, p), NA_real_)
  expect_identical(sm_depth_mean("linear", NA, NA_integer_, p), NA_real_)
  expect_identical(sm_depth_value("constant", 5, list(value = NA_integer_)), NA_real_)
  expect_identical(sm_depth_value("constant", 5, c(value = NA)), NA_real_)
  expect_identical(sm_depth_value("constant", c(1, 2), list(value = NA)), c(NA_real_, NA_real_))
})

test_that("no names or attributes are carried into the result", {
  p <- data.frame(surface = c(10, 20), slope = c(-0.1, 0))
  r <- sm_depth_mean("linear", c(a = 0, b = 0), c(a = 30, b = 30), p)
  expect_null(names(r))
  expect_identical(attributes(r), NULL)
  expect_identical(attributes(sm_depth_value("constant", c(x = 1), c(value = 3))), NULL)
})

test_that("zero length gives numeric(0) without warning, and mismatched lengths error", {
  expect_identical(sm_depth_value("linear", numeric(0), list(surface = 1, slope = 2)), numeric(0))
  expect_identical(sm_depth_integral("decay", numeric(0), numeric(0),
                                     list(baseline = 1, amplitude = 2, length = 3)), numeric(0))
  expect_error(sm_depth_value("linear", numeric(0), list(surface = c(1, 2), slope = 2)),
               "lengths")
  expect_error(sm_depth_value("linear", c(0, 1, 2), list(surface = c(1, 2), slope = 2)),
               "lengths")
})

test_that("family errors name the family and the allowed values", {
  bad_families <- list("exponential", "peak", "Linear", "lin", "", NA_character_,
                       c("linear", "linear"), NULL, 1)
  for (f in bad_families) {
    expect_error(sm_depth_value(f, 0, list(value = 1)), "family must be one of")
    expect_error(sm_depth_mean(f, 0, 1, list(value = 1)), "family must be one of")
    expect_error(sm_depth_integral(f, 0, 1, list(value = 1)), "family must be one of")
  }
})

test_that("parameter errors name the family and expected names", {
  for (family in depth_families) {
    expected <- depth_base_params[[family]]
    p_nms <- names(expected)
    msg <- paste0("params for family \"", family, "\" must be named")
    expect_error(sm_depth_value(family, 0, expected[-1]), msg, fixed = TRUE)
    expect_error(sm_depth_value(family, 0, c(expected, list(extra = 1))), msg, fixed = TRUE)
    expect_error(sm_depth_value(family, 0, c(expected, list(id = "a"))), "unknown: id", fixed = TRUE)
    unnamed <- unname(expected)
    expect_error(sm_depth_value(family, 0, unnamed), "every element of params must be named")
    dup <- c(expected, expected[1])
    expect_error(sm_depth_value(family, 0, dup), "duplicated parameter names")
    expect_error(sm_depth_value(family, 0, NULL), "params must be a named list")
    expect_error(sm_depth_value(family, 0, "x"), "must be named")
    expect_error(sm_depth_value(family, 0, setNames(expected, c(p_nms[-1], NA))),
                 "every element of params must be named")
    for (nm in p_nms) {
      for (bad in list("a", factor("1"), TRUE)) {
        p <- expected
        p[[nm]] <- bad
        expect_error(sm_depth_value(family, 0, p),
                     paste0("parameter \"", nm, "\" of family \"", family, "\""), fixed = TRUE)
      }
    }
  }
  # partial names and families from other sets are errors
  expect_error(sm_depth_value("decay", 0, list(baseline = 2, amp = 3, length = 20)), "unknown: amp")
  expect_error(sm_depth_value("decay", 0, list(baseline = 2, amplitude = 3, len = 20)), "unknown: len")
  expect_error(sm_depth_value("linear", 0, list(surface = 10, slo = -0.1)), "unknown: slo")
})

test_that("depth, top and bottom errors name the R argument, not a Rust term", {
  p <- list(surface = 10, slope = -0.1)
  expect_error(sm_depth_value("linear", NULL, p), "depth must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_value("linear", "5", p), "depth must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_value("linear", factor(5), p), "depth must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_mean("linear", NULL, 10, p), "top must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_mean("linear", 0, NULL, p), "bottom must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_integral("linear", 0, NULL, p), "bottom must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_integral("linear", TRUE, 10, p), "top must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_value("linear", TRUE, p), "depth must be a numeric vector", fixed = TRUE)
})

test_that("logical values other than NA are rejected everywhere", {
  p <- list(surface = 10, slope = -0.1)
  expect_error(sm_depth_value("linear", c(NA, TRUE), p), "depth must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_value("linear", c(NA, FALSE), p), "depth must be a numeric vector", fixed = TRUE)
  expect_error(sm_depth_value("linear", 1, list(surface = TRUE, slope = 1)),
               "parameter \"surface\"", fixed = TRUE)
})

test_that("the depth-function help page examples run", {
  expect_length(sm_depth_value("linear", c(0, 30, 60), list(surface = 10, slope = -0.1)), 3L)
  expect_length(sm_depth_mean("linear", top = c(0, 0), bottom = c(30, 30),
                              params = data.frame(surface = c(10, 20), slope = c(-0.1, 0))), 2L)
})

test_that("zero-length arguments give numeric(0) with no warning, for all three functions", {
  for (family in depth_families) {
    base <- depth_base_params[[family]]
    empty_p <- lapply(base, function(v) numeric(0))
    for (q in depth_quantities) {
      r <- depth_capture(depth_run(q, family, numeric(0), numeric(0), empty_p))
      expect_identical(r$value, numeric(0), label = paste(family, q, "all zero"))
      expect_length(r$msgs, 0L)
      if (q != "value") {
        r <- depth_capture(depth_run(q, family, numeric(0), 30, base))
        expect_identical(r$value, numeric(0), label = paste(family, q, "top zero"))
        expect_length(r$msgs, 0L)
        r <- depth_capture(depth_run(q, family, 10, numeric(0), base))
        expect_identical(r$value, numeric(0), label = paste(family, q, "bottom zero"))
        expect_length(r$msgs, 0L)
      } else {
        r <- depth_capture(depth_run(q, family, numeric(0), NULL, base))
        expect_identical(r$value, numeric(0), label = paste(family, q, "depth zero"))
        expect_length(r$msgs, 0L)
      }
      for (nm in names(base)) {
        p <- base
        p[[nm]] <- numeric(0)
        r <- depth_capture(depth_run(q, family, 10, 30, p))
        expect_identical(r$value, numeric(0), label = paste(family, q, nm, "zero"))
        expect_length(r$msgs, 0L)
      }
    }
  }
})

test_that("zero length mixed with length above one is an error, for all three functions", {
  for (family in depth_families) {
    base <- depth_base_params[[family]]
    for (q in depth_quantities) {
      if (q == "value") {
        expect_error(depth_run(q, family, numeric(0), NULL, lapply(base, function(v) c(v, v))),
                     "lengths", label = paste(family, q, "zero depth"))
      } else {
        expect_error(depth_run(q, family, numeric(0), c(30, 40), base),
                     "lengths", label = paste(family, q, "zero top"))
        expect_error(depth_run(q, family, c(10, 20), numeric(0), base),
                     "lengths", label = paste(family, q, "zero bottom"))
      }
      for (nm in names(base)) {
        p <- base
        p[[nm]] <- c(1, 2)
        expect_error(depth_run(q, family, numeric(0), if (q != "value") 30, p),
                     "lengths", label = paste(family, q, nm, "zero mixed"))
      }
    }
  }
})

test_that("incompatible argument lengths are an error, for all three functions", {
  for (family in depth_families) {
    base <- depth_base_params[[family]]
    for (q in depth_quantities) {
      if (q == "value") {
        expect_error(depth_run(q, family, c(0, 1, 2), NULL, lapply(base, function(v) c(v, v))),
                     "lengths", label = paste(family, q, "depth 3, params 2"))
      } else {
        expect_error(depth_run(q, family, c(0, 1, 2), c(10, 20), base),
                     "lengths", label = paste(family, q, "top 3, bottom 2"))
        expect_error(depth_run(q, family, c(0, 1, 2), c(10, 20, 30, 40), base),
                     "lengths", label = paste(family, q, "top 3, bottom 4"))
        expect_error(depth_run(q, family, c(0, 1, 2), c(10, 20, 30),
                               lapply(base, function(v) c(v, v))),
                     "lengths", label = paste(family, q, "top 3, params 2"))
      }
    }
  }
})

test_that("parameter name and type errors hold for all three functions", {
  for (family in depth_families) {
    expected <- depth_base_params[[family]]
    p_nms <- names(expected)
    msg <- paste0("params for family \"", family, "\" must be named")
    for (q in depth_quantities) {
      expect_error(depth_run(q, family, 10, 30, expected[-1]), msg, fixed = TRUE,
                   label = paste(family, q, "missing"))
      expect_error(depth_run(q, family, 10, 30, c(expected, list(extra = 1))), msg, fixed = TRUE,
                   label = paste(family, q, "extra"))
      expect_error(depth_run(q, family, 10, 30, c(expected, list(id = "a"))),
                   "unknown: id", fixed = TRUE, label = paste(family, q, "id column"))
      expect_error(depth_run(q, family, 10, 30, unname(expected)),
                   "every element of params must be named", fixed = TRUE,
                   label = paste(family, q, "unnamed"))
      expect_error(depth_run(q, family, 10, 30, c(expected, expected[1])),
                   "duplicated parameter names", fixed = TRUE, label = paste(family, q, "duplicate"))
      for (nm in p_nms) {
        if (length(p_nms) > 1L) {
          partial <- sub(".$", "", nm)
          p <- expected
          names(p)[names(p) == nm] <- partial
          expect_error(depth_run(q, family, 10, 30, p), paste0("unknown: ", partial),
                       fixed = TRUE, label = paste(family, q, partial, "partial"))
        }
        for (bad in list("a", factor("1"), TRUE)) {
          p <- expected
          p[[nm]] <- bad
          expect_error(depth_run(q, family, 10, 30, p),
                       paste0("parameter \"", nm, "\" of family \"", family, "\""),
                       fixed = TRUE, label = paste(family, q, nm, class(bad)))
        }
      }
    }
  }
  for (q in depth_quantities) {
    expect_error(depth_run(q, "exponential", 10, 30, list(baseline = 2, amplitude = 3, length = 20)),
                 "family must be one of", fixed = TRUE, label = paste(q, "exponential"))
    expect_error(depth_run(q, "peak", 10, 30, list(baseline = 2, amplitude = 3, center = 5, width = 1)),
                 "family must be one of", fixed = TRUE, label = paste(q, "peak"))
  }
})

test_that("valid rows that overflow give Inf with no warning, for all three functions", {
  huge <- 1e308
  cases <- list(
    linear = list(surface = huge, slope = huge),
    decay = list(baseline = 1.7e308, amplitude = 1.7e308, length = 1e308),
    bell = list(baseline = huge, amplitude = huge, center = 10, width = 10)
  )
  for (family in names(cases)) {
    p <- cases[[family]]
    for (q in depth_quantities) {
      r <- depth_capture(depth_run(q, family, 10, 20, p))
      expect_identical(r$value, Inf, label = paste(family, q))
      expect_length(r$msgs, 0L)
    }
  }
})
