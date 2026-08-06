//! Shared Virgil API contracts, service implementations, and server assembly.

pub mod fixtures;
pub mod server;
pub mod services;
pub mod state;

pub mod proto {
    tonic::include_proto!("virgil.v1");

    pub const FILE_DESCRIPTOR_SET: &[u8] = tonic::include_file_descriptor_set!("vapi_descriptor");
}

pub use server::{ServerConfig, serve};
pub use state::AppState;
