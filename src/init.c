
// clang-format sorts includes unless SortIncludes: Never. However, the ordering
// does matter here. So, we need to disable clang-format for safety.

// clang-format off
#include <stdint.h>
#include <Rinternals.h>
#include <R_ext/Parse.h>
// clang-format on

#include "rust/api.h"

static uintptr_t TAGGED_POINTER_MASK = (uintptr_t)1;

SEXP handle_result(SEXP res_) {
    uintptr_t res = (uintptr_t)res_;

    // An error is indicated by tag.
    if ((res & TAGGED_POINTER_MASK) == 1) {
        // Remove tag
        SEXP res_aligned = (SEXP)(res & ~TAGGED_POINTER_MASK);

        // Currently, there are two types of error cases:
        //
        //   1. Error from Rust code
        //   2. Error from R's C API, which is caught by R_UnwindProtect()
        //
        if (TYPEOF(res_aligned) == CHARSXP) {
            // In case 1, the result is an error message that can be passed to
            // Rf_errorcall() directly.
            Rf_errorcall(R_NilValue, "%s", CHAR(res_aligned));
        } else {
            // In case 2, the result is the token to restart the
            // cleanup process on R's side.
            R_ContinueUnwind(res_aligned);
        }
    }

    return (SEXP)res;
}

SEXP savvy_batch_optimize_profiles_rust__impl(SEXP c_arg__profiles_list, SEXP c_arg__params_list, SEXP c_arg__x, SEXP c_arg__shape_type, SEXP c_arg__ascending, SEXP c_arg__objective_type) {
    SEXP res = savvy_batch_optimize_profiles_rust__ffi(c_arg__profiles_list, c_arg__params_list, c_arg__x, c_arg__shape_type, c_arg__ascending, c_arg__objective_type);
    return handle_result(res);
}

SEXP savvy_bootstrap_engine_rust__impl(SEXP c_arg__observed, SEXP c_arg__depths, SEXP c_arg__initial_params, SEXP c_arg__config) {
    SEXP res = savvy_bootstrap_engine_rust__ffi(c_arg__observed, c_arg__depths, c_arg__initial_params, c_arg__config);
    return handle_result(res);
}

SEXP savvy_check_rust_backend__impl(void) {
    SEXP res = savvy_check_rust_backend__ffi();
    return handle_result(res);
}

SEXP savvy_depth_function_rust__impl(SEXP c_arg__quantity, SEXP c_arg__family, SEXP c_arg__first, SEXP c_arg__second, SEXP c_arg__params) {
    SEXP res = savvy_depth_function_rust__ffi(c_arg__quantity, c_arg__family, c_arg__first, c_arg__second, c_arg__params);
    return handle_result(res);
}

SEXP savvy_fuzzy_kmeans_rust__impl(SEXP c_arg__data, SEXP c_arg__k, SEXP c_arg__m, SEXP c_arg__max_iter, SEXP c_arg__tol, SEXP c_arg__centers_init) {
    SEXP res = savvy_fuzzy_kmeans_rust__ffi(c_arg__data, c_arg__k, c_arg__m, c_arg__max_iter, c_arg__tol, c_arg__centers_init);
    return handle_result(res);
}

SEXP savvy_mahalanobis_boundary_detection_rust__impl(SEXP c_arg__element_matrix, SEXP c_arg__depths, SEXP c_arg__window_size) {
    SEXP res = savvy_mahalanobis_boundary_detection_rust__ffi(c_arg__element_matrix, c_arg__depths, c_arg__window_size);
    return handle_result(res);
}

SEXP savvy_mpspline_eval_csr_rust__impl(SEXP c_arg__c0, SEXP c_arg__c1, SEXP c_arg__c2, SEXP c_arg__bounds, SEXP c_arg__seg_offsets, SEXP c_arg__depths, SEXP c_arg__breaks, SEXP c_arg__vlow, SEXP c_arg__vhigh) {
    SEXP res = savvy_mpspline_eval_csr_rust__ffi(c_arg__c0, c_arg__c1, c_arg__c2, c_arg__bounds, c_arg__seg_offsets, c_arg__depths, c_arg__breaks, c_arg__vlow, c_arg__vhigh);
    return handle_result(res);
}

SEXP savvy_mpspline_fit_arrow_stream__impl(SEXP c_arg__input, SEXP c_arg__output, SEXP c_arg__lambda) {
    SEXP res = savvy_mpspline_fit_arrow_stream__ffi(c_arg__input, c_arg__output, c_arg__lambda);
    return handle_result(res);
}

SEXP savvy_mpspline_fit_csr_rust__impl(SEXP c_arg__top, SEXP c_arg__bottom, SEXP c_arg__value, SEXP c_arg__group_offsets, SEXP c_arg__lambda, SEXP c_arg__fidelity_name, SEXP c_arg__bd, SEXP c_arg__rf) {
    SEXP res = savvy_mpspline_fit_csr_rust__ffi(c_arg__top, c_arg__bottom, c_arg__value, c_arg__group_offsets, c_arg__lambda, c_arg__fidelity_name, c_arg__bd, c_arg__rf);
    return handle_result(res);
}

SEXP savvy_objective_bounded_rust__impl(SEXP c_arg__observed, SEXP c_arg__predicted, SEXP c_arg__depths, SEXP c_arg__obs_min, SEXP c_arg__obs_max, SEXP c_arg__penalty_factor) {
    SEXP res = savvy_objective_bounded_rust__ffi(c_arg__observed, c_arg__predicted, c_arg__depths, c_arg__obs_min, c_arg__obs_max, c_arg__penalty_factor);
    return handle_result(res);
}

SEXP savvy_objective_huber_rust__impl(SEXP c_arg__observed, SEXP c_arg__predicted, SEXP c_arg__depths, SEXP c_arg__delta) {
    SEXP res = savvy_objective_huber_rust__ffi(c_arg__observed, c_arg__predicted, c_arg__depths, c_arg__delta);
    return handle_result(res);
}

SEXP savvy_objective_mae_rust__impl(SEXP c_arg__x, SEXP c_arg__y) {
    SEXP res = savvy_objective_mae_rust__ffi(c_arg__x, c_arg__y);
    return handle_result(res);
}

SEXP savvy_objective_ordinal_rust__impl(SEXP c_arg__observed, SEXP c_arg__predicted, SEXP c_arg__depths, SEXP c_arg__underpredict_penalty, SEXP c_arg__overpredict_penalty) {
    SEXP res = savvy_objective_ordinal_rust__ffi(c_arg__observed, c_arg__predicted, c_arg__depths, c_arg__underpredict_penalty, c_arg__overpredict_penalty);
    return handle_result(res);
}

SEXP savvy_objective_quantile_rust__impl(SEXP c_arg__observed, SEXP c_arg__predicted, SEXP c_arg__depths, SEXP c_arg__quantile) {
    SEXP res = savvy_objective_quantile_rust__ffi(c_arg__observed, c_arg__predicted, c_arg__depths, c_arg__quantile);
    return handle_result(res);
}

SEXP savvy_objective_r2_rust__impl(SEXP c_arg__x, SEXP c_arg__y) {
    SEXP res = savvy_objective_r2_rust__ffi(c_arg__x, c_arg__y);
    return handle_result(res);
}

SEXP savvy_objective_rmse_rust__impl(SEXP c_arg__x, SEXP c_arg__y) {
    SEXP res = savvy_objective_rmse_rust__ffi(c_arg__x, c_arg__y);
    return handle_result(res);
}

SEXP savvy_objective_sse_rust__impl(SEXP c_arg__x, SEXP c_arg__y) {
    SEXP res = savvy_objective_sse_rust__ffi(c_arg__x, c_arg__y);
    return handle_result(res);
}

SEXP savvy_objective_weighted_rmse_rust__impl(SEXP c_arg__observed, SEXP c_arg__predicted, SEXP c_arg__depths, SEXP c_arg__target_depth, SEXP c_arg__weight_factor) {
    SEXP res = savvy_objective_weighted_rmse_rust__ffi(c_arg__observed, c_arg__predicted, c_arg__depths, c_arg__target_depth, c_arg__weight_factor);
    return handle_result(res);
}

SEXP savvy_optimize_profile_rust__impl(SEXP c_arg__observed, SEXP c_arg__x, SEXP c_arg__initial_params, SEXP c_arg__shape_type, SEXP c_arg__ascending) {
    SEXP res = savvy_optimize_profile_rust__ffi(c_arg__observed, c_arg__x, c_arg__initial_params, c_arg__shape_type, c_arg__ascending);
    return handle_result(res);
}

SEXP savvy_optimize_profile_rust_flexible__impl(SEXP c_arg__observed, SEXP c_arg__x, SEXP c_arg__initial_params, SEXP c_arg__shape_type, SEXP c_arg__ascending, SEXP c_arg__objective_type, SEXP c_arg__algorithm) {
    SEXP res = savvy_optimize_profile_rust_flexible__ffi(c_arg__observed, c_arg__x, c_arg__initial_params, c_arg__shape_type, c_arg__ascending, c_arg__objective_type, c_arg__algorithm);
    return handle_result(res);
}

SEXP savvy_optimize_with_uncertainty_rust__impl(SEXP c_arg__observed, SEXP c_arg__x, SEXP c_arg__initial_params, SEXP c_arg__shape_type, SEXP c_arg__ascending, SEXP c_arg__objective_type, SEXP c_arg__uncertainty_method) {
    SEXP res = savvy_optimize_with_uncertainty_rust__ffi(c_arg__observed, c_arg__x, c_arg__initial_params, c_arg__shape_type, c_arg__ascending, c_arg__objective_type, c_arg__uncertainty_method);
    return handle_result(res);
}

SEXP savvy_recommend_optimizer_rust__impl(SEXP c_arg__n_params, SEXP c_arg__n_obs, SEXP c_arg__objective_type) {
    SEXP res = savvy_recommend_optimizer_rust__ffi(c_arg__n_params, c_arg__n_obs, c_arg__objective_type);
    return handle_result(res);
}

SEXP savvy_shape_eval_rust__impl(SEXP c_arg__shape_type, SEXP c_arg__x, SEXP c_arg__params, SEXP c_arg__ascending) {
    SEXP res = savvy_shape_eval_rust__ffi(c_arg__shape_type, c_arg__x, c_arg__params, c_arg__ascending);
    return handle_result(res);
}

SEXP savvy_stock_csr_rust__impl(SEXP c_arg__top, SEXP c_arg__bottom, SEXP c_arg__value, SEXP c_arg__group_offsets, SEXP c_arg__bd, SEXP c_arg__rf, SEXP c_arg__lambda, SEXP c_arg__z_top, SEXP c_arg__z_bottom) {
    SEXP res = savvy_stock_csr_rust__ffi(c_arg__top, c_arg__bottom, c_arg__value, c_arg__group_offsets, c_arg__bd, c_arg__rf, c_arg__lambda, c_arg__z_top, c_arg__z_bottom);
    return handle_result(res);
}


static const R_CallMethodDef CallEntries[] = {
    {"savvy_batch_optimize_profiles_rust__impl", (DL_FUNC) &savvy_batch_optimize_profiles_rust__impl, 6},
    {"savvy_bootstrap_engine_rust__impl", (DL_FUNC) &savvy_bootstrap_engine_rust__impl, 4},
    {"savvy_check_rust_backend__impl", (DL_FUNC) &savvy_check_rust_backend__impl, 0},
    {"savvy_depth_function_rust__impl", (DL_FUNC) &savvy_depth_function_rust__impl, 5},
    {"savvy_fuzzy_kmeans_rust__impl", (DL_FUNC) &savvy_fuzzy_kmeans_rust__impl, 6},
    {"savvy_mahalanobis_boundary_detection_rust__impl", (DL_FUNC) &savvy_mahalanobis_boundary_detection_rust__impl, 3},
    {"savvy_mpspline_eval_csr_rust__impl", (DL_FUNC) &savvy_mpspline_eval_csr_rust__impl, 9},
    {"savvy_mpspline_fit_arrow_stream__impl", (DL_FUNC) &savvy_mpspline_fit_arrow_stream__impl, 3},
    {"savvy_mpspline_fit_csr_rust__impl", (DL_FUNC) &savvy_mpspline_fit_csr_rust__impl, 8},
    {"savvy_objective_bounded_rust__impl", (DL_FUNC) &savvy_objective_bounded_rust__impl, 6},
    {"savvy_objective_huber_rust__impl", (DL_FUNC) &savvy_objective_huber_rust__impl, 4},
    {"savvy_objective_mae_rust__impl", (DL_FUNC) &savvy_objective_mae_rust__impl, 2},
    {"savvy_objective_ordinal_rust__impl", (DL_FUNC) &savvy_objective_ordinal_rust__impl, 5},
    {"savvy_objective_quantile_rust__impl", (DL_FUNC) &savvy_objective_quantile_rust__impl, 4},
    {"savvy_objective_r2_rust__impl", (DL_FUNC) &savvy_objective_r2_rust__impl, 2},
    {"savvy_objective_rmse_rust__impl", (DL_FUNC) &savvy_objective_rmse_rust__impl, 2},
    {"savvy_objective_sse_rust__impl", (DL_FUNC) &savvy_objective_sse_rust__impl, 2},
    {"savvy_objective_weighted_rmse_rust__impl", (DL_FUNC) &savvy_objective_weighted_rmse_rust__impl, 5},
    {"savvy_optimize_profile_rust__impl", (DL_FUNC) &savvy_optimize_profile_rust__impl, 5},
    {"savvy_optimize_profile_rust_flexible__impl", (DL_FUNC) &savvy_optimize_profile_rust_flexible__impl, 7},
    {"savvy_optimize_with_uncertainty_rust__impl", (DL_FUNC) &savvy_optimize_with_uncertainty_rust__impl, 7},
    {"savvy_recommend_optimizer_rust__impl", (DL_FUNC) &savvy_recommend_optimizer_rust__impl, 3},
    {"savvy_shape_eval_rust__impl", (DL_FUNC) &savvy_shape_eval_rust__impl, 4},
    {"savvy_stock_csr_rust__impl", (DL_FUNC) &savvy_stock_csr_rust__impl, 9},
    {NULL, NULL, 0}
};

void R_init_soilmotif(DllInfo *dll) {
    R_registerRoutines(dll, NULL, CallEntries, NULL, NULL);
    R_useDynamicSymbols(dll, FALSE);

    // Functions for initialization, if any.

}
