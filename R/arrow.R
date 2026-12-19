#' Fit grouped horizon splines from an Arrow stream
#'
#' Fits unweighted equal-area splines with the same smoothing parameter for
#' all profiles. Install soilmotif with `SAVVY_FEATURES=arrow` and Rust 1.89 or
#' later to enable this function. The optional nanoarrow package is required.
#'
#' @param x A nanoarrow array stream or an object supported by
#'   [nanoarrow::as_nanoarrow_array_stream()]. The stream must have `id`
#'   (Arrow int32, int64, or UTF-8) and `top`, `bottom`, and `value`
#'   (Arrow double) columns. Sort rows by ascending `id` and then by `top`
#'   across the entire stream. A profile can span several batches.
#' @param lambda A single numeric smoothing parameter.
#' @return A nanoarrow array stream with one row per fitted spline segment.
#'   The columns are `id` (same type as the input), `seg_top`, `seg_bottom`,
#'   `c0`, `c1`, and `c2` (double). The caller can consume it with
#'   [nanoarrow::convert_array_stream()] or release it explicitly with
#'   [nanoarrow::nanoarrow_pointer_release()].
#' @details If `x` is already a nanoarrow stream, the native fit consumes it.
#'   The stream cannot be reused once the native fit takes ownership, even if
#'   fitting subsequently fails.
#' @seealso [sm_mpspline_csr()]
#' @export
sm_mpspline_arrow <- function(x, lambda = 0.1) {
  if (!requireNamespace("nanoarrow", quietly = TRUE)) {
    stop("sm_mpspline_arrow() requires the nanoarrow package.", call. = FALSE)
  }
  if (!is.numeric(lambda) || length(lambda) != 1L || !is.finite(lambda)) {
    stop("lambda must be one finite number.", call. = FALSE)
  }

  input <- nanoarrow::as_nanoarrow_array_stream(x)
  output <- nanoarrow::nanoarrow_allocate_array_stream()
  mpspline_fit_arrow_stream(input, output, as.double(lambda))
  output
}

#' @name mpspline_fit_arrow_stream
#' @param input A nanoarrow horizon stream with the columns and sort order
#'   described in [sm_mpspline_arrow()]. Once the native fit takes ownership
#'   of the stream, it cannot be reused, even if fitting fails.
#' @param output A distinct, empty nanoarrow stream allocated by the caller.
#'   It receives the fitted segments only on success. The caller is responsible
#'   for consuming or releasing the resulting stream.
#' @param lambda A single numeric smoothing parameter shared by all profiles.
NULL
