use std::collections::BTreeMap;

pub type Props = BTreeMap<String, Option<String>>;

use futures::future::BoxFuture;

use crate::vanilla::gumcore_vanilla::emit_vanilla::OliverEmit;

pub trait EmitSink: Send {
    fn write<'a>(&'a mut self, emits: &'a [OliverEmit]) -> BoxFuture<'a, anyhow::Result<()>>;

    fn finish<'a>(&'a mut self) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}
