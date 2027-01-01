//! Builds the whisper.cpp source fetched by `./dev setup` as a static library.
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(cmd: &mut Command) {
    let status = cmd.status().unwrap_or_else(|e| panic!("{cmd:?}: {e}. CMake is required"));
    assert!(status.success(), "couldn’t build whisper.cpp: {cmd:?}");
}

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("whisper");
    let source = here.join("../../../.dev/src/whisper.cpp");
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("whisper");
    println!("cargo:rerun-if-changed=whisper");
    println!("cargo:rerun-if-changed={}", source.join("CMakeLists.txt").display());
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    assert!(source.join("CMakeLists.txt").is_file(), "run ./dev setup first");

    // CMake fails if the project folder was moved or copied, because it remembers the old path. Start over
    let old = std::fs::read_to_string(out.join("CMakeCache.txt")).unwrap_or_default();
    if !old.is_empty() && !old.contains(&format!("CMAKE_HOME_DIRECTORY:INTERNAL={}\n", here.display())) { std::fs::remove_dir_all(&out).unwrap(); }

    // Never write to the source folder. `./dev setup` would see it as changed and download it again
    run(Command::new("cmake").arg("-S").arg(&here).arg("-B").arg(&out).arg("-DCMAKE_BUILD_TYPE=Release")
        .arg(format!("-DWHISPER_SOURCE={}", source.canonicalize().unwrap().display()))
        // Do not tune for this Mac's CPU. An app built on a new Mac would crash on an older one with an unknown instruction.
        // Use only what every Apple silicon Mac (M1 and later) supports. The GPU does most of the work, so speed is the same
        .args(["-DGGML_NATIVE=OFF", "-DGGML_CPU_ARM_ARCH=armv8.4-a+dotprod+fp16"])
        // Keep source paths, which include this Mac's user name, out of the program
        .args(["C", "CXX"].map(|lang| format!("-DCMAKE_{lang}_FLAGS=\"-ffile-prefix-map={}=.\"", here.join("../../..").canonicalize().unwrap().display())))
        // Target the oldest macOS the app supports, not the version of this Mac
        .arg(format!("-DCMAKE_OSX_DEPLOYMENT_TARGET={}", std::env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "15.4".into()))));
    run(Command::new("cmake").arg("--build").arg(&out).args(["--parallel", "8", "--target", "ytwhisper"]));

    println!("cargo:rustc-link-search=native={}", out.join("lib").display());
    for lib in ["ytwhisper", "whisper", "ggml", "ggml-metal", "ggml-blas", "ggml-cpu", "ggml-base"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    println!("cargo:rustc-link-lib=c++");
    for framework in ["Foundation", "Metal", "MetalKit", "Accelerate"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
