use std::{env, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let descriptor_path = PathBuf::from(env::var("OUT_DIR")?).join("vapi_descriptor.bin");

    tonic_prost_build::configure()
        .file_descriptor_set_path(descriptor_path)
        .compile_protos(
            &[
                "proto/valle/v1/vapi.proto",
                "proto/valle/v1/composer.proto",
                "proto/valle/v1/mission.proto",
                "proto/valle/v1/facts.proto",
            ],
            &["proto"],
        )?;

    println!("cargo:rerun-if-changed=proto/valle/v1/vapi.proto");
    println!("cargo:rerun-if-changed=proto/valle/v1/composer.proto");
    println!("cargo:rerun-if-changed=proto/valle/v1/mission.proto");
    println!("cargo:rerun-if-changed=proto/valle/v1/facts.proto");
    Ok(())
}
