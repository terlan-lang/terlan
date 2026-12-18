use super::read_project_manifest;

#[test]
fn project_manifest_read_validates_and_loads_accelerator_contract() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "terlan-accelerator-manifest-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("create fixture");
    std::fs::write(
        root.join("terlan.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.0.9\"\n\n[accelerator]\nschema = 1\ndescriptor = \"accelerator.toml\"\n",
    )
    .expect("write manifest");
    std::fs::write(
        root.join("accelerator.toml"),
        "schema = 1\nbackend = \"vector-test\"\ndevice_classes = [\"synthetic-vector\"]\nartifact_formats = [\"vector-object\"]\ndtypes = [\"f32\"]\nlayouts = [\"row-major\"]\naddress_spaces = [\"host\", \"device\"]\nresource_classes = [\"buffer\"]\nasynchronous_operations = [\"execute\"]\ncapabilities = [\"accelerator.execute\"]\n\n[[targets]]\ntriple = \"x86_64-unknown-linux-gnu\"\navailability = \"experimental\"\nartifact_formats = [\"vector-object\"]\n\n[[operations]]\nid = \"buffer.add\"\neffects = [\"execute\"]\nasynchronous = true\n",
    )
    .expect("write descriptor");

    let parsed = read_project_manifest(&root.join("terlan.toml")).expect("load descriptor");
    let contract = parsed
        .accelerator
        .and_then(|metadata| metadata.contract)
        .expect("normalized contract");
    assert_eq!(contract.backend, "vector-test");
    std::fs::remove_dir_all(root).expect("remove fixture");
}
