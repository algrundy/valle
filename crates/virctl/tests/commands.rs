use clap::Parser;
use virctl::{Cli, Operation};

#[test]
fn parses_vact_component_publication_without_hiding_the_abi() {
    let cli = Cli::try_parse_from([
        "virctl",
        "component",
        "publish",
        "--wasm",
        "csv.wasm",
        "--component-id",
        "virgil.csv-to-json",
        "--version",
        "0.1.0",
        "--abi",
        "virgil:vact-demo@0.1.0",
        "--input",
        "document.csv",
        "--output",
        "records.csv.json",
    ])
    .unwrap();
    let Operation::ComponentPublish(request) = cli.operation() else {
        panic!("wrong operation")
    };
    assert_eq!(request.abi, "virgil:vact-demo@0.1.0");
    assert_eq!(request.input_contracts, ["document.csv"]);
}

#[test]
fn deployment_and_job_json_default_to_stdin() {
    let deploy = Cli::try_parse_from(["virctl", "deployment", "apply"])
        .unwrap()
        .operation();
    let job = Cli::try_parse_from(["virctl", "job", "submit"])
        .unwrap()
        .operation();
    assert!(matches!(deploy, Operation::DeploymentApply(input) if input.path.is_none()));
    assert!(matches!(job, Operation::JobSubmit(input) if input.path.is_none()));
}

#[test]
fn parses_release_activation_as_a_typed_operation() {
    let operation = Cli::try_parse_from([
        "virctl",
        "release",
        "activate",
        "virgil.csv-to-json",
        "0.1.0",
    ])
    .unwrap()
    .operation();
    assert!(matches!(operation, Operation::ReleaseActivate(request)
        if request.component_id == "virgil.csv-to-json" && request.version == "0.1.0"));
}

#[test]
fn sandbox_has_one_consistent_command_surface() {
    for action in ["up", "down", "status"] {
        assert!(Cli::try_parse_from(["virctl", "sandbox", action]).is_ok());
    }
}
