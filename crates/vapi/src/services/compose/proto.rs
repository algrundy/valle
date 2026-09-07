use std::collections::BTreeMap;

pub struct Lowering {
    pub source: String,
    pub world_id: String,
    pub digest: String,
    /// symbol id → the system name it lowered to, so plan entries can point
    /// back at the ring the person drew.
    pub system_of: BTreeMap<String, String>,
}
