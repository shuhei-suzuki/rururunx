use std::fmt::Write as _;

fn main() {
    // Cargo retains this ID for incremental builds. A newly built binary
    // cannot use the browser assets or local protocol of a different build.
    // The path dependencies are linked into the same binary.
    for path in [
        "build.rs",
        "Cargo.toml",
        "../../Cargo.toml",
        "../../Cargo.lock",
        "src",
        "../rrx-process-tracker/Cargo.toml",
        "../rrx-process-tracker/src",
        "../rrx-spawn-hygiene/Cargo.toml",
        "../rrx-spawn-hygiene/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).expect("build ID entropy");
    let mut id = String::new();
    for byte in random {
        write!(id, "{byte:02x}").expect("write to String");
    }
    println!("cargo:rustc-env=RRX_COCKPIT_BUILD_ID={id}");
}
