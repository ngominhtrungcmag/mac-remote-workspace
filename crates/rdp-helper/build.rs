use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/microphone.m");
    println!("cargo:rerun-if-changed=src/printer.h");
    println!("cargo:rerun-if-changed=src/share.h");
    println!("cargo:rerun-if-changed=src/clipboard.h");
    println!("cargo:rerun-if-changed=src/live.c");
    println!("cargo:rerun-if-changed=build-freerdp.sh");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let ssl = out.join("ssl");
    let prefix = {
        let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            _ => panic!("Unsupported macOS architecture"),
        };
        let status = Command::new("/bin/sh")
            .arg("build-freerdp.sh")
            .arg(&out)
            .arg(&ssl)
            .arg(arch)
            .status()
            .expect("FreeRDP build");
        assert!(
            status.success(),
            "Could not build the pinned FreeRDP engine"
        );
        out.join("prefix")
    };
    cc::Build::new()
        .file("src/microphone.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("rw_microphone");
    cc::Build::new()
        .file("src/live.c")
        .std("c11")
        .include(prefix.join("include/freerdp3"))
        .include(prefix.join("include/winpr3"))
        .include(ssl.join("include"))
        .compile("rw_live");
    // ld64 can resolve -lssl to the adjacent Homebrew dylib even for a
    // rustc static search. Supply explicit archive paths for a standalone app.
    for archive in [
        prefix.join("lib/libfreerdp-client3.a"),
        prefix.join("lib/libfreerdp3.a"),
        prefix.join("lib/libwinpr3.a"),
        ssl.join("lib/libssl.a"),
        ssl.join("lib/libcrypto.a"),
    ] {
        println!("cargo:rustc-link-arg={}", archive.display());
    }
    // Intel WinPR uses Clang's __cpu_model. Link the compiler runtime after
    // the static archives so the linker sees the reference from libwinpr.
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        let output = Command::new("xcrun")
            .args(["clang", "-print-resource-dir"])
            .output()
            .expect("locate Clang runtime");
        assert!(output.status.success(), "cannot locate Clang runtime");
        let resource = String::from_utf8(output.stdout).unwrap();
        println!(
            "cargo:rustc-link-arg={}/lib/darwin/libclang_rt.osx.a",
            resource.trim()
        );
    }
    for framework in [
        "Security",
        "CoreFoundation",
        "CoreServices",
        "SystemConfiguration",
        "Cocoa",
        "CoreAudio",
        "AudioToolbox",
        "AVFoundation",
        "ApplicationServices",
        "VideoToolbox",
        "CoreMedia",
        "CoreVideo",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    println!("cargo:rustc-link-lib=objc");
    println!("cargo:rustc-link-lib=z");
}
