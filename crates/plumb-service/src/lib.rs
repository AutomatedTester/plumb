//! Plumb's services (`spec/services.md`): which services a slice runs
//! ([`plan`]), the environment Plumb gives each ([`env`]), the tokens that
//! admit their probes ([`token`]), and starting them until they are ready,
//! then stopping them ([`run`]).
//!
//! Not yet: the hub that welcomes probes and settles on their work, warm
//! reset, template database clones, and stopping a service's child
//! processes along with it (a service started through `npm start` leaves
//! its server running when only `npm` is stopped).

pub mod env;
pub mod plan;
pub mod run;
pub mod token;

pub use env::{env_name, Environment, ProbeLoad};
pub use plan::{plan, Planned};
pub use run::{start, Running, READY_TIMEOUT};
pub use token::TokenKey;
