use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    build_libultrahdr();
    tauri_build::build();
}

fn find_cmake_executable() -> Option<PathBuf> {
    if let Ok(explicit) = env::var("CMAKE") {
        let p = PathBuf::from(&explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    if Command::new("cmake").arg("--version").output().is_ok() {
        return None; // Already in PATH; let the `cmake` crate find it directly.
    }

    #[cfg(windows)]
    {
        // Locate CMake bundled with Visual Studio Build Tools / Visual Studio IDE via vswhere.
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(pf86) = env::var("ProgramFiles(x86)") {
            let vswhere = PathBuf::from(&pf86)
                .join("Microsoft Visual Studio")
                .join("Installer")
                .join("vswhere.exe");
            if vswhere.is_file()
                && let Ok(out) = Command::new(&vswhere)
                    .args(["-all", "-products", "*", "-property", "installationPath"])
                    .output()
                && out.status.success()
            {
                let stdout = String::from_utf8_lossy(&out.stdout);
                for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    candidates.push(
                        PathBuf::from(line)
                            .join("Common7")
                            .join("IDE")
                            .join("CommonExtensions")
                            .join("Microsoft")
                            .join("CMake")
                            .join("CMake")
                            .join("bin")
                            .join("cmake.exe"),
                    );
                }
            }
        }
        if let Ok(pf) = env::var("ProgramFiles") {
            candidates.push(PathBuf::from(pf).join("CMake").join("bin").join("cmake.exe"));
        }
        for cand in candidates {
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    None
}

fn has_nasm() -> bool {
    Command::new("nasm")
        .arg("-v")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn build_libultrahdr() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("third_party").join("libultrahdr");

    println!(
        "cargo:rerun-if-changed={}",
        src_dir.join("CMakeLists.txt").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        src_dir.join("ultrahdr_api.h").display()
    );
    println!("cargo:rerun-if-env-changed=CMAKE");

    if !src_dir.join("CMakeLists.txt").is_file() {
        panic!(
            "Bundled Google libultrahdr sources not found at {}",
            src_dir.display()
        );
    }

    if let Some(cmake_exe) = find_cmake_executable() {
        // `cmake` crate honors the `CMAKE` environment variable.
        // SAFETY: build scripts are single-threaded.
        unsafe {
            env::set_var("CMAKE", &cmake_exe);
        }
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    let mut cfg = cmake::Config::new(&src_dir);
    cfg.profile("Release");
    cfg.define("BUILD_SHARED_LIBS", "OFF");
    cfg.define("UHDR_BUILD_EXAMPLES", "OFF");
    cfg.define("UHDR_BUILD_TESTS", "OFF");
    cfg.define("UHDR_BUILD_BENCHMARK", "OFF");
    cfg.define("UHDR_BUILD_FUZZERS", "OFF");
    cfg.define("UHDR_BUILD_JAVA", "OFF");
    cfg.define("UHDR_ENABLE_INSTALL", "OFF");
    cfg.define("UHDR_BUILD_DEPS", "ON");
    cfg.define("UHDR_WRITE_ISO", "ON");
    cfg.define("UHDR_WRITE_XMP", "ON");

    if target_env == "msvc" {
        // Match Rust's default dynamic CRT (/MD, msvcrt.lib) on Windows MSVC.
        cfg.define("CMAKE_MSVC_RUNTIME_LIBRARY", "MultiThreadedDLL");
        if !has_nasm() {
            cfg.define("UHDR_JPEGTURBO_WITH_SIMD", "OFF");
        }
    }

    let cmake_target = if target_env == "msvc" {
        "uhdr-static"
    } else {
        "uhdr"
    };
    cfg.build_target(cmake_target);

    let dst = cfg.build();

    let link_dirs = [
        dst.join("lib"),
        dst.join("lib64"),
        dst.join("build"),
        dst.join("build").join("Release"),
        dst.join("build").join("Debug"),
        dst.join("build")
            .join("turbojpeg")
            .join("src")
            .join("turbojpeg-build"),
        dst.join("build")
            .join("turbojpeg")
            .join("src")
            .join("turbojpeg-build")
            .join("Release"),
        dst.join("build")
            .join("turbojpeg")
            .join("src")
            .join("turbojpeg-build")
            .join("Debug"),
    ];
    for dir in &link_dirs {
        if Path::new(dir).is_dir() {
            println!("cargo:rustc-link-search=native={}", dir.display());
        }
    }

    if target_env == "msvc" {
        println!("cargo:rustc-link-lib=static=uhdr-static");
        println!("cargo:rustc-link-lib=static=jpeg-static");
    } else {
        println!("cargo:rustc-link-lib=static=uhdr");
        println!("cargo:rustc-link-lib=static=jpeg");
        if target_os == "macos" {
            println!("cargo:rustc-link-lib=c++");
        } else {
            println!("cargo:rustc-link-lib=stdc++");
        }
    }
}
