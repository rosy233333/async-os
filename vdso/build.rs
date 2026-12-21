use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

const PINS: &str = include_str!("../scripts/vdso-pins.env");
const WRAPPER_LOCK: &[u8] = include_bytes!("../scripts/vdso-wrapper.lock");

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

fn pin(name: &str) -> &'static str {
    PINS.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == name).then(|| value.trim())
        })
        .unwrap_or_else(|| panic!("missing pin {name} in scripts/vdso-pins.env"))
}

fn parse_stamp(path: &Path) -> BTreeMap<String, String> {
    let text = fs::read_to_string(path).unwrap_or_else(|error| {
        panic!(
            "vDSO stamp {} is missing or unreadable ({error}); run scripts/gen-vdso.sh before cargo",
            path.display()
        )
    });
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (key, value) = line
                .split_once('=')
                .unwrap_or_else(|| panic!("invalid vDSO stamp line: {line}"));
            (key.to_owned(), value.to_owned())
        })
        .collect()
}

fn expect(stamp: &BTreeMap<String, String>, key: &str, expected: &str) {
    match stamp.get(key).map(String::as_str) {
        Some(actual) if actual == expected => {}
        Some(actual) => panic!(
            "vDSO stamp mismatch for {key}: found {actual}, expected {expected}; regenerate with scripts/gen-vdso.sh"
        ),
        None => panic!(
            "vDSO stamp is missing {key}; regenerate with scripts/gen-vdso.sh"
        ),
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = manifest_dir
        .parent()
        .expect("vdso must be inside the async-os repository")
        .join("vdso_output");
    let stamp_path = out_dir.join("VDSO_STAMP");
    let required_files = [
        "libvsched2.so",
        "libvsched2/Cargo.toml",
        "libvsched2/src/api.rs",
        "vdso_version.map",
    ];
    for file in required_files {
        let path = out_dir.join(file);
        assert!(
            path.is_file() && fs::metadata(&path).map(|m| m.len() > 0).unwrap_or(false),
            "generated vDSO artifact is missing: {}; run scripts/gen-vdso.sh before cargo",
            path.display()
        );
    }

    println!("cargo:rerun-if-changed={}", stamp_path.display());
    println!(
        "cargo:rerun-if-changed={}",
        out_dir.join("libvsched2.so").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        out_dir.join("libvsched2/Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        out_dir.join("libvsched2/src/api.rs").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        out_dir.join("vdso_version.map").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("../scripts/vdso-pins.env").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("../scripts/vdso-wrapper.lock").display()
    );
    for var in ["SMP", "CPU_NUM", "VDSO_LOG"] {
        println!("cargo:rerun-if-env-changed={var}");
    }

    let stamp = parse_stamp(&stamp_path);
    expect(&stamp, "stamp_schema", "1");
    expect(&stamp, "vsched2_commit", pin("VSCHED2_COMMIT"));
    expect(&stamp, "template_commit", pin("VDSO_TEMPLATE_COMMIT"));
    expect(&stamp, "toolchain", pin("VDSO_TOOLCHAIN"));
    expect(&stamp, "arch", pin("VDSO_ARCH"));
    expect(&stamp, "features", pin("VDSO_FEATURES"));
    expect(
        &stamp,
        "arch",
        env::var("CARGO_CFG_TARGET_ARCH")
            .unwrap_or_else(|_| panic!("CARGO_CFG_TARGET_ARCH is not set"))
            .as_str(),
    );
    expect(
        &stamp,
        "helper_host",
        &format!("git:{}", pin("VDSO_TEMPLATE_COMMIT")),
    );
    expect(
        &stamp,
        "wrapper_lock_fnv1a64",
        &format!("{:016x}", fnv1a64(WRAPPER_LOCK)),
    );

    let smp = env::var("SMP").unwrap_or_else(|_| {
        panic!("SMP is not set; use make (CPU_NUM defaults to SMP) or set both")
    });
    let cpu_num = env::var("CPU_NUM").unwrap_or_else(|_| {
        panic!(
            "CPU_NUM is not set; direct cargo must set CPU_NUM as well as SMP (make defaults it from SMP)"
        )
    });
    assert_eq!(smp, cpu_num, "SMP and CPU_NUM must be equal");
    expect(&stamp, "smp", &smp);
    expect(&stamp, "cpu_num", &cpu_num);

    let log = match env::var("VDSO_LOG").as_deref() {
        Ok("0" | "false" | "off") => "0",
        Ok("1" | "true" | "on") | Err(_) => "1",
        Ok(other) => panic!("VDSO_LOG must be 0/1/true/false, got {other}"),
    };
    expect(&stamp, "log", log);

    let vvar_size: usize = stamp
        .get("vvar_size")
        .unwrap_or_else(|| panic!("vDSO stamp is missing vvar_size"))
        .parse()
        .expect("vDSO stamp vvar_size is not an integer");
    let vvar_pages: usize = stamp
        .get("vvar_pages")
        .unwrap_or_else(|| panic!("vDSO stamp is missing vvar_pages"))
        .parse()
        .expect("vDSO stamp vvar_pages is not an integer");
    assert!(vvar_size > 0, "vDSO VVAR size must be positive");
    assert_eq!(
        vvar_pages,
        (vvar_size + 4095) / 4096,
        "vDSO VVAR page count does not match its byte size"
    );
}
