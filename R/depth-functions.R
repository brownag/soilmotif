.depth_param_names <- list(
  constant = "value",
  linear = c("surface", "slope"),
  decay = c("baseline", "amplitude", "length"),
  bell = c("baseline", "amplitude", "center", "width")
)

#' Physical depth functions: values, interval means and integrals
#'
#' Evaluate a physical depth function at depths or over depth intervals.
#' `sm_depth_value()` gives the value at each depth, `sm_depth_mean()` the
#' mean over each interval `[top, bottom]`, and `sm_depth_integral()` the
#' integral over each interval. Each row is one curve or one profile
#' interval; rows are evaluated independently.
#'
#' Families and parameters (depths `z` in cm):
#'
#' - `"constant"`: parameter `value`; value `value`.
#' - `"linear"`: parameters `surface`, `slope`; value `surface + slope * z`.
#' - `"decay"`: parameters `baseline`, `amplitude`, `length`; value
#'   `baseline + amplitude * exp(-z / length)`.
#' - `"bell"`: parameters `baseline`, `amplitude`, `center`, `width`; value
#'   `baseline + amplitude * exp(-(z - center)^2 / (2 * width^2))`.
#'
#' Units: `value`, `surface`, `baseline` and `amplitude` are in the units of
#' the property; `slope` is per cm; `length`, `center` and `width` are in cm.
#' Interval means are in property units and integrals are in property units
#' times cm.
#'
#' `params` is a named list, a data frame (one row per curve, one column per
#' parameter) or a named numeric vector. Names are matched exactly, in any
#' order. Each parameter has length 1 or the number of rows.
#'
#' Row rules: a row with a missing input (`NA` or `NaN`) gives `NA`. Otherwise
#' a row gives `NA` when any limit or parameter is infinite, `top > bottom`,
#' or `length` or `width` is zero or negative. Those invalid rows are counted
#' in one warning per call. A zero-thickness interval (`top == bottom`) gives
#' an `NA` mean and an integral of 0, with no warning. A valid row is the
#' core result and does not depend on the other rows. A valid row whose result
#' overflows gives `Inf` or `NA` without a warning.
#'
#' Unlike `sm_shape_*()`, which return dimensionless 0 to 1 shapes from
#' positional parameters for one profile's depths, these functions take named
#' physical parameters, return values in property units, and add interval
#' means and integrals. The functions do not check profile limits; callers
#' enforce them (for example, that depths lie within the profile).
#'
#' @param family Character scalar: `"constant"`, `"linear"`, `"decay"` or
#'   `"bell"`. No partial matching.
#' @param depth Numeric depths (cm), length 1 or the number of rows.
#' @param top,bottom Numeric interval limits (cm), length 1 or the number of
#'   rows.
#' @param params Named list, data frame or named numeric vector of family
#'   parameters.
#' @return A plain double vector with one result per row and no names or
#'   attributes. Missing and invalid rows are `NA_real_`.
#' @seealso \code{\link{sm_shape_sigmoid}}
#' @examples
#' # One curve: a linear decline from 10 at the surface to 4 at 60 cm
#' sm_depth_value("linear", c(0, 30, 60), list(surface = 10, slope = -0.1))
#' sm_depth_integral("decay", 0, 30, list(baseline = 2, amplitude = 3, length = 20))
#'
#' # Several profiles: one row per profile, parameters as columns
#' profiles <- data.frame(surface = c(10, 20), slope = c(-0.1, 0))
#' sm_depth_mean("linear", top = c(0, 0), bottom = c(30, 30), params = profiles)
#' @export
sm_depth_value <- function(family, depth, params) {
  .depth_function_eval("value", family, depth, NULL, params)
}

#' @rdname sm_depth_value
#' @export
sm_depth_mean <- function(family, top, bottom, params) {
  .depth_function_eval("mean", family, top, bottom, params)
}

#' @rdname sm_depth_value
#' @export
sm_depth_integral <- function(family, top, bottom, params) {
  .depth_function_eval("integral", family, top, bottom, params)
}

# Internal: the one path for all three functions. R checks family, argument
# types and parameter names; the Rust binding checks lengths and rows.
.depth_function_eval <- function(quantity, family, first, second, params) {
  first_arg <- if (quantity == "value") "depth" else "top"
  if (!(is.character(family) && length(family) == 1L && !is.na(family) &&
        family %in% names(.depth_param_names))) {
    stop("family must be one of \"constant\", \"linear\", \"decay\" or \"bell\"",
         call. = FALSE)
  }
  first <- .depth_check_numeric(first, first_arg)
  if (quantity == "value") {
    second <- NULL
  } else {
    second <- .depth_check_numeric(second, "bottom")
  }
  params <- .depth_check_params(family, params)
  res <- depth_function_rust(quantity, family, first, second, params)
  if (res$invalid > 0L) {
    warning(sprintf(
      "%d of %d rows are invalid (non-finite input or parameter, top > bottom, or length/width <= 0) and are returned as NA",
      res$invalid, length(res$values)
    ), call. = FALSE)
  }
  values <- res$values
  values[is.nan(values)] <- NA_real_
  values
}

# Numeric vector (all-NA logical allowed) as a plain double vector.
.depth_check_numeric <- function(x, arg) {
  ok <- is.numeric(x) || (is.logical(x) && all(is.na(x)))
  if (!ok) {
    stop(arg, " must be a numeric vector", call. = FALSE)
  }
  as.double(x)
}

# Named list of one numeric vector per family parameter, in core order.
.depth_check_params <- function(family, params) {
  expected <- .depth_param_names[[family]]
  if (!is.null(params) && is.atomic(params)) {
    params <- as.list(params)
  }
  if (is.data.frame(params)) {
    params <- as.list(params)
  }
  if (!is.list(params)) {
    stop("params must be a named list, data frame or numeric vector", call. = FALSE)
  }
  nm <- names(params)
  if (is.null(nm) || anyNA(nm) || any(!nzchar(nm))) {
    stop("every element of params must be named", call. = FALSE)
  }
  if (anyDuplicated(nm)) {
    stop("duplicated parameter names: ",
         paste(unique(nm[duplicated(nm)]), collapse = ", "), call. = FALSE)
  }
  missing_names <- setdiff(expected, nm)
  unknown_names <- setdiff(nm, expected)
  if (length(missing_names) || length(unknown_names)) {
    msg <- sprintf("params for family \"%s\" must be named %s",
                   family, paste(expected, collapse = ", "))
    if (length(missing_names)) {
      msg <- paste0(msg, "; missing: ", paste(missing_names, collapse = ", "))
    }
    if (length(unknown_names)) {
      msg <- paste0(msg, "; unknown: ", paste(unknown_names, collapse = ", "))
    }
    stop(msg, call. = FALSE)
  }
  params <- params[expected]
  out <- lapply(expected, function(p) {
    .depth_check_numeric(params[[p]], sprintf(
      "parameter \"%s\" of family \"%s\"", p, family))
  })
  names(out) <- NULL
  out
}
