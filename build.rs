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
    build_c_app(&manifest, &out);
    build_ipc_app(&manifest, &out);
    build_stockfish(&manifest, &out);
    build_cpp_app(&manifest, &out);
    build_stockfish_search(&manifest, &out);

    println!("cargo:rerun-if-changed=src/desktop_user.rs");
    println!("cargo:rerun-if-changed=src/user_worker.rs");
    println!("cargo:rerun-if-changed=src/chess_ui.rs");
    println!("cargo:rerun-if-changed=src/crt0.s");
    println!("cargo:rerun-if-changed=src/minic.c");
    println!("cargo:rerun-if-changed=src/hello.c");
    println!("cargo:rerun-if-changed=src/ipc.c");
    println!("cargo:rerun-if-changed=src/stockfish_perft.cpp");
    println!("cargo:rerun-if-changed=third_party/stockfish/src/position.cpp");
    println!("cargo:rerun-if-changed=third_party/stockfish/src/position.h");
    println!("cargo:rerun-if-changed=third_party/stockfish/src/movegen.cpp");
    println!("cargo:rerun-if-changed=third_party/stockfish/src/bitboard.cpp");
    println!("cargo:rerun-if-changed=third_party/stockfish/src/attacks.cpp");
    println!("cargo:rerun-if-changed=src/minicpp.cpp");
    println!("cargo:rerun-if-changed=src/stockfish_search.cpp");
    println!("cargo:rerun-if-changed=src/sf_port.cpp");
    println!("cargo:rerun-if-changed=third_party/stockfish/src");
    println!("cargo:rerun-if-changed=src/hello_cpp.cpp");
    println!("cargo:rerun-if-changed=src/cpp_compat.h");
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

fn build_c_app(manifest: &str, out: &Path) {
    let sources = ["src/crt0.s", "src/minic.c", "src/hello.c"];
    let objects = ["crt0.o", "minic.o", "hello.o"];
    for (source, object) in sources.iter().zip(objects.iter()) {
        let status = Command::new("gcc")
            .args([
                "-c",
                "-ffreestanding",
                "-fno-builtin",
                "-fno-stack-protector",
                "-fno-pic",
                "-fno-pie",
                "-fno-asynchronous-unwind-tables",
                "-fno-unwind-tables",
                "-mno-red-zone",
                "-mcmodel=large",
                "-O2",
                "-std=c11",
                "-Wall",
                "-Wextra",
                "-o",
                out.join(object).to_str().expect("OUT_DIR path"),
                &format!("{manifest}/{source}"),
            ])
            .status()
            .expect("failed to run gcc for the C runtime");
        if !status.success() {
            panic!("C compilation failed for {source}");
        }
    }
    let status = Command::new("ld")
        .args([
            "-m",
            "elf_x86_64",
            "-T",
            &format!("{manifest}/userspace.ld"),
            "-static",
            "-nostdlib",
            "-z",
            "max-page-size=0x1000",
            "-o",
            out.join("hello.elf").to_str().expect("OUT_DIR path"),
            out.join("crt0.o").to_str().expect("OUT_DIR path"),
            out.join("minic.o").to_str().expect("OUT_DIR path"),
            out.join("hello.o").to_str().expect("OUT_DIR path"),
        ])
        .status()
        .expect("failed to link the C runtime");
    if !status.success() {
        panic!("C hello-world link failed");
    }
}

fn build_cpp_app(manifest: &str, out: &Path) {
    let sources = ["src/minicpp.cpp", "src/hello_cpp.cpp"];
    let objects = ["minicpp.o", "hello_cpp.o"];
    for (source, object) in sources.iter().zip(objects.iter()) {
        let status = Command::new("g++")
            .args([
                "-c",
                "-fno-builtin",
                "-fno-exceptions",
                "-fno-rtti",
                "-fno-stack-protector",
                "-fno-pic",
                "-fno-pie",
                "-fno-asynchronous-unwind-tables",
                "-fno-unwind-tables",
                "-mno-red-zone",
                "-mcmodel=large",
                "-O2",
                "-std=c++17",
                "-Wall",
                "-Wextra",
                "-o",
                out.join(object).to_str().expect("OUT_DIR path"),
                &format!("{manifest}/{source}"),
            ])
            .status()
            .expect("failed to run g++ for the C++ runtime");
        if !status.success() {
            panic!("C++ compilation failed for {source}");
        }
    }
    let status = Command::new("ld")
        .args([
            "-m",
            "elf_x86_64",
            "-T",
            &format!("{manifest}/userspace.ld"),
            "-static",
            "-nostdlib",
            "-z",
            "max-page-size=0x1000",
            "-o",
            out.join("hello_cpp.elf").to_str().expect("OUT_DIR path"),
            out.join("crt0.o").to_str().expect("OUT_DIR path"),
            out.join("minic.o").to_str().expect("OUT_DIR path"),
            out.join("minicpp.o").to_str().expect("OUT_DIR path"),
            out.join("hello_cpp.o").to_str().expect("OUT_DIR path"),
        ])
        .status()
        .expect("failed to link the C++ runtime");
    if !status.success() {
        panic!("C++ hello-world link failed");
    }
}

fn build_ipc_app(manifest: &str, out: &Path) {
    let status = Command::new("gcc")
        .args([
            "-c",
            "-ffreestanding",
            "-fno-builtin",
            "-fno-stack-protector",
            "-fno-pic",
            "-fno-pie",
            "-fno-asynchronous-unwind-tables",
            "-fno-unwind-tables",
            "-mno-red-zone",
            "-mcmodel=large",
            "-O2",
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-o",
            out.join("ipc.o").to_str().expect("OUT_DIR path"),
            &format!("{manifest}/src/ipc.c"),
        ])
        .status()
        .expect("failed to run gcc for the IPC app");
    if !status.success() {
        panic!("C compilation failed for src/ipc.c");
    }
    let status = Command::new("ld")
        .args([
            "-m",
            "elf_x86_64",
            "-T",
            &format!("{manifest}/userspace.ld"),
            "-static",
            "-nostdlib",
            "-z",
            "max-page-size=0x1000",
            "-o",
            out.join("ipc.elf").to_str().expect("OUT_DIR path"),
            out.join("crt0.o").to_str().expect("OUT_DIR path"),
            out.join("minic.o").to_str().expect("OUT_DIR path"),
            out.join("ipc.o").to_str().expect("OUT_DIR path"),
        ])
        .status()
        .expect("failed to link the IPC app");
    if !status.success() {
        panic!("IPC app link failed");
    }
}

fn build_stockfish_search(manifest: &str, out: &Path) {
    let sources = [
        ("third_party/stockfish/src/position.cpp", "sfs_position.o"),
        ("third_party/stockfish/src/movegen.cpp", "sfs_movegen.o"),
        ("third_party/stockfish/src/bitboard.cpp", "sfs_bitboard.o"),
        ("third_party/stockfish/src/attacks.cpp", "sfs_attacks.o"),
        ("third_party/stockfish/src/search.cpp", "sfs_search.o"),
        ("third_party/stockfish/src/movepick.cpp", "sfs_movepick.o"),
        ("third_party/stockfish/src/tt.cpp", "sfs_tt.o"),
        ("third_party/stockfish/src/timeman.cpp", "sfs_timeman.o"),
        ("third_party/stockfish/src/score.cpp", "sfs_score.o"),
        (
            "third_party/stockfish/src/nnue/nnue_accumulator.cpp",
            "sfs_nnue_accumulator.o",
        ),
        (
            "third_party/stockfish/src/nnue/features/full_threats.cpp",
            "sfs_full_threats.o",
        ),
        (
            "third_party/stockfish/src/nnue/features/k32h3.cpp",
            "sfs_k32h3.o",
        ),
        (
            "third_party/stockfish/src/nnue/features/pp_3wide.cpp",
            "sfs_pp_3wide.o",
        ),
        ("src/sf_network_port.cpp", "sfs_network_port.o"),
        ("src/sf_position_port.cpp", "sfs_position_port.o"),
        ("src/sf_port.cpp", "sfs_port.o"),
        ("src/stockfish_search.cpp", "sfs_main.o"),
    ];
    for (source, object) in sources {
        let status = Command::new("g++")
            .args([
                "-c",
                "-fno-builtin",
                "-fno-exceptions",
                "-fno-rtti",
                "-fno-stack-protector",
                "-fno-pic",
                "-fno-pie",
                "-fno-asynchronous-unwind-tables",
                "-fno-unwind-tables",
                "-mno-red-zone",
                "-mcmodel=large",
                "-O2",
                "-std=c++17",
                "-DLARPER_SF_PORT",
                "-DLARPER_SF_NNUE",
                "-DNDEBUG",
                "-ffunction-sections",
                "-fdata-sections",
                "-Wall",
                "-Wextra",
                "-I",
                &format!("{manifest}/third_party/stockfish/src"),
                "-I",
                &format!("{manifest}/src"),
                "-include",
                &format!("{manifest}/src/cpp_compat.h"),
                "-o",
                out.join(object).to_str().expect("OUT_DIR path"),
                &format!("{manifest}/{source}"),
            ])
            .status()
            .expect("failed to run g++ for the Stockfish search port");
        if !status.success() {
            panic!("Stockfish search compilation failed for {source}");
        }
    }
    let status = Command::new("ld")
        .args([
            "-m",
            "elf_x86_64",
            "-T",
            &format!("{manifest}/userspace.ld"),
            "-static",
            "-nostdlib",
            "-z",
            "max-page-size=0x1000",
            "--gc-sections",
            "-o",
            out.join("stockfish_search.elf")
                .to_str()
                .expect("OUT_DIR path"),
            out.join("crt0.o").to_str().expect("OUT_DIR path"),
            out.join("minic.o").to_str().expect("OUT_DIR path"),
            out.join("minicpp.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_position.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_movegen.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_bitboard.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_attacks.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_search.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_movepick.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_tt.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_timeman.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_score.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_nnue_accumulator.o")
                .to_str()
                .expect("OUT_DIR path"),
            out.join("sfs_full_threats.o")
                .to_str()
                .expect("OUT_DIR path"),
            out.join("sfs_k32h3.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_pp_3wide.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_network_port.o")
                .to_str()
                .expect("OUT_DIR path"),
            out.join("sfs_position_port.o")
                .to_str()
                .expect("OUT_DIR path"),
            out.join("sfs_port.o").to_str().expect("OUT_DIR path"),
            out.join("sfs_main.o").to_str().expect("OUT_DIR path"),
        ])
        .status()
        .expect("failed to link the Stockfish search port");
    if !status.success() {
        panic!("Stockfish search link failed");
    }
}

fn build_stockfish(manifest: &str, out: &Path) {
    let sources = [
        ("third_party/stockfish/src/position.cpp", "sf_position.o"),
        ("third_party/stockfish/src/movegen.cpp", "sf_movegen.o"),
        ("third_party/stockfish/src/bitboard.cpp", "sf_bitboard.o"),
        ("third_party/stockfish/src/attacks.cpp", "sf_attacks.o"),
        ("src/stockfish_perft.cpp", "stockfish_perft.o"),
    ];
    for (source, object) in sources {
        let status = Command::new("g++")
            .args([
                "-c",
                "-fno-builtin",
                "-fno-exceptions",
                "-fno-rtti",
                "-fno-stack-protector",
                "-fno-pic",
                "-fno-pie",
                "-fno-asynchronous-unwind-tables",
                "-fno-unwind-tables",
                "-mno-red-zone",
                "-mcmodel=large",
                "-O2",
                "-std=c++17",
                "-DNDEBUG",
                "-ffunction-sections",
                "-fdata-sections",
                "-Wall",
                "-Wextra",
                "-I",
                &format!("{manifest}/third_party/stockfish/src"),
                "-o",
                out.join(object).to_str().expect("OUT_DIR path"),
                &format!("{manifest}/{source}"),
            ])
            .status()
            .expect("failed to run g++ for Stockfish");
        if !status.success() {
            panic!("Stockfish compilation failed for {source}");
        }
    }
    let status = Command::new("ld")
        .args([
            "-m",
            "elf_x86_64",
            "-T",
            &format!("{manifest}/userspace.ld"),
            "-static",
            "-nostdlib",
            "-z",
            "max-page-size=0x1000",
            "--gc-sections",
            "-o",
            out.join("stockfish.elf").to_str().expect("OUT_DIR path"),
            out.join("crt0.o").to_str().expect("OUT_DIR path"),
            out.join("minic.o").to_str().expect("OUT_DIR path"),
            out.join("minicpp.o").to_str().expect("OUT_DIR path"),
            out.join("sf_position.o").to_str().expect("OUT_DIR path"),
            out.join("sf_movegen.o").to_str().expect("OUT_DIR path"),
            out.join("sf_bitboard.o").to_str().expect("OUT_DIR path"),
            out.join("sf_attacks.o").to_str().expect("OUT_DIR path"),
            out.join("stockfish_perft.o")
                .to_str()
                .expect("OUT_DIR path"),
        ])
        .status()
        .expect("failed to link Stockfish");
    if !status.success() {
        panic!("Stockfish link failed");
    }
}
