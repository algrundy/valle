use crate::sink::event::SinkEvent;

pub trait Sink {
    fn write(&mut self, event: SinkEvent) -> anyhow::Result<()>;
    fn flush(&mut self) -> anyhow::Result<()>;
}
