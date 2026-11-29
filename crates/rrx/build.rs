use std::fmt::Write as _;

fn main() {
    // Cargo retains this ID for incremental builds. A newly built binary
    // cannot use the browser assets or local protocol of a different build.
    for path in [
        "build.rs",
        "Cargo.toml",
        "../../Cargo.toml",
        "../../Cargo.lock",
        "src",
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
