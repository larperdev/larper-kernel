use std::env;
use std::path::PathBuf;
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
    let user_elf = out.join("desktop.elf");
    let rustc = env::var("RUSTC").expect("RUSTC");
    let status = Command::new(rustc)
        .args([
            "--edition=2021",
            "--crate-name=desktop_user",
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
            user_elf.to_str().expect("OUT_DIR path"),
            &format!("{manifest}/src/desktop_user.rs"),
        ])
        .status()
        .expect("failed to run rustc for the userspace desktop");
    if !status.success() {
        panic!("userspace desktop compilation failed");
    }

    println!("cargo:rerun-if-changed=src/desktop_user.rs");
    println!("cargo:rerun-if-changed=userspace.ld");
    println!("cargo:rerun-if-changed=src/font8x16.bin");
}
