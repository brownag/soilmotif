#' @importFrom utils read.csv
#' @title Data Preprocessing for Soil Profiles
#' @description Convert horizon or sensor data to continuous depth profiles suitable for motif fitting.
#'
#' @details
#' This function provides three interpolation methods for converting discrete horizon data
#' to continuous depth profiles:
#' 
#' - **step**: Piecewise constant interpolation where each horizon value is held constant
#'   across its depth range. Fast and preserves original horizon boundaries.
#' - **linear**: Linear interpolation between horizon midpoints. Smooth transitions but
#'   may overshoot extreme values.
#' - **spline**: Mass-preserving spline of [sm_mpspline()], extended with its last value.
#'
#' The step method returns `NA` where no horizon has a value; the deepest horizon
#' extends to the end of `depth_range`. A horizon without a bottom depth ends at the
#' next horizon, or at the end of `depth_range` if it is the deepest.
#' 
#' Input can be data.frames, SoilProfileCollection objects (requires aqp), or CSV file paths.
#' Output is a nested list structure: properties -> profile IDs -> numeric vectors.
#'
#' @param data data.frame, SoilProfileCollection, or character path to CSV file
#' @param property character. Name(s) of property column(s) to extract. If NULL, uses all numeric columns except 'top'/'bottom'
#' @param method character. Interpolation method: "step", "spline", or "linear"
#' @param depth_range numeric. c(min, max) depth range in cm
#' @param resolution numeric. Depth interval for output vectors
#' @param ... For `method = "spline"`: `lambda`, `vlow` and `vhigh` of [sm_mpspline()]. By default the spline is limited only
#'   to stay at or above 0 when no value is negative
#'
#' @return Named list of lists: outer names = properties, inner names = profile IDs, values = numeric vectors
#' @export
#' @seealso \code{\link{sm_optim}}, \code{\link{sm_motif}}, \code{\link{sm_spline}}
#' @examples
#' # Example with data.frame
#' data <- data.frame(
#'   id = c("P1", "P1", "P1"),
#'   top = c(0, 20, 50),
#'   bottom = c(20, 50, 100),
#'   clay = c(10, 30, 25)
#' )
#' result <- sm_prepare(data, property = "clay", method = "step")
#' depths <- seq(1, 200, by = 1)
#' plot(result$clay$P1, depths, ylim = c(200, 1), type = "l")
sm_prepare <- function(data,
                       property = NULL,
                       method = "step",
                       depth_range = c(1, 200),
                       resolution = 1,
                       ...) {

  # Validate inputs
  if (!(method %in% c("step", "spline", "linear"))) {
    stop("method must be one of 'step', 'spline', or 'linear'")
  }

  if (length(depth_range) != 2 || depth_range[1] >= depth_range[2]) {
    stop("depth_range must be c(min, max) with min < max")
  }

  if (resolution <= 0) {
    stop("resolution must be positive")
  }

  # Handle CSV input
  if (is.character(data)) {
    if (!file.exists(data)) {
      stop("File not found: ", data)
    }
    data <- read.csv(data, stringsAsFactors = FALSE)
  }

  if (inherits(data, "SoilProfileCollection")) {
    data <- .spc_to_df(data)
  } else if (!is.data.frame(data)) {
    stop("data must be data.frame, SoilProfileCollection, or path to CSV file")
  }

  missing_cols <- setdiff(c("id", "top", "bottom"), names(data))
  if (length(missing_cols) > 0) {
    stop("Missing required columns: ", paste(missing_cols, collapse = ", "))
  }
  if (is.null(property)) {
    property <- setdiff(names(data)[vapply(data, is.numeric, logical(1))],
                        c("id", "top", "bottom"))
    if (length(property) == 0) {
      stop("No numeric property columns found")
    }
  }
  missing_props <- setdiff(property, names(data))
  if (length(missing_props) > 0) {
    stop("Property columns not found: ", paste(missing_props, collapse = ", "))
  }

  fill <- switch(method, step = .fill_step, linear = .fill_linear, spline = .fill_spline)
  depths <- seq(depth_range[1], depth_range[2], by = resolution)
  ids <- unique(data$id)
  data <- data[order(data$top), ]

  result <- lapply(property, function(prop) {
    prof_list <- lapply(ids, function(id) {
      h <- data[data$id == id, ]
      if (all(is.na(h[[prop]]))) {
        warning("No valid data for profile ", id, " and property ", prop)
        return(rep(NA_real_, length(depths)))
      }
      open <- is.na(h$bottom)
      deepest <- max(depth_range[2], h$top[nrow(h)] + resolution)
      h$bottom[open] <- c(h$top[-1], deepest)[open]
      fill(h$top, h$bottom, h[[prop]], depths, id, ...)
    })
    stats::setNames(prof_list, as.character(ids))
  })
  stats::setNames(result, property)
}

# Helper to convert SoilProfileCollection to standardized data.frame
.spc_to_df <- function(spc) {
  if (!requireNamespace("aqp", quietly = TRUE)) {
    stop("aqp package required for SoilProfileCollection input")
  }

  # Get horizon data
  df <- aqp::horizons(spc)
  
  # Standardize column names
  id_col <- aqp::idname(spc)
  depth_cols <- aqp::horizonDepths(spc)
  
  # rename, so that the original depth columns are not taken for properties
  names(df)[match(c(id_col, depth_cols), names(df))] <- c("id", "top", "bottom")
  df[setdiff(names(df), aqp::hzidname(spc))]
}

# Each horizon covers (top, bottom], and the first one also its top. The deepest
# horizon extends down. Depths without a value (gaps, missing horizons) are NA.
.fill_step <- function(top, bottom, value, depths, id, ...) {
  out <- rep(NA_real_, length(depths))
  for (i in seq_along(top)) {
    out[depths > top[i] & depths <= bottom[i]] <- value[i]
  }
  out[depths == top[1]] <- value[1]
  out[depths > max(bottom)] <- value[which.max(bottom)]
  out
}

.fill_linear <- function(top, bottom, value, depths, id, ...) {
  ok <- !is.na(value)
  mid <- ((top + bottom) / 2)[ok]
  if (length(mid) == 1) {
    return(rep(as.numeric(value[ok]), length(depths)))
  }
  stats::approx(mid, value[ok], xout = depths, rule = 2)$y
}

# The core takes finite single precision limits, so 1e38 stands for no limit
.fill_spline <- function(top, bottom, value, depths, id, ...,
                         vlow = if (any(value < 0, na.rm = TRUE)) -1e38 else 0,
                         vhigh = 1e38) {
  ok <- !is.na(value)
  tryCatch({
    h <- data.frame(id = "1", top = top[ok], bottom = bottom[ok], value = value[ok])
    s <- sm_mpspline(h, "value", d = c(0, ceiling(max(h$bottom))),
                     vlow = vlow, vhigh = vhigh, ...)$est_1cm
    stats::approx(s$UD, s$SPLINED_VALUE, xout = depths, rule = 2)$y
  }, error = function(e) {
    warning("Spline fitting failed for profile ", id, ": ", conditionMessage(e),
            "; using linear", call. = FALSE)
    .fill_linear(top, bottom, value, depths, id)
  })
}
