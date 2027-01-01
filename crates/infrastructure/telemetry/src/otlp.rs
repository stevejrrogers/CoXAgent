//! OTLP exporter construction behind the `otlp` cargo feature.
//!
//! This file owns all concrete opentelemetry crates. Callers only see a
//! `TelemetryGuard`; exporter failures degrade to the fmt layer.

#[cfg(feature = "otlp")]
pub(crate) fn build_layer(
    cfg: &coxagent_domain::TelemetryConfig,
    service_name: &str,
) -> Result<
    (
        Box<dyn tracing_subscriber::Layer<tracing_subscriber::Registry> + Send + Sync + 'static>,
        crate::TelemetryGuard,
    ),
    String,
> {
    use opentelemetry::trace::TracerProvider as _;
    use opentelemetry::KeyValue;
    use opentelemetry_otlp::{SpanExporter, WithExportConfig};
    use opentelemetry_sdk::runtime;
    use opentelemetry_sdk::trace::{Sampler, TracerProvider};
    use opentelemetry_sdk::Resource;
    use tracing_subscriber::Layer;

    let mut exporter_builder = SpanExporter::builder().with_tonic();
    if let Some(endpoint) = cfg.endpoint.as_deref() {
        exporter_builder = exporter_builder.with_endpoint(endpoint.to_owned());
    }
    let exporter = exporter_builder
        .build()
        .map_err(|e| format!("OTLP exporter construction failed: {e}"))?;

    let resource =
        Resource::new_with_defaults([KeyValue::new("service.name", service_name.to_owned())]);
    let provider = TracerProvider::builder()
        .with_batch_exporter(exporter, runtime::Tokio)
        .with_sampler(Sampler::TraceIdRatioBased(cfg.sample_ratio))
        .with_resource(resource)
        .build();
    let tracer = provider.tracer("coxagent");
    let layer = tracing_opentelemetry::layer()
        .with_tracer(tracer)
        .with_location(false)
        .boxed();

    // The SDK batch processor runs on the current tokio runtime; drop flushes
    // it so last-turn spans survive process shutdown.
    let guard = crate::TelemetryGuard::new(move || {
        let _ = provider.shutdown();
    });
    Ok((layer, guard))
}

#[cfg(not(feature = "otlp"))]
pub(crate) fn build_layer(
    _cfg: &coxagent_domain::TelemetryConfig,
    _service_name: &str,
) -> Result<
    (
        Box<dyn tracing_subscriber::Layer<tracing_subscriber::Registry> + Send + Sync + 'static>,
        crate::TelemetryGuard,
    ),
    String,
> {
    Err("otlp feature is not compiled into this binary".to_owned())
}
