
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use bytes::Bytes;
use vact_host_bindings::{
    exports::virgil::vact::guest as abi_guest, virgil::vact::host as abi_host,
};
use valle_core::{
    components::{ComponentDescriptor, ContractId, HostCapability},
    context::ExecutionContext,
    jobs::InvocationLimits,
    runtime::{
        CompiledVactComponent, ComponentFailure, ComponentInput, ComponentOutput, VactRuntime,
    },
};
use wasmtime::{
    Store, StoreLimits, StoreLimitsBuilder,
    component::{HasSelf, Linker},
};


pub struct HostInput {
    pub bytes: Vec<u8>,
}

pub struct PendingOutput {
    pub contract: ContractId,
    pub bytes: Vec<u8>,
    pub emitted_records: Option<u64>,
}