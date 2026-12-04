// GET /api/cost. The token ledger overview (totals, per-agent, per-day, and
// the Decisions group: every decision request, by site, host and model).
// Org-wide financials: admins + people granted the Observability view.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use talaria_api_facades::decide::{get_state, meter};
use talaria_api_facades::gateway::usage::{CostOverview, cost_overview};
use talaria_error::internal;
use talaria_session::require_view;
use talaria_state::AppState;

pub async fn get(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, Response> {
    require_view(&state, &headers, "/observability").await?;
    Ok(match cost_overview(&state.pg).await {
        // No envelope — the overview object IS the body.
        Ok(mut overview) => {
            name_decisions(&state, &mut overview).await;
            Json(overview).into_response()
        }
        Err(e) => internal("[cost] overview query failed", e),
    })
}

/// The Decisions group's hosts and sites by the names the Decision models
/// tab uses — the ledger keeps ids, and a host renamed since reads as its
/// name now. A host since removed is left unnamed, and the page says so.
async fn name_decisions(state: &AppState, overview: &mut CostOverview) {
    if overview.decisions.rows.is_empty() {
        return;
    }
    let registry = get_state(&state.pg).await;
    for row in &mut overview.decisions.rows {
        row.host_label = meter::host_label(&registry, &row.host);
        row.feature_label = Some(meter::feature_label(&row.feature));
    }
}
