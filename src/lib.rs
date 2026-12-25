//! The relay of felis: an instance dials out and waits, a phone names it, and
//! the relay joins the two. What passes is TLS between the phone and the
//! instance: the relay copies bytes it cannot read. See PROTOCOL.md.

mod address;
pub mod check;
mod hub;
mod identity;
mod pipe;
mod routes;

use std::time::Duration;

pub use routes::app;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub instances: usize,
    /// From one address: nobody takes every place alone.
    pub instances_per_address: usize,
    pub tunnels: usize,
    /// Called from one address; a mobile network puts many phones behind one.
    pub tunnels_per_address: usize,
    pub tunnels_per_instance: usize,
    /// To prove who one is, or to answer a phone.
    pub handshake: Duration,
    /// A side that says nothing for so long, not even a ping, is gone.
    pub silence: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            instances: 50_000,
            instances_per_address: 100,
            tunnels: 50_000,
            tunnels_per_address: 512,
            tunnels_per_instance: 128,
            handshake: Duration::from_secs(10),
            silence: Duration::from_secs(90),
        }
    }
}
