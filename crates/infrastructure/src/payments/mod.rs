//! Payment adapters. `mock_gateway` is the deterministic offline boundary the
//! demo slice uses; production gateway wiring (CXA-F469.r2) lands alongside it
//! behind `payments.gateway_url` when the vendor gate opens.

pub mod mock_gateway;

pub use mock_gateway::{ChargeScenario, MockGatewayAdapter};
