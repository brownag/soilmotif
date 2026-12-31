
#' Scale a vector to be between specified limits
#'
#' Scales a numeric vector to specified limits while preserving natural asymptotes.
#' Uses proportional scaling: maps the shape function's actual range into the
#' target range without forcing endpoints. This allows sigmoid asymptotes to
#' remain at their natural values (~0.07, ~0.93) instead of being forced to
#' exactly min/max of observed data.
#'
#' @param x numeric. A numeric vector to be scaled to new low/high values.
#' @param xlim numeric. Length 2 vector with low and high value limits to be applied to `x`.
#' @param shape_range numeric. Length 2 vector with the natural [min, max] range of the shape
#'   function output. If NULL (default), uses range of x (legacy behavior that forces asymptotes).
#'
#' @return numeric vector, scaled proportionally to fit within xlim while preserving
#'   the relationship between shape_range and xlim
#' @noRd
#' @keywords internal
.scaleprop <- function(x, xlim = c(min(x), max(x)), shape_range = NULL) {
  # If shape_range provided, use it for proportional scaling (preserves asymptotes)
  # Otherwise fall back to normalizing based on x itself (forces asymptotes to xlim)
  if (!is.null(shape_range) && length(shape_range) == 2) {
    shape_min <- shape_range[1]
    shape_max <- shape_range[2]
    
    if (abs(shape_max - shape_min) < 1e-10) {
      return(rep((xlim[1] + xlim[2]) / 2, length(x)))
    }
    
    # Proportional scaling: preserve relationship between shape output and target range
    # If shape outputs [0, 1], maps linearly to [xlim[1], xlim[2]]
    # If shape outputs [0.07, 0.93], those asymptotes are preserved proportionally
    result <- xlim[1] + (x - shape_min) / (shape_max - shape_min) * (xlim[2] - xlim[1])
  } else {
    # Legacy behavior: normalize x to [0, 1] then scale to xlim (FORCES asymptotes)
    x_min <- min(x, na.rm = TRUE)
    x_max <- max(x, na.rm = TRUE)
    if (abs(x_max - x_min) < 1e-10) {
      # Constant x has no range to stretch: return the midpoint of xlim
      return(rep((xlim[1] + xlim[2]) / 2, length(x)))
    }
    x_normalized <- (x - x_min) / (x_max - x_min)
    result <- xlim[1] + x_normalized * (xlim[2] - xlim[1])
  }
  
  if (isTRUE(xlim[1] == xlim[2])) return(rep(xlim[1], length(x)))

  # Clamp to xlim bounds for safety
  pmin(pmax(xlim[1], result), xlim[2])
}

#' Check for required suggested packages
#'
#' Internal helper for checking and requiring suggested package dependencies.
#' Follows the pattern established in R/preprocess.R and R/spline.R.
#'
#' @param pkg character. Package name to check for.
#' @param reason character. Description of why the package is needed (for error message).
#' @return invisible TRUE if package is available, otherwise throws error.
#' @noRd
#' @keywords internal
.require_package <- function(pkg, reason = "this functionality") {
  if (!requireNamespace(pkg, quietly = TRUE)) {
    stop(sprintf("Package '%s' is required for %s.\nInstall with: install.packages('%s')",
                 pkg, reason, pkg),
         call. = FALSE)
  }
}

# NOTE: sm_recommend_optimizer() is defined in fit.R (exported).
# It uses the Rust backend when available for sophisticated algorithm selection
# based on problem dimensionality, size, and objective function smoothness.

#' Get shape function by name
#'
#' Internal helper to retrieve a shape function by its name string.
#' Handles both "sigmoid" and "sm_shape_sigmoid" naming formats.
#'
#' @param shape_family character. Shape function name
#' @return A shape function (callable)
#' @noRd
#' @keywords internal
.get_shape_function <- function(shape_family) {
  # Handle both "sigmoid" and "sm_shape_sigmoid" formats
  if (grepl("^sm_shape_", shape_family)) {
    shape_name <- sub("^sm_shape_", "", shape_family)
  } else {
    shape_name <- shape_family
  }

  switch(shape_name,
    "sigmoid" = sm_shape_sigmoid,
    "wetting_front" = sm_shape_wetting_front,
    "uniform" = sm_shape_uniform,
    "gradational" = sm_shape_gradational,
    "exponential" = sm_shape_exponential,
    "abrupt" = sm_shape_abrupt,
    "peak" = sm_shape_peak,
    "minimax" = sm_shape_minimax,
    # Default fallback
    sm_shape_sigmoid
  )
}

# Name of a built-in shape function, or "custom"
.shape_family_name <- function(FUN) {
  for (nm in c("sigmoid", "wetting_front", "uniform", "gradational",
               "exponential", "abrupt", "peak", "minimax")) {
    if (identical(FUN, get(paste0("sm_shape_", nm)))) return(nm)
  }
  "custom"
}

# Several shapes scale or clamp to the depths they are evaluated at, so a curve is
# always evaluated at the depths of the fit and interpolated from there. Depths
# outside the fit take the value at its end.
.curve_at <- function(fit_depths, values, depths) {
  if (identical(as.numeric(fit_depths), as.numeric(depths))) return(values)
  stats::approx(fit_depths, values, xout = depths, rule = 2)$y
}

# Curves of all bootstrap samples (depths x samples)
.predict_bootstrap <- function(boot, depths) {
  settings <- boot$settings
  up <- is.null(settings$ascending) || settings$ascending
  FUN <- .get_shape_function(settings$shape_family)
  curves <- vapply(seq_len(nrow(boot$param_samples)), function(i) {
    .curve_at(boot$depths, sm_motif(boot$observed, boot$param_samples[i, ], FUN = FUN,
                                   ascending = up, depths = boot$depths,
                                   levels = boot$level_samples[i, ]), depths)
  }, numeric(length(depths)))
  matrix(curves, nrow = length(depths))
}

# Least-squares lower and upper level for a shape on [0, 1], with upper >= lower.
# Data that run against the shape give a flat curve at their mean.
.fit_levels <- function(observed, shape) {
  dev <- shape - mean(shape)
  slope <- sum(dev * (observed - mean(observed))) / sum(dev^2)
  if (!is.finite(slope) || slope <= 0) return(rep(mean(observed), 2))
  lower <- mean(observed) - slope * mean(shape)
  c(lower, lower + slope)
}

# Keep a search where the parameters mean something: ordered depths, positive
# widths and rates, centers inside the profile. The Rust optimizer does the same.
.canonical_params <- function(family, p, depths) {
  lo <- min(depths)
  hi <- max(depths)
  width <- hi - lo
  # unlike a clamp, this gives the search a slope to come back from outside
  reflect <- function(v, from, to) {
    span <- max(to - from, 1e-300)
    t <- pmin(pmax(v - from, -1e9 * span), 1e9 * span) %% (2 * span)
    ifelse(v >= from & v <= to, v, from + pmin(t, 2 * (to - from) - t))
  }
  if (length(p) < 2 && family != "abrupt") return(p)
  switch(family,
    gradational = ,
    sigmoid = ,
    wetting_front = {
      # a ramp that starts or ends outside the profile is the same line with other levels
      beyond <- if (family == "gradational") 0 else width
      p[1:2] <- sort(p[1:2])
      p[1:2] <- sort(c(reflect(p[1], lo - beyond, hi), reflect(p[2], lo, hi + beyond)))
    },
    # the levels take the place of the surface value
    exponential = p[1:2] <- c(1, reflect(abs(p[2]), 0.01 / max(width, 1e-9), 1000 / max(width, 1e-9))),
    abrupt = ,
    peak = ,
    minimax = {
      centers <- seq(1, min(length(p), if (family == "minimax") 4 else 2), by = 2)
      p[centers] <- reflect(p[centers], lo, hi)
      widths <- centers[centers < length(p)] + 1
      floor <- if (family == "abrupt") 0.1 else 1e-6
      p[widths] <- reflect(abs(p[widths]), floor, max(2 * width, floor))
    }
  )
  p
}

# Starts that cover the profile, for shapes with several optima (a list of vectors).
# The Rust optimizer uses the same ones.
.candidate_starts <- function(family, params, depths) {
  width <- max(depths) - min(depths)
  # closer together near the ends, where a narrow transition has few depths
  at <- min(depths) + width * c(0, 0.02, 0.05, 1:7 / 8, 0.95, 0.98, 1)
  pairs <- expand.grid(at, at)
  ordered <- as.matrix(pairs[pairs[[1]] < pairs[[2]], ])
  starts <- switch(family,
    gradational = ,
    sigmoid = ,
    wetting_front = ordered,
    exponential = cbind(params[1], exp(seq(log(0.01), log(1000), length.out = 30)) / width),
    # a thin layer shows only from a center close to it
    abrupt = ,
    peak = as.matrix(expand.grid(c(at, min(depths) + width * 1:23 / 24), width / c(40, 15, 6, 2.5))),
    minimax = {
      p <- as.matrix(pairs[pairs[[1]] != pairs[[2]], ])
      p <- rbind(cbind(p, width / 15), cbind(p, width / 6))
      p[, c(1, 3, 2, 3)]
    }
  )
  lapply(seq_len(NROW(starts)), function(i) {
    p <- params
    p[seq_len(ncol(starts))] <- starts[i, ]
    p
  })
}

# Number of quantities fitted to the data, levels included
.n_fitted <- function(family, n_params) {
  switch(family,
    uniform = 1,
    exponential = 3, # the surface value cancels against the levels
    gradational = , wetting_front = , sigmoid = , peak = 4,
    abrupt = min(n_params, 2) + 2,
    minimax = 6,
    n_params + 2
  )
}

# TRUE, with a warning, if the data run against the direction of the shape
.is_flat_fit <- function(observed, fitted, family) {
  spread <- diff(range(observed))
  flat <- family != "uniform" && spread > 1e-12 * max(abs(observed)) &&
    isTRUE(diff(range(fitted)) <= 1e-6 * spread)
  if (flat) {
    warning(warningCondition(
      paste0("The fitted curve is flat: the data do not follow the shape in this direction. ",
             "Try the other value of `ascending`."),
      class = "soilmotif_flat_fit"))
  }
  flat
}

# Depths of a fit: given, or every 1 cm over `ylim`, or from 1 cm down
.fit_depths <- function(observed, depths, ylim) {
  if (is.null(depths)) {
    depths <- if (is.null(ylim)) seq_along(observed) else seq(ylim[1], ylim[2])
  }
  if (length(depths) != length(observed)) {
    stop("depths and observed must have the same length. ",
         "Got lengths ", length(depths), " and ", length(observed), ".")
  }
  depths
}

# The cheapest starts that differ: the best one for each width of a single layer, else the
# best three from different parts of the profile
.best_starts <- function(starts, costs, family, depths) {
  one_layer <- family %in% c("abrupt", "peak")
  at <- if (one_layer) 2 else if (family == "minimax") c(1, 3) else 1:2
  apart <- if (one_layer) 0 else diff(range(depths)) / 10
  chosen <- list()
  for (p in starts[order(costs)]) {
    if (all(vapply(chosen, function(q) any(abs(p[at] - q[at]) > apart), logical(1)))) {
      chosen <- c(chosen, list(p))
      if (!one_layer && length(chosen) == 3) break
    }
  }
  chosen
}
