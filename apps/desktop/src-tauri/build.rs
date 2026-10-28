use std::{env, fs, path::PathBuf};

fn verify_fixed_openssl() {
    let target = env::var("TARGET").expect("Cargo must set TARGET");
    if !target.ends_with("-apple-darwin") {
        return;
    }

    assert!(
        env::var_os("CARGO_FEATURE_FIXED_OPENSSL_SOURCE").is_some(),
        "macOS builds require the fixed-openssl-source feature"
    );

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let repo_root = manifest_dir.ancestors().nth(3).expect("repository root");
    let expected_prefix = repo_root
        .join("target/openssl-source-3.5.9")
        .join(&target)
        .join("prefix");
    let openssl_dir = PathBuf::from(
        env::var_os("OPENSSL_DIR")
            .expect("build macOS products through scripts/build-fixed-openssl.sh"),
    );
    assert_eq!(
        openssl_dir, expected_prefix,
        "macOS OpenSSL must come from the freshly built pinned prefix"
    );
    assert_eq!(
        env::var("OPENSSL_STATIC").as_deref(),
        Ok("1"),
        "macOS product builds must statically link the pinned OpenSSL"
    );

    let target_prefix = target.to_ascii_uppercase().replace('-', "_");
    let assert_scoped_clear = |name: &str| {
        for scoped_name in [
            format!("{target_prefix}_{name}"),
            format!("{name}_{target}"),
            format!("{name}_{}", target.replace('-', "_")),
            format!("{name}_{target_prefix}"),
        ] {
            println!("cargo:rerun-if-env-changed={scoped_name}");
            assert!(
                env::var_os(&scoped_name).is_none(),
                "clear target-specific {name} before building"
            );
        }
    };
    for name in [
        "OPENSSL_LIB_DIR",
        "OPENSSL_INCLUDE_DIR",
        "OPENSSL_LIBS",
        "OPENSSL_NO_VENDOR",
        "OPENSSL_CONFIG_DIR",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
        assert_scoped_clear(name);
        assert!(
            env::var_os(name).is_none(),
            "clear {name} and target-specific OpenSSL overrides before building"
        );
    }
    println!("cargo:rerun-if-env-changed=OPENSSL_DIR");
    assert_scoped_clear("OPENSSL_DIR");
    println!("cargo:rerun-if-env-changed=OPENSSL_STATIC");
    assert_scoped_clear("OPENSSL_STATIC");

    let metadata = fs::read_to_string(openssl_dir.join("mrw-openssl-source.txt"))
        .expect("pinned OpenSSL source metadata is missing");
    let expected_configure = match target.as_str() {
        "aarch64-apple-darwin" => "darwin64-arm64-cc",
        "x86_64-apple-darwin" => "darwin64-x86_64-cc",
        _ => unreachable!("unsupported macOS target: {target}"),
    };
    assert!(metadata.contains("version=3.5.9\n"));
    assert!(metadata
        .contains("sha256=603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a\n"));
    assert!(metadata.contains(&format!("target={target}\n")));
    assert!(metadata.contains(&format!(
        "configure={expected_configure},no-shared,no-module,no-tests,no-comp,no-zlib,no-zlib-dynamic\n"
    )));

    let metadata_value = |key: &str| {
        metadata
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("pinned OpenSSL metadata is missing {key}"))
    };
    for (name, key) in [
        ("SDKROOT", "macos_sdk_path"),
        ("MACOSX_DEPLOYMENT_TARGET", "macos_deployment_target"),
        ("CC", "cc"),
        ("AR", "ar"),
        ("RANLIB", "ranlib"),
        ("PERL", "perl"),
        ("HASHBANGPERL", "hashbangperl"),
        ("CROSS_COMPILE", "cross_compile"),
        ("CFLAGS", "cflags"),
        ("CXXFLAGS", "cxxflags"),
        ("CPPFLAGS", "cppflags"),
        ("LDFLAGS", "ldflags"),
        ("LDLIBS", "ldlibs"),
        ("RCFLAGS", "rcflags"),
        ("CPATH", "cpath"),
        ("C_INCLUDE_PATH", "c_include_path"),
        ("CPLUS_INCLUDE_PATH", "cplus_include_path"),
        ("OBJC_INCLUDE_PATH", "objc_include_path"),
        ("OBJCPLUS_INCLUDE_PATH", "objcplus_include_path"),
        ("LIBRARY_PATH", "library_path"),
    ] {
        println!("cargo:rerun-if-env-changed={name}");
        assert_scoped_clear(name);
        let actual = env::var(name).unwrap_or_default();
        assert_eq!(
            actual,
            metadata_value(key),
            "{name} must match the pinned OpenSSL build environment"
        );
    }
    for name in [
        "CXX",
        "CPP",
        "LD",
        "AS",
        "KERNEL_BITS",
        "NM",
        "ARFLAGS",
        "ASFLAGS",
        "CPPDEFINES",
        "CPPINCLUDES",
        "MT",
        "MTFLAGS",
        "OBJCOPY",
        "RC",
        "RM",
        "WINDRES",
        "OPENSSL_LOCAL_CONFIG_DIR",
        "BUILDFILE",
        "CONFIGURE_CHECKER_WARN",
        "PERL5LIB",
        "PERL5OPT",
        "PERLLIB",
        "__CNF_CPPDEFINES",
        "__CNF_CPPINCLUDES",
        "__CNF_CPPFLAGS",
        "__CNF_CFLAGS",
        "__CNF_CXXFLAGS",
        "__CNF_LDFLAGS",
        "__CNF_LDLIBS",
        "CONFIGURE_DEBUG_BUILDINFO",
        "CONFIGURE_DEBUG_VARIABLE_EXPAND",
        "CONFIGURE_DEBUG_TOKENIZE",
        "CONFIGURE_EXTRA_CHECKS",
        "CONFIGURE_INSIST",
        "BUILDFILE_DEBUG_DEPENDS",
        "BUILDFILE_DEBUG_RULES",
        "MAKEFLAGS",
        "MFLAGS",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
        assert_scoped_clear(name);
        assert!(env::var_os(name).is_none(), "clear {name} before building");
    }
    let header = fs::read_to_string(openssl_dir.join("include/openssl/opensslv.h"))
        .expect("pinned OpenSSL version header is missing");
    assert!(header.contains("OPENSSL_VERSION_TEXT \"OpenSSL 3.5.9 "));
    for library in ["libssl.a", "libcrypto.a"] {
        assert!(
            openssl_dir.join("lib").join(library).is_file(),
            "pinned OpenSSL archive is missing: {library}"
        );
    }
}

fn main() {
    verify_fixed_openssl();
    tauri_build::build()
}
