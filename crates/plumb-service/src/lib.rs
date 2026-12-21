//! Plumb's services (`spec/services.md`): which services a slice runs
//! ([`plan`]), the environment Plumb gives each ([`env`]), the tokens that
//! admit their probes ([`token`]), and starting them until they are ready,
//! then stopping them ([`run`]), the hub their probes connect to
//! ([`hub`]), and the receiver of their OpenTelemetry spans ([`otlp`]).
//!
//! Not yet: warm reset and template database clones.

pub mod env;
pub mod hub;
pub mod otlp;
pub mod plan;
pub mod run;
pub mod token;

pub use env::{env_name, Environment, ProbeLoad, Probes};
pub use hub::{Hub, HubEvent, SessionClock};
pub use plan::{plan, Planned};
pub use run::{start, Running, READY_TIMEOUT};
pub use token::TokenKey;
