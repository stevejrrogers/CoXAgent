//! Inbound W3C trace-context propagation (CXA-C034).
//!
//! Each request continues the caller's trace or mints a root, opens a
//! per-request span carrying the trace id, and echoes a child `traceparent`
//! so downstream calls stay attributable. Pure parsing lives in
//! [`coxagent_domain::trace`]; this file is the thin axum adapter.

use axum::extract::Request;
use axum::http::{HeaderValue, Response};
use axum::middleware::Next;
use coxagent_domain::trace::{child_of, TRACEPARENT_EXPOSE_HEADERS, TRACEPARENT_HEADER};
use tracing::Instrument;

/// Header carrying the trace id for browser/debug correlation.
pub const TRACE_ID_HEADER: &str = "x-trace-id";

pub async fn trace_mw(req: Request, next: Next) -> Response<axum::body::Body> {
    let inbound = req
        .headers()
        .get(TRACEPARENT_HEADER)
        .and_then(|v| v.to_str().ok());
    let parent = child_of(inbound);
    let trace_id = parent.trace_id.to_string();
    let outbound = parent.child();

    let span = tracing::info_span!(
        "http.request",
        trace_id = %parent.trace_id,
        otel.name = "http.request",
        http.method = %req.method(),
        http.route = %req.uri().path(),
    );

    let mut response = next.run(req).instrument(span).await;
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&outbound.to_header()) {
        headers.insert(TRACEPARENT_HEADER, value);
        headers.insert(
            TRACEPARENT_EXPOSE_HEADERS,
            HeaderValue::from_static("traceparent"),
        );
    }
    if let Ok(value) = HeaderValue::from_str(&trace_id) {
        headers.insert(TRACE_ID_HEADER, value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::middleware;
    use axum::routing::get;
    use axum::Router;
    use coxagent_domain::trace::TraceParent;
    use tower::ServiceExt;

    fn app() -> Router {
        Router::new()
            .route("/ping", get(|| async { "pong" }))
            .layer(middleware::from_fn(trace_mw))
    }

    #[tokio::test]
    async fn echoes_a_valid_child_traceparent_and_trace_id() {
        let response = app()
            .oneshot(
                Request::builder()
                    .uri("/ping")
                    .header(
                        TRACEPARENT_HEADER,
                        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let traceparent = response
            .headers()
            .get(TRACEPARENT_HEADER)
            .expect("downstream traceparent")
            .to_str()
            .unwrap();
        let child = TraceParent::parse(traceparent).expect("valid emitted header");
        assert_eq!(child.trace_id.to_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(response.headers()[TRACE_ID_HEADER], child.trace_id.to_hex());
        assert_eq!(
            response.headers()[TRACEPARENT_EXPOSE_HEADERS],
            "traceparent"
        );
    }

    #[tokio::test]
    async fn missing_or_invalid_header_starts_a_fresh_trace_not_a_500() {
        for header in [None, Some("garbage")] {
            let mut builder = Request::builder().uri("/ping");
            if let Some(h) = header {
                builder = builder.header(TRACEPARENT_HEADER, h);
            }
            let response = app()
                .oneshot(builder.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let tp = response.headers()[TRACEPARENT_HEADER].to_str().unwrap();
            assert!(TraceParent::parse(tp).is_ok());
        }
    }
}
