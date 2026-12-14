#' Equal-area quadratic spline fit on CSR-layout horizons
#'
#' Low-level interface to the Rust spline fitter. Horizons of all profiles are
#' stored in flat vectors; `group_offsets` (0-based, length n_profiles + 1)
#' marks where each profile starts.
#'
#' @param top,bottom,value Numeric vectors, one element per horizon (cm).
#' @param group_offsets Integer-valued vector, `c(0, cumulative horizon counts)`.
#' @param lambda Smoothing parameter: one value, or one per profile.
#' @param fidelity `"unweighted"` or `"mass_weighted"` (needs `bd` and `rf`).
#' @param bd,rf Optional numeric vectors per horizon: bulk density (g/cm3)
#'   and rock fragment fraction (0-1).
#' @param depths Depths (cm) at which to evaluate the spline; defaults to the
#'   1 cm midpoints `0.5, 1.5, ...` down to `max(bottom)`.
#' @param breaks Interval boundaries (cm) for interval means.
#' @param vlow,vhigh Clamp limits applied to evaluated values.
#' @return A list with `fit` (coefficients, bounds, `seg_offsets`),
#'   `estimates` (profiles x depths matrix) and `interval` (profiles x
#'   intervals matrix); `NaN` outside a profile's extent.
#' @examples
#' r <- sm_mpspline_csr(
#'   top = c(0, 20, 0, 30), bottom = c(20, 60, 30, 80),
#'   value = c(10, 5, 8, 2), group_offsets = c(0, 2, 4)
#' )
#' dim(r$estimates)
#' @export
sm_mpspline_csr <- function(top, bottom, value, group_offsets, lambda = 0.1,
                            fidelity = c("unweighted", "mass_weighted"),
                            bd = NULL, rf = NULL,
                            depths = seq(0.5, by = 1, length.out = ceiling(max(bottom))),
                            breaks = c(0, 5, 15, 30, 60, 100, 200),
                            vlow = 0, vhigh = 1000) {
  fidelity <- match.arg(fidelity)
  n <- length(top)
  for (nm in c("top", "bottom", "value")) {
    v <- get(nm)
    if (!is.numeric(v) || anyNA(v) || any(!is.finite(v))) {
      stop(nm, " must be a finite numeric vector", call. = FALSE)
    }
  }
  if (length(bottom) != n || length(value) != n) {
    stop("top, bottom and value must have equal length", call. = FALSE)
  }
  go <- group_offsets
  if (!is.numeric(go) || length(go) < 2 || anyNA(go) || any(go != round(go)) ||
      go[1] != 0 || is.unsorted(go) || go[length(go)] != n) {
    stop("group_offsets must be whole numbers, start at 0, be nondecreasing ",
         "and end at length(top)", call. = FALSE)
  }
  np <- length(go) - 1L
  if (!is.numeric(lambda) || !length(lambda) %in% c(1L, np) || anyNA(lambda)) {
    stop("lambda must be numeric with length 1 or one per profile", call. = FALSE)
  }
  if (fidelity == "mass_weighted" && (is.null(bd) || is.null(rf))) {
    stop("mass_weighted fidelity needs bd and rf", call. = FALSE)
  }
  for (nm in c("bd", "rf")) {
    v <- get(nm)
    if (!is.null(v) && (!is.numeric(v) || length(v) != n || any(!is.finite(v)))) {
      stop(nm, " must be NULL or a finite numeric vector of length(top)", call. = FALSE)
    }
  }
  fit <- mpspline_fit_csr_rust(as.double(top), as.double(bottom), as.double(value),
                               as.double(go), as.double(lambda), fidelity,
                               if (is.null(bd)) NULL else as.double(bd),
                               if (is.null(rf)) NULL else as.double(rf))
  ev <- mpspline_eval_csr_rust(fit$c0, fit$c1, fit$c2, fit$bounds,
                               fit$seg_offsets, as.double(depths),
                               as.double(breaks), vlow, vhigh)
  list(
    fit = fit,
    estimates = matrix(ev$estimates, nrow = np, byrow = TRUE),
    interval = matrix(ev$interval, nrow = np, byrow = TRUE),
    depths = depths, breaks = breaks,
    input = list(top = top, bottom = bottom, value = value, group_offsets = go,
                 lambda = lambda, fidelity = fidelity, bd = bd, rf = rf)
  )
}

#' Mass-preserving equal-area spline of soil profiles
#'
#' Fits an equal-area quadratic spline to each profile with the Rust core and
#' returns \pkg{mpspline2}-style tables. Horizons with a missing value are dropped
#' before fitting (with a message), as \pkg{mpspline2} does.
#'
#' @param x A data.frame with columns `id`, `top`, `bottom` and `var`, or an
#'   `aqp::SoilProfileCollection`.
#' @param var Name of the column to spline.
#' @param d Depth interval boundaries (cm) for `est_dcm`.
#' @param lambda,vlow,vhigh,fidelity See [sm_mpspline_csr()].
#' @param bd,rf Column names (or numeric vectors per horizon) of bulk density
#'   and rock fragment fraction; needed for `"mass_weighted"` and [sm_stock()].
#' @return A list of class `sm_mpspline` with `est_icm` (fitted mean per
#'   horizon), `est_1cm` (1 cm values, `UD = k`, `LD = k + 1`, the spline
#'   value at depth `k`, rows with `UD < max(d)` as \pkg{mpspline2}), `est_dcm`
#'   (mean of `est_1cm` with `UD` in each interval of `d`) and `fit`.
#' @examples
#' x <- data.frame(
#'   id = c("a", "a", "a", "b", "b"),
#'   top = c(0, 15, 40, 0, 30), bottom = c(15, 40, 90, 30, 80),
#'   clay = c(12, 20, 35, 10, 25)
#' )
#' r <- sm_mpspline(x, "clay")
#' head(r$est_1cm)
#' r$est_dcm
#' @export
sm_mpspline <- function(x, var, d = c(0, 5, 15, 30, 60, 100, 200),
                        lambda = 0.1, vlow = 0, vhigh = 1000,
                        fidelity = c("unweighted", "mass_weighted"),
                        bd = NULL, rf = NULL) {
  fidelity <- match.arg(fidelity)
  if (inherits(x, "SoilProfileCollection")) {
    if (!requireNamespace("aqp", quietly = TRUE)) {
      stop("package 'aqp' is needed for SoilProfileCollection input", call. = FALSE)
    }
    h <- as.data.frame(aqp::horizons(x))
    dn <- aqp::horizonDepths(x)
    names(h)[match(c(aqp::idname(x), dn), names(h))] <- c("id", "top", "bottom")
  } else {
    h <- as.data.frame(x)
  }
  need <- c("id", "top", "bottom", var)
  if (!is.character(var) || length(var) != 1L || !all(need %in% names(h))) {
    stop("x needs columns id, top, bottom and `var`", call. = FALSE)
  }
  pick <- function(a) {
    if (is.null(a)) return(NULL)
    if (is.character(a) && length(a) == 1L) {
      if (!a %in% names(h)) stop("column '", a, "' not found", call. = FALSE)
      h[[a]]
    } else a
  }
  h$.value <- h[[var]]
  h$.bd <- pick(bd)
  h$.rf <- pick(rf)
  h$id <- as.character(h$id)
  na <- is.na(h$.value)
  if (any(na)) {
    message("Dropped ", sum(na), " horizon(s) with missing '", var, "' from: ",
            paste(unique(h$id[na]), collapse = ", "), ".")
    h <- h[!na, , drop = FALSE]
  }
  ids <- unique(h$id)
  h <- h[order(match(h$id, ids), h$top), , drop = FALSE]
  go <- c(0, cumsum(as.integer(table(factor(h$id, levels = ids)))))
  r <- sm_mpspline_csr(h$top, h$bottom, h$.value, go, lambda = lambda,
                       fidelity = fidelity, bd = h$.bd, rf = h$.rf,
                       depths = seq(0, ceiling(max(h$bottom)) - 1),
                       breaks = d, vlow = vlow, vhigh = vhigh)
  np <- length(ids)
  nd <- length(r$depths)
  # 1 cm table as mpspline2: value at depth UD, rows UD < max(d), NaN dropped
  k <- rep(r$depths, times = np)
  e <- as.vector(t(r$estimates))
  maxb <- tapply(h$bottom, factor(h$id, levels = ids), max)
  keep <- is.finite(e) & k < max(d) & k < rep(as.numeric(maxb), each = nd)
  est_1cm <- data.frame(id = rep(ids, each = nd)[keep], UD = as.integer(k[keep]),
                        LD = as.integer(k[keep]) + 1L, SPLINED_VALUE = e[keep],
                        stringsAsFactors = FALSE)
  # per-horizon fitted means from the 1 cm estimates
  icm <- lapply(seq_len(np), function(i) {
    j <- (go[i] + 1):go[i + 1]
    m <- vapply(j, function(q) {
      s <- r$depths >= h$top[q] & r$depths < h$bottom[q]
      mean(r$estimates[i, s])
    }, numeric(1))
    data.frame(id = ids[i], UD = h$top[j], LD = h$bottom[j], SPLINED_VALUE = m,
               stringsAsFactors = FALSE)
  })
  est_icm <- do.call(rbind, icm)
  nb <- length(d) - 1L
  dcm <- as.vector(t(vapply(ids, function(i) {
    v <- est_1cm[est_1cm$id == i, ]
    vapply(seq_len(nb), function(q) {
      m <- v$UD >= d[q] & v$UD < d[q + 1]
      if (any(m)) mean(v$SPLINED_VALUE[m]) else NA_real_
    }, numeric(1))
  }, numeric(nb))))
  est_dcm <- data.frame(id = rep(ids, each = nb), UD = rep(d[-length(d)], np),
                        LD = rep(d[-1], np), SPLINED_VALUE = dcm,
                        stringsAsFactors = FALSE)
  structure(list(est_icm = est_icm, est_1cm = est_1cm, est_dcm = est_dcm,
                 fit = c(r, list(ids = ids))),
            class = "sm_mpspline")
}

#' Carbon stock from fitted profiles
#'
#' Integrates a mass-weighted spline of each profile over `[z_top, z_bottom]`
#' (cm). Profiles must have contiguous horizons starting at depth 0.
#'
#' @param fit Result of [sm_mpspline()].
#' @param z_top,z_bottom Integration depths (cm).
#' @param bd,rf Numeric vectors per fitted horizon; default to those used in
#'   the fit. Required when the fit did not use them.
#' @return A data.frame with `id` and `stock` (Mg C/ha).
#' @examples
#' x <- data.frame(id = "a", top = c(0, 20, 50), bottom = c(20, 50, 100),
#'                 oc = c(20, 10, 4), bd = c(1.2, 1.3, 1.4), rf = c(0, 0.1, 0.2))
#' fit <- sm_mpspline(x, "oc", bd = "bd", rf = "rf")
#' sm_stock(fit, 0, 30)
#' @export
sm_stock <- function(fit, z_top, z_bottom, bd = NULL, rf = NULL) {
  if (!inherits(fit, "sm_mpspline")) stop("fit must come from sm_mpspline()", call. = FALSE)
  inp <- fit$fit$input
  bd <- if (is.null(bd)) inp$bd else bd
  rf <- if (is.null(rf)) inp$rf else rf
  if (is.null(bd) || is.null(rf)) stop("stock needs bd and rf", call. = FALSE)
  if (length(bd) != length(inp$top) || length(rf) != length(inp$top)) {
    stop("bd and rf must have one value per fitted horizon", call. = FALSE)
  }
  res <- stock_csr_rust(as.double(inp$top), as.double(inp$bottom),
                        as.double(inp$value), as.double(inp$group_offsets),
                        as.double(bd), as.double(rf), as.double(inp$lambda),
                        z_top, z_bottom)
  data.frame(id = fit$fit$ids, stock = res$stock, stringsAsFactors = FALSE)
}
