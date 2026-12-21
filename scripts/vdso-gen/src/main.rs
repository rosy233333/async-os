use std::env;

use build_vdso::{build_vdso, BuildConfig};

fn required(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("missing generation input: {name}"))
}

fn main() {
    let mut config = BuildConfig::new(&required("VSCHED2_DIR"), "vsched2");
    config.out_dir = required("VDSO_OUT_DIR");
    config.arch = required("VDSO_ARCH");
    config.toolchain = required("VDSO_TOOLCHAIN");
    config.features = required("VDSO_FEATURES")
        .split(',')
        .filter(|feature| !feature.is_empty())
        .map(str::to_owned)
        .collect();
    config.log = match required("VDSO_LOG").as_str() {
        "0" | "false" => false,
        "1" | "true" => true,
        other => panic!("VDSO_LOG must be 0/1, got {other}"),
    };
    build_vdso(&config);
}
