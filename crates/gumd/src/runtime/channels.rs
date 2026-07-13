use tokio::sync::mpsc;

use crate::runtime::messages::{EngineCommand, EngineEvent};

#[derive(Clone)]
pub struct EngineTx {
    pub extract_tx: mpsc::Sender<EngineCommand>,
    pub writer_tx: mpsc::Sender<EngineEvent>,
}

pub struct EngineRx {
    pub extract_rx: mpsc::Receiver<EngineCommand>,
    pub writer_rx: mpsc::Receiver<EngineEvent>,
}

pub fn channels() -> (EngineTx, EngineRx) {
    let (extract_tx, extract_rx) = mpsc::channel(32);
    let (writer_tx, writer_rx) = mpsc::channel(256);

    (
        EngineTx {
            extract_tx,
            writer_tx,
        },
        EngineRx {
            extract_rx,
            writer_rx,
        },
    )
}
