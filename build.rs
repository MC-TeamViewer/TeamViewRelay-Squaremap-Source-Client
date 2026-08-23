use std::env;
use std::path::{Path, PathBuf};

fn protocol_dir() -> PathBuf {
    if let Some(value) = env::var_os("TEAMVIEWRELAY_PROTOCOL_DIR") {
        return PathBuf::from(value);
    }

    let pinned = Path::new("third_party/TeamViewRelay-Protocol/proto");
    if pinned.join("teamviewer/v1/teamviewer.proto").is_file() {
        return pinned.to_path_buf();
    }

    panic!(
        "pinned TeamViewRelay protocol not found; run `git submodule update --init --recursive` or set TEAMVIEWRELAY_PROTOCOL_DIR"
    );
}

fn main() {
    let proto_dir = protocol_dir();
    let proto_file = proto_dir.join("teamviewer/v1/teamviewer.proto");
    let protoc = protoc_bin_vendored::protoc_bin_path().expect("vendored protoc");
    unsafe {
        env::set_var("PROTOC", protoc);
    }
    println!("cargo:rerun-if-changed={}", proto_file.display());
    println!("cargo:rerun-if-env-changed=TEAMVIEWRELAY_PROTOCOL_DIR");
    prost_build::compile_protos(&[proto_file], &[proto_dir])
        .expect("compile TeamViewRelay protobuf");
}
