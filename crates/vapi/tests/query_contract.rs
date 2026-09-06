use valang::BlueprintRef;
use vapi::{
    AppState,
    proto::{
        ComponentMatch, ComponentPredicate, ExecuteQueryRequest, PredicateOperator, Projection,
        QueryContract, QueryOrder, ScalarValue, SortDirection, ViewKind,
        query_service_server::QueryService, scalar_value,
    },
    query_contract::{QUERY_CONTRACT_VERSION, compile_contract, lower},
    services::QueryApi,
};

fn contract() -> QueryContract {
    QueryContract {
        contract_version: QUERY_CONTRACT_VERSION,
        query_id: "active-trams".into(),
        world_id: "city-fleet".into(),
        components: Some(ComponentMatch {
            all: vec!["position".into(), "service-state".into()],
            any: vec![],
            none: vec![],
            changed: vec![],
        }),
        predicates: vec![ComponentPredicate {
            component_id: "service-state".into(),
            field: "route".into(),
            operator: PredicateOperator::Eq as i32,
            value: Some(ScalarValue {
                kind: Some(scalar_value::Kind::StringValue(
                    "green, express | north".into(),
                )),
            }),
        }],
        projections: vec![
            Projection {
                component_id: String::new(),
                field: "tram_id".into(),
                alias: "id".into(),
            },
            Projection {
                component_id: "position".into(),
                field: "stop".into(),
                alias: "stop".into(),
            },
        ],
        order_by: vec![QueryOrder {
            field: "position.stop".into(),
            direction: SortDirection::Ascending as i32,
        }],
        limit: 50,
    }
}

#[test]
fn protobuf_contract_lowers_to_a_canonical_valang_query() {
    let query = compile_contract(&contract()).unwrap();
    assert_eq!(query.id, "active-trams");
    assert_eq!(query.world, "city-fleet");
    assert_eq!(
        query.targets,
        [
            BlueprintRef::unversioned("position"),
            BlueprintRef::unversioned("service-state"),
        ]
    );
    assert!(query.predicates[0].value.starts_with("string:"));
    assert_eq!(query.select, ["tram.tram_id", "position.stop"]);
    assert!(query.digest.starts_with("blake3:"));
}

#[test]
fn public_contract_is_not_a_parser_ast() {
    let proto = include_str!("../proto/valle/v1/vapi.proto");
    assert!(proto.contains("message QueryContract"));
    assert!(!proto.contains("Ast"));
    assert!(!proto.contains("SourceLocation"));
    assert!(!proto.contains("ParsedDeclaration"));
}

#[test]
fn any_none_changed_are_rejected_not_silently_dropped() {
    let mut query = contract();
    query.components.as_mut().unwrap().none = vec!["retired".into()];
    let error = lower(&query).unwrap_err();
    assert_eq!(error.field, "components");
}

#[test]
fn a_target_may_pin_a_version() {
    let mut query = contract();
    query.components.as_mut().unwrap().all = vec!["annual-revenue@1.0.0".into()];
    let lowered = lower(&query).unwrap();
    assert_eq!(
        lowered.targets,
        [BlueprintRef::versioned("annual-revenue", "1.0.0")]
    );
}

#[test]
fn unsupported_contract_versions_fail_closed() {
    let mut query = contract();
    query.contract_version = 99;
    let error = lower(&query).unwrap_err();
    assert_eq!(error.field, "contract_version");
}

#[tokio::test]
async fn service_returns_a_digest_and_view_not_an_ast() {
    let api = QueryApi(AppState::default());
    let validation = api
        .validate_query(tonic::Request::new(contract()))
        .await
        .unwrap()
        .into_inner();
    assert!(validation.valid);
    assert!(validation.valang_digest.starts_with("blake3:"));
    assert!(validation.normalized_contract.is_some());

    let response = api
        .execute_query(tonic::Request::new(ExecuteQueryRequest {
            query: Some(contract()),
            preferred_view: ViewKind::TramGraph as i32,
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(
        response
            .receipt
            .unwrap()
            .valang_digest
            .starts_with("blake3:")
    );
    assert_eq!(response.view.unwrap().kind, ViewKind::TramGraph as i32);
}
