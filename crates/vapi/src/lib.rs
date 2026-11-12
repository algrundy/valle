//! Shared valle API contracts, service implementations, and server assembly.

pub mod catalog;
pub mod fixtures;
pub mod packs;
pub mod query_contract;
pub mod server;
pub mod services;
pub mod state;
pub mod vgate;
pub mod worlds;

pub mod proto {
    tonic::include_proto!("valle.v1");

    pub const FILE_DESCRIPTOR_SET: &[u8] = tonic::include_file_descriptor_set!("vapi_descriptor");
}

pub use server::{ServerConfig, serve};
pub use state::AppState;
