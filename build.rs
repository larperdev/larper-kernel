use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    println!("cargo:rustc-link-arg=-T{manifest}/linker.ld");
    println!("cargo:rustc-link-arg=-no-pie");
    println!("cargo:rustc-link-arg=-static");
    println!("cargo:rustc-link-arg=--build-id=none");
    println!("cargo:rustc-link-arg=-zmax-page-size=0x1000");
    println!("cargo:rerun-if-changed=linker.ld");
    println!("cargo:rerun-if-changed=src/boot.s");

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rustc = env::var("RUSTC").expect("RUSTC");
    build_user(
        &rustc,
        &manifest,
        &out,
        "desktop_user",
        "src/desktop_user.rs",
        "desktop.elf",
    );
    build_user(
        &rustc,
        &manifest,
        &out,
        "user_worker",
        "src/user_worker.rs",
        "worker.elf",
    );

    println!("cargo:rerun-if-changed=src/desktop_user.rs");
    println!("cargo:rerun-if-changed=src/user_worker.rs");
    println!("cargo:rerun-if-changed=src/chess_ui.rs");
    println!("cargo:rerun-if-changed=userspace.ld");
    println!("cargo:rerun-if-changed=src/font8x16.bin");
}

fn build_user(
    rustc: &str,
    manifest: &str,
    out: &Path,
    crate_name: &str,
    source: &str,
    output: &str,
) {
    let output = out.join(output);
    let status = Command::new(rustc)
        .args([
            "--edition=2021",
            &format!("--crate-name={crate_name}"),
            "--crate-type=bin",
            "--target=x86_64-unknown-none",
            "-C",
            "panic=abort",
            "-C",
            "relocation-model=static",
            "-C",
            "code-model=large",
            "-C",
            "no-redzone=yes",
            "-C",
            "opt-level=2",
            "-C",
            "debuginfo=0",
            "-C",
            &format!("link-arg=-T{manifest}/userspace.ld"),
            "-C",
            "link-arg=-static",
            "-C",
            "link-arg=-no-pie",
            "-C",
            "link-arg=--build-id=none",
            "-C",
            "link-arg=-zmax-page-size=0x1000",
            "-o",
            output.to_str().expect("OUT_DIR path"),
            &format!("{manifest}/{source}"),
        ])
        .status()
        .unwrap_or_else(|_| panic!("failed to run rustc for {crate_name}"));
    if !status.success() {
        panic!("{crate_name} compilation failed");
    }
}
