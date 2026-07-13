// use crate::{
//     fec::{committee_master::FecCommitteeMaster, contributors::FecIndividualContribution},
//     mncfb::mn_lobbyist::MnCfbLobbyist,
// };

use crate::vanilla::gumbot_vanilla::config_vanilla::ExportConfig;

pub type ImportFn = for<'a> fn(
    &'a ExportConfig,
    &'a mut dyn crate::vanilla::gumcore_vanilla::tratyp_vanilla::EmitSink,
) -> futures::future::BoxFuture<'a, anyhow::Result<()>>;

pub struct SourceRegistration {
    pub provider: &'static str,
    pub dataset: &'static str,
    pub import: ImportFn,
}

// pub fn import_csv_boxed<'a, T>(
//     config: &'a ImportConfig,
//     sink: &'a mut dyn proto::draftsman::trait_vanilla::EmitSink,
// ) -> futures::future::BoxFuture<'a, anyhow::Result<()>>
// where
//     T: proto::draftsman::trait_vanilla::LootSource + Send + 'static,
// {
//     Box::pin(async move { draftsman::importers::csv::import_csv_dyn::<T>(config, sink).await })
// }

// pub static SOURCES: &[SourceRegistration] = &[
//     SourceRegistration {
//         provider: "mncfb",
//         dataset: "lobbyists",
//         import: import_csv_boxed::<MnCfbLobbyist>,
//     },
//     SourceRegistration {

//         provider: "fec",
//         dataset: "individual_contributions",
//         import: import_csv_boxed::<FecIndividualContribution>,
//     },
//     SourceRegistration {
//         provider: "fec",
//         dataset: "committee_master",
//         import: import_csv_boxed::<FecCommitteeMaster>,
//     },
// ];

// pub fn find_source(provider: &str, dataset: &str) -> Option<&'static SourceRegistration> {
//     SOURCES
//         .iter()
//         .find(|s| s.provider == provider && s.dataset == dataset)
// }

/*

commands:

 cargo run --bin olictl -- \
  import fec committee_master \
  ./../oliver-data/fec/cm26.txt \
  -- delimiter '|' \
  -- sink csv
  --out-dir ./import/fec_committee \
   &&
   cargo run -p olictl -- import fec individual_contributions ./../oliver-data/fec/by-state/itcont_2026_MN.txt \
  --delimiter '|' \
  --sink csv \
  --out-dir ./import/fec-mn-indiv \


*/
