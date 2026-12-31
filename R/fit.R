# ============================================================================
# Constants for fitting and optimization
# ============================================================================

# Default depth range for profile evaluation
.DEFAULT_DEPTH_RANGE <- c(1, 200)

# ============================================================================
# Objective Functions
#' Objective Functions for Shape Optimization
#'
#' Calculate loss/cost metrics for comparing predicted and observed soil property values.
#' `sm_optim_rmse` computes root mean squared error; `sm_optim_ssq` computes sum of squared errors.
#'
#' @param observed numeric. Vector of observed values.
#' @param predicted numeric. Vector of predicted values.
#' @param ... Additional arguments to statistics functions `mean()`, `sum()` etc. such as `na.rm`.
#'
#' @return numeric. The computed error metric (RMSE or SSQ).
#' @rdname sm-objective
#' @export
#'
#' @examples
#' sm_optim_rmse(1:10, runif(10))
sm_optim_rmse <- function(observed, predicted, ...) {
  sqrt(mean((predicted - observed) ^ 2, ...))
}

#' @rdname sm-objective
#' @export
#'
#' @examples
#' sm_optim_ssq(1:10, runif(10))
sm_optim_ssq <- function(observed, predicted, ...) {
  sum((predicted - observed) ^ 2, ...)
}

#' Fit a Soil Property Shape Function
#'
#' @param observed A continuous vector representing a soil property; e.g. spline output or otherwise made continuous (i.e. 1 unit intervals). See methods for spline/step interpolation.
#' @param params Parameters for the shape function `FUN`
#' @param FUN Shape function. Defaults to `sm_shape_sigmoid()`
#' @param ... Additional arguments passed to `FUN`
#' @param depths numeric. Depth coordinates corresponding to observed values. The shape is evaluated at these depths.
#'   If NULL (default), `sm_motif()` evaluates every 1 cm over `ylim`, and `sm_optim()` assumes 1 cm spacing: `seq_along(observed)`.
#'   Must have the same length as observed if provided.
#' @param ylim numeric. Length 2 vector representing depth limits for evaluation. `sm_optim()` fits every 1 cm
#'   over `ylim` if `depths` is not given.
#' @param OPTFUN Objective function. Defaults to `sm_optim_rmse()`.
#' @param as_function Return function that takes depth vector as input?
#' @param scale_method character. Scaling method for mapping shape output to observed range:
#'   \code{"proportional"} (default, preserves natural asymptotes on \code{[0, 1]}) or
#'   \code{"anchored"} (normalizes evaluated shape to observed min/max).
#' @param levels numeric. Lower and upper level that the shape range \code{[0, 1]} is mapped to, by default the
#'   smallest and largest observed value. Use \code{levels = fit$levels} to redraw a curve fitted by `sm_optim()`.
#' @return numeric vector or function when `as_function=TRUE`. `sm_optim()` returns a list with the
#'   `fitted` curve, the shape parameters `params`, the lower and upper `levels`, and the input data
#'   and settings of the fit.
#' @export
#' @rdname sm_motif
#' @section Parameter Semantics by Motif Type:
#'
#' - **Uniform:** Position of the constant between the lowest (0) and highest (1) observed value
#' - **Gradational:** c(start_depth, end_depth); can be sorted
#' - **Exponential:** c(surface_value, decay_rate); order matters. A fit returns 1 for the surface value, because the levels take its place
#' - **Wetting Front:** c(inflection_start, inflection_end); can be sorted
#' - **Abrupt:** c(discontinuity_depth, transition_width); order matters
#' - **Peak:** c(depth_of_max, width, skewness); order matters
#' - **MiniMax:** c(depth_min, width_min, depth_max, width_max); order matters
#' @seealso \code{\link{sm_optim}}, \code{\link{sm_shape_uniform}}, \code{\link{sm_shape_gradational}}, \code{\link{sm_shape_exponential}}, \code{\link{sm_shape_sigmoid}}, \code{\link{sm_shape_abrupt}}, \code{\link{sm_shape_peak}}, \code{\link{sm_shape_minimax}}
#' @examples
#' clay_spline <- inverse.rle(structure(list(lengths = c(19, 8, 5, 3, 1, 2, 1,
#'                              1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 1, 3, 4, 17, 7,
#'                              37, 5, 2, 2, 1, 1, 1, 2, 2, 6, 6, 6, 3, 5, 38),
#'                            values = c(7, 6, 7, 8, 9, 10, 12, 13, 15, 17, 19,
#'                              23, 26, 28, 30, 32, 33, 35, 36, 37, 38, 39, 40,
#'                              41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 50,
#'                              49, 48, 47)), class = "rle"))
#'
#' plot(rep(c(0, 50), 100), 1:200, ylim = c(200, 0), type = "n")
#' points(clay_spline, 1:200, pch = "+")
#' lines(sm_motif(clay_spline, c(40, 60)), 1:200, col = "red", lty = 2)
#' fit <- sm_optim(clay_spline, c(40, 60))
#' fit$params
#' fit$levels
#' lines(fit$fitted, 1:200, col = "blue")
#' legend("bottomleft", c("Input", "Initial", "Optimized"),
#'        pch = c("+", NA, NA),
#'        lty = c(NA, 2, 1),
#'        col = c("BLACK","RED","BLUE"))
sm_motif <- function(observed, params,
                     FUN = sm_shape_sigmoid,
                     ..., depths = NULL, ylim = .DEFAULT_DEPTH_RANGE,
                     as_function = FALSE,
                     scale_method = c("proportional", "anchored"),
                     levels = range(observed)) {
  scale_method <- match.arg(scale_method)

  if (!is.null(depths) && length(depths) != length(observed)) {
    stop("depths and observed must have the same length. ",
         "Got lengths ", length(depths), " and ", length(observed), ".")
  }

  # Scale shape function output to data range:
  # "proportional" preserves natural asymptotes on [0, 1];
  # "anchored" normalizes evaluated shape output to observed min/max.
  shape_range <- if (scale_method == "proportional") c(0, 1) else NULL
  .fun <- \(eval_depths) {
    shape_output <- FUN(eval_depths, params, ...)
    .scaleprop(shape_output,
               xlim = as.numeric(levels),
               shape_range = shape_range)
  }
  if (as_function)
    return(.fun)
  .fun(if (is.null(depths)) seq(ylim[1], ylim[2]) else depths)
}

#' Create Parameterized Soil Objective Functions
#'
#' Creates objective functions with soil science-specific parameters for use with sm_optim().
#' These objectives extend the basic RMSE/SSE/MAE with domain knowledge.
#'
#' @param type character. Objective type: "weighted_rmse", "ordinal", "bounded", "huber", "quantile"
#' @param ... Additional parameters specific to the objective type
#' @return A function that takes (predicted, observed) vectors and returns the objective value
#' @export
#' @examples
#' # Weighted RMSE emphasizing clay accumulation zone
#' clay_objective <- sm_create_soil_objective("weighted_rmse", target_depth = 100, weight_factor = 2.0)
#' 
#' # Ordinal error for argillic horizon (prefer underestimation)
#' ordinal_obj <- sm_create_soil_objective("ordinal", underpredict_penalty = 1.5,
#'                                          overpredict_penalty = 1.0)
#' 
#' # Bounded error for pH (3-10 range)
#' ph_objective <- sm_create_soil_objective("bounded", obs_min = 3, obs_max = 10, penalty_factor = 100)
#' 
#' # Huber loss for robust fitting with outliers
#' robust_obj <- sm_create_soil_objective("huber", delta = 1.35)
#' 
#' # Quantile regression for conservative estimates
#' conservative_obj <- sm_create_soil_objective("quantile", quantile = 0.9)
sm_create_soil_objective <- function(type, ...) {
  args <- list(...)
  
  switch(type,
    "weighted_rmse" = {
      if (!"target_depth" %in% names(args)) stop("target_depth required for weighted_rmse")
      target_depth <- args$target_depth
      weight_factor <- if ("weight_factor" %in% names(args)) args$weight_factor else 1.0
      function(predicted, observed) {
        depths <- seq_along(observed)
        # Gaussian weighting centered on target_depth
        weights <- exp(-weight_factor * (depths - target_depth)^2)
        residuals <- observed - predicted
        sqrt(sum(weights * residuals^2) / sum(weights))
      }
    },
    "ordinal" = {
      underpredict_penalty <- if ("underpredict_penalty" %in% names(args)) args$underpredict_penalty else 1.0
      overpredict_penalty <- if ("overpredict_penalty" %in% names(args)) args$overpredict_penalty else 1.0
      function(predicted, observed) {
        residuals <- observed - predicted
        total_cost <- 0
        for (i in seq_along(residuals)) {
          if (residuals[i] > 0) {
            # Under-prediction: predicted < observed
            total_cost <- total_cost + underpredict_penalty * abs(residuals[i])
          } else {
            # Over-prediction: predicted > observed
            total_cost <- total_cost + overpredict_penalty * abs(residuals[i])
          }
        }
        total_cost / length(observed)
      }
    },
    "bounded" = {
      if (!"obs_min" %in% names(args)) stop("obs_min required for bounded")
      if (!"obs_max" %in% names(args)) stop("obs_max required for bounded")
      obs_min <- args$obs_min
      obs_max <- args$obs_max
      penalty_factor <- if ("penalty_factor" %in% names(args)) args$penalty_factor else 10.0
      function(predicted, observed) {
        residuals <- observed - predicted
        residual_sq <- residuals^2
        
        # Check if prediction is out of bounds
        out_of_bounds <- predicted < obs_min | predicted > obs_max
        
        # Apply penalty for out-of-bounds predictions
        total_cost <- ifelse(out_of_bounds, penalty_factor * residual_sq, residual_sq)
        
        sqrt(sum(total_cost) / length(observed))
      }
    },
    "huber" = {
      delta <- if ("delta" %in% names(args)) args$delta else 1.35
      function(predicted, observed) {
        residuals <- abs(observed - predicted)
        total_cost <- 0
        for (i in seq_along(residuals)) {
          if (residuals[i] <= delta) {
            # Quadratic loss for small residuals
            total_cost <- total_cost + 0.5 * residuals[i]^2
          } else {
            # Linear loss for large residuals
            total_cost <- total_cost + delta * residuals[i] - 0.5 * delta^2
          }
        }
        total_cost / length(observed)
      }
    },
    "quantile" = {
      if (!"quantile" %in% names(args)) stop("quantile required for quantile loss")
      quantile <- args$quantile
      if (quantile <= 0 || quantile >= 1) stop("quantile must be between 0 and 1")
      function(predicted, observed) {
        residuals <- observed - predicted
        total_cost <- 0
        for (i in seq_along(residuals)) {
          if (residuals[i] > 0) {
            # Under-prediction penalty
            total_cost <- total_cost + quantile * residuals[i]
          } else {
            # Over-prediction penalty
            total_cost <- total_cost + (1 - quantile) * abs(residuals[i])
          }
        }
        total_cost / length(observed)
      }
    },
    stop("Unknown objective type: ", type)
  )
}

#' Suggest Initial Parameters for Motif Fitting
#'
#' Provides reasonable starting points for optimization based on data characteristics.
#'
#' @param x numeric. Vector of soil property values.
#' @param motif_type character. Type of motif: "uniform", "gradational", "exponential", "wetting_front", "abrupt", "peak", "minimax".
#' @param depths numeric. Depths of the values.
#' @return numeric vector of initial parameters.
#' @keywords internal
.suggest_initial_params <- function(x, motif_type = "exponential", depths = seq_along(x)) {
  lo <- min(depths)
  width <- max(max(depths) - lo, 1)
  switch(motif_type,
    "uniform" = 0.5,
    "gradational" = ,
    "wetting_front" = lo + c(0.25, 0.75) * width,
    "exponential" = c(1, 3 / width),
    "abrupt" = c(depths[which.max(abs(diff(x)))], width / 20),
    "peak" = c(depths[which.max(x)], width / 6),
    "minimax" = c(depths[which.min(x)], width / 6, depths[which.max(x)], width / 6),
    stop("Unknown motif_type: ", motif_type)
  )
}

#' Recommend Optimization Algorithm
#'
#' Recommends the best optimization algorithm based on problem characteristics.
#'
#' Selection logic:
#' - 1 param: Nelder-Mead (simple, grid search fallback)
#' - 2-3 params, smooth objective: L-BFGS (fast gradient-based)
#' - 2-3 params, complex objective: Nelder-Mead (robust gradient-free)
#' - 4 params, smooth objective: L-BFGS (scales well with gradients)
#' - 4 params, complex objective: Particle Swarm (global population-based search)
#' - 5+ params: Particle Swarm (handles high-dimensional spaces)
#'
#' @param n_params integer. Number of parameters to optimize.
#' @param n_obs integer. Number of observations.
#' @param objective_type character. Type of objective function ("rmse", "sse", "mae", "weighted_rmse", "huber", "quantile", "ordinal", "bounded").
#' @return character. Recommended algorithm name ("nelder_mead", "lbfgs", "particle_swarm", "simulated_annealing", or "newton_cg").
#' @export
#' @examples
#' # Small problem, smooth - recommends L-BFGS
#' sm_recommend_optimizer(n_params = 2, n_obs = 100, objective_type = "rmse")
#'
#' # 4 params with smooth objective - recommends L-BFGS
#' sm_recommend_optimizer(n_params = 4, n_obs = 100, objective_type = "rmse")
#'
#' # 4 params with complex objective - recommends Particle Swarm
#' sm_recommend_optimizer(n_params = 4, n_obs = 100, objective_type = "huber")
#'
#' # Large problem (5+ params) - recommends Particle Swarm
#' sm_recommend_optimizer(n_params = 6, n_obs = 100, objective_type = "rmse")
sm_recommend_optimizer <- function(n_params, n_obs = NULL, objective_type = "rmse") {
  if (!sm_rust_backend_available()) {
    return("nelder_mead")  # Default fallback
  }
  
  tryCatch({
    n_obs_val <- if (is.null(n_obs)) 100 else n_obs
    recommend_optimizer_rust(as.integer(n_params), as.integer(n_obs_val), objective_type)
  }, error = function(e) {
    warning("Failed to get recommendation from Rust: ", e$message)
    "nelder_mead"
  })
}

# ============================================================================
# Rust Backend Integration (Phase 2)
# ============================================================================

# Store original R implementation for dispatch
sm_optim_r_impl <- function(observed, params, ...,
                           FUN = sm_shape_sigmoid,
                           OPTFUN = sm_optim_rmse,
                           depths = NULL,
                           scale_method = c("proportional", "anchored")) {
  scale_method <- match.arg(scale_method)

  depth_vector <- .fit_depths(observed, depths, NULL)

  if (!all(is.finite(observed), is.finite(depth_vector))) {
    stop("observed values and depths must be finite")
  }
  family <- .shape_family_name(FUN)
  anchored <- scale_method == "anchored"
  # "uniform" fits a level between the observed limits; "anchored" keeps those limits
  fixed_levels <- anchored || family == "uniform"
  # parameters that a built-in shape does not use keep their value
  used <- switch(family, uniform = 1, minimax = 4, sigmoid = , wetting_front = , gradational = ,
                 exponential = , abrupt = , peak = 2, length(params))
  evaluate <- function(p, levels = NULL) {
    p <- c(utils::head(p, used), utils::tail(params, -used))
    p <- .canonical_params(family, p, depth_vector)
    if (fixed_levels) {
      levels <- range(observed)
      fitted <- sm_motif(observed, p, FUN = FUN, ..., depths = depth_vector,
                         scale_method = scale_method)
    } else {
      shape <- pmin(pmax(FUN(depth_vector, p, ...), 0), 1)
      if (is.null(levels)) levels <- .fit_levels(observed, shape)
      fitted <- if (levels[1] == levels[2]) {
        rep(levels[1], length(observed))
      } else {
        levels[1] + (levels[2] - levels[1]) * shape
      }
    }
    list(params = p, levels = levels, fitted = fitted)
  }
  # a curve that is not finite is a poor candidate, not an error
  finite <- function(v) if (is.finite(v)) v else 1e100
  cost <- function(p) finite(OPTFUN(evaluate(p)$fitted, observed))

  if (family == "abrupt" && length(params) == 1) {
    # a hard step changes the fit only at the depths of the data
    costs <- vapply(depth_vector, cost, numeric(1))
    fit <- list(par = depth_vector[which.min(costs)], convergence = 0)
  } else if (length(params) == 1) {
    fit <- stats::optim(params, cost, method = "Brent", lower = 0, upper = 1)
  } else {
    others <- .candidate_starts(family, params, depth_vector)
    others <- .best_starts(others, vapply(others, cost, numeric(1)), family, depth_vector)
    fits <- lapply(others, function(p) {
      # small first steps for a narrow transition; optim() starts with steps of 0.1 from 0
      step <- if (family %in% c("sigmoid", "wetting_front", "gradational")) {
        2.5 * (p[2] - p[1])
      } else {
        max(abs(p))
      }
      fit <- stats::optim(0 * p, function(d) cost(p + step * d), method = "Nelder-Mead",
                          control = list(maxit = 2000))
      fit$par <- p + step * fit$par
      fit
    })
    fits <- c(list(stats::optim(params, cost, method = "Nelder-Mead", control = list(maxit = 2000))), fits)
    fit <- fits[[which.min(vapply(fits, `[[`, numeric(1), "value"))]]
  }
  best <- evaluate(fit$par)

  least_squares <- identical(OPTFUN, sm_optim_rmse) || identical(OPTFUN, sm_optim_ssq)
  if (!fixed_levels && !least_squares) {
    # the levels so far are the least-squares ones: move all parameters together
    n <- length(params)
    from_all <- function(all) evaluate(all[seq_len(n)], all[n + 1:2])
    all_cost <- function(all) {
      if (all[n + 2] < all[n + 1]) return(1e100)
      finite(OPTFUN(from_all(all)$fitted, observed))
    }
    fit <- stats::optim(c(best$params, best$levels), all_cost, method = "Nelder-Mead",
                        control = list(maxit = 5000))
    best <- from_all(fit$par)
  }

  flat <- .is_flat_fit(observed, best$fitted, family)
  converged <- fit$convergence == 0 && !flat && all(is.finite(best$fitted))
  structure(list(
    fitted = best$fitted,
    params = best$params,
    levels = stats::setNames(as.numeric(best$levels), c("lower", "upper")),
    n_fitted = if (anchored) length(params) else .n_fitted(family, length(params)),
    observed = observed,
    depths = depth_vector,
    shape_family = family,
    objective = if (identical(OPTFUN, sm_optim_ssq)) "sse" else if (identical(OPTFUN, sm_optim_rmse)) "rmse" else "custom",
    algorithm = "nelder_mead",
    converged = converged,
    message = .fit_message(converged, flat)
  ), class = "soilmotif_optimization")
}

.fit_message <- function(converged, flat) {
  if (flat) {
    "The fitted curve is flat"
  } else if (converged) {
    "Optimization completed successfully"
  } else {
    "Optimization may not have converged"
  }
}

#' @export
#' @rdname sm_motif
#' @param use_rust logical. If TRUE, attempt to use high-performance Rust backend (if available). Defaults to FALSE.
#' @param compare logical. If TRUE, run both R and Rust implementations and return comparison results. Defaults to FALSE.
#' @param uncertainty_method character. Standard errors of the parameters: "none" (default), "hessian" or "fisher" (least squares covariance of parameters and levels, from second derivatives or from the Jacobian) or "jackknife" (leave one out). Needs `use_rust = TRUE`. The errors of the levels are in `level_errors`. A parameter at a limit of the search, such as a ramp that starts at the first depth, gets `NaN`. All three assume independent residuals; for autocorrelated residuals use [sm_optim_bootstrap()] with `method = "sieve"` or `"block"`.
#' @param algorithm character. Accepted for compatibility: "auto" (default), "nelder_mead", "lbfgs", "particle_swarm", "simulated_annealing" or "newton_cg". The Rust backend uses Nelder-Mead from several starts, and a line search if there is one parameter to find.
#' @details
#' `sm_optim()` fits `lower + (upper - lower) * shape(depth)`. It searches the shape parameters
#' and, for each candidate, solves for the lower and upper level by least squares, so the levels
#' can lie inside or outside the observed range. They lie far outside if the transition runs beyond the
#' profile, and are then poorly known. `upper` is never below `lower`: if the data
#' run against the direction set by `ascending`, the fitted curve is flat, with a warning, and
#' `converged` is `FALSE`. Two cases keep the observed limits as levels: `sm_shape_uniform()`,
#' whose one parameter is the level, and `scale_method = "anchored"`.
#'
#' The search uses Nelder-Mead from `params` and from the best of a set of starts over the whole
#' profile (for a single parameter: Brent's method on 0 to 1, or all depths for
#' `sm_shape_abrupt()`). The width of `sm_shape_abrupt()` is not fitted below 0.1. A custom `FUN` is searched from `params` only.
#' For sigmoid, wetting front and gradational shapes the two depths are returned in increasing
#' order, and only `ascending` sets the direction.
#'
#' With `use_rust = TRUE` the built-in shapes are fitted by the Rust backend with
#' `sm_optim_rmse` or `sm_optim_ssq` as the objective. A custom `FUN` or `OPTFUN`, or
#' shape arguments other than `ascending`, are fitted in R with a warning.
#' @importFrom stats optim quantile sd
#' @seealso \code{\link{sm_motif}}, \code{\link{sm_shape_uniform}}, \code{\link{sm_shape_gradational}}, \code{\link{sm_shape_exponential}}, \code{\link{sm_shape_sigmoid}}, \code{\link{sm_shape_abrupt}}, \code{\link{sm_shape_peak}}, \code{\link{sm_shape_minimax}}
sm_optim <- function(observed, params, ..., FUN = sm_shape_sigmoid,
                     OPTFUN = sm_optim_rmse, use_rust = FALSE,
                     compare = FALSE, algorithm = "auto", depths = NULL,
                     uncertainty_method = "none",
                     scale_method = c("proportional", "anchored"),
                     ylim = NULL) {
  scale_method <- match.arg(scale_method)
  algorithm <- match.arg(algorithm, c("auto", "nelder_mead", "lbfgs", "l-bfgs",
                                      "particle_swarm", "pso", "simulated_annealing",
                                      "sa", "newton_cg"))
  valid_uncertainty_methods <- c("none", "hessian", "fisher", "jackknife")
  if (!(uncertainty_method %in% valid_uncertainty_methods)) {
    stop("Invalid uncertainty_method: '", uncertainty_method, "'. Must be one of: ",
         paste(valid_uncertainty_methods, collapse = ", "),
         ". For bootstrap intervals use sm_optim_bootstrap().")
  }
  if (uncertainty_method != "none" && !use_rust) {
    warning("uncertainty_method needs use_rust = TRUE; no standard errors computed")
  }

  depth_vector <- .fit_depths(observed, depths, ylim)

  # If comparison mode requested, run both R and Rust and return comparison
  if (compare) {
    if (scale_method == "anchored") {
      stop("scale_method = 'anchored' is not supported with compare = TRUE")
    }
    return(sm_compare_r_vs_rust(observed, params, FUN = FUN, OPTFUN = OPTFUN, depths = depth_vector, ...))
  }

  # If Rust requested, dispatch to Rust backend (with R fallback)
  if (use_rust) {
    if (scale_method == "anchored") {
      stop("scale_method = 'anchored' is not supported with use_rust = TRUE")
    }
    fit <- tryCatch(
      .sm_optim_rust(observed, params, ..., FUN = FUN, OPTFUN = OPTFUN,
                     depths = depth_vector, algorithm = algorithm,
                     uncertainty_method = uncertainty_method),
      error = function(e) {
        warning("Rust optimization failed: ", conditionMessage(e), "; falling back to R",
                call. = FALSE)
        NULL
      }
    )
    if (!is.null(fit)) return(fit)
  }

  # Use R implementation (default path)
  sm_optim_r_impl(observed, params, ..., FUN = FUN, OPTFUN = OPTFUN, depths = depth_vector, scale_method = scale_method)
}

# Fit with the Rust backend; an error means the R implementation should run
.sm_optim_rust <- function(observed, params, ..., FUN, OPTFUN, depths, algorithm,
                           uncertainty_method) {
  family <- .shape_family_name(FUN)
  if (family == "custom") stop("FUN is not a built-in shape function")
  objective <- if (identical(OPTFUN, sm_optim_rmse)) {
    "rmse"
  } else if (identical(OPTFUN, sm_optim_ssq)) {
    "sse"
  } else {
    stop("OPTFUN is not sm_optim_rmse or sm_optim_ssq")
  }
  shape_args <- list(...)
  if (length(shape_args) > 0 && !identical(names(shape_args), "ascending")) {
    stop("only the shape argument 'ascending' is supported")
  }

  res <- optimize_with_uncertainty_rust(
    as.numeric(observed), as.numeric(depths), as.numeric(params),
    if (family == "sigmoid") "wetting_front" else family,
    !identical(shape_args$ascending, FALSE), objective, uncertainty_method
  )
  if (uncertainty_method != "none" && length(res$std_errors) == 0) {
    warning("Standard errors could not be computed for this fit", call. = FALSE)
  }

  fitted <- sm_motif(observed, res$params, FUN = FUN, depths = depths, levels = res$levels, ...)
  if (!all(is.finite(fitted))) {
    stop("the fitted parameters give no finite curve")
  }
  flat <- .is_flat_fit(observed, fitted, family)
  has_errors <- length(res$std_errors) > 0

  structure(list(
    fitted = fitted,
    params = res$params,
    levels = stats::setNames(res$levels, c("lower", "upper")),
    n_fitted = .n_fitted(family, length(params)),
    observed = observed,
    depths = depths,
    shape_family = family,
    objective = objective,
    algorithm = algorithm,
    converged = res$converged,
    message = .fit_message(res$converged, flat),
    std_errors = if (has_errors) res$std_errors,
    level_errors = if (has_errors) stats::setNames(res$level_errors, c("lower", "upper")),
    cov_matrix = if (has_errors) res$cov_matrix,
    correlations = if (has_errors) res$correlations,
    uncertainty_method = uncertainty_method
  ), class = "soilmotif_optimization")
}
