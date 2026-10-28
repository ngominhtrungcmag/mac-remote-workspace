import os
import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
WRAPPER = ROOT / "scripts" / "with-fixed-openssl.sh"
CONFIGURE_OVERRIDES = (
    "AR",
    "ARFLAGS",
    "AS",
    "ASFLAGS",
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "CC",
    "CFLAGS",
    "CPP",
    "CPPFLAGS",
    "CPPDEFINES",
    "CPPINCLUDES",
    "CROSS_COMPILE",
    "CXX",
    "CXXFLAGS",
    "HASHBANGPERL",
    "KERNEL_BITS",
    "LIBRARY_PATH",
    "LD",
    "LDLIBS",
    "LDFLAGS",
    "MT",
    "MTFLAGS",
    "NM",
    "OBJC_INCLUDE_PATH",
    "OBJCPLUS_INCLUDE_PATH",
    "OBJCOPY",
    "OPENSSL_LOCAL_CONFIG_DIR",
    "PERL",
    "PERL5LIB",
    "PERL5OPT",
    "PERLLIB",
    "RANLIB",
    "RC",
    "RCFLAGS",
    "RM",
    "WINDRES",
    "BUILDFILE",
    "CONFIGURE_CHECKER_WARN",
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
)


def clean_build_environment():
    env = os.environ.copy()
    host = subprocess.check_output(
        ["rustc", "-vV"], cwd=ROOT, text=True
    ).split("host: ", 1)[1].splitlines()[0]
    target_prefix = host.upper().replace("-", "_")
    for name in CONFIGURE_OVERRIDES:
        for candidate in (
            name,
            f"{target_prefix}_{name}",
            f"{name}_{host}",
            f"{name}_{target_prefix}",
        ):
            env.pop(candidate, None)
    for name in (
        "MRW_FIXED_OPENSSL_READY",
        "MRW_OPENSSL_TARGET",
        "OPENSSL_DIR",
        "OPENSSL_STATIC",
        "CARGO_TARGET_DIR",
    ):
        env.pop(name, None)
    return env, host, target_prefix


class FixedOpenSslEnvironmentTests(unittest.TestCase):
    def test_rejects_hostile_configure_environment_before_build(self):
        env, host, target_prefix = clean_build_environment()
        candidates = (
            "CC",
            "CFLAGS",
            "CXXFLAGS",
            "CPPFLAGS",
            "LDFLAGS",
            "LDLIBS",
            "AR",
            "RANLIB",
            "CROSS_COMPILE",
            "CPATH",
            "C_INCLUDE_PATH",
            "CPLUS_INCLUDE_PATH",
            "OBJC_INCLUDE_PATH",
            "OBJCPLUS_INCLUDE_PATH",
            "LIBRARY_PATH",
            "PERL",
            "PERL5OPT",
            "PERL5LIB",
            "HASHBANGPERL",
            "RCFLAGS",
            "RM",
            "OPENSSL_LOCAL_CONFIG_DIR",
            "BUILDFILE",
            "CONFIGURE_CHECKER_WARN",
            "KERNEL_BITS",
            "MAKEFLAGS",
            "__CNF_CFLAGS",
            "CONFIGURE_DEBUG_BUILDINFO",
            "CONFIGURE_INSIST",
            f"{target_prefix}_CFLAGS",
            f"{target_prefix}_C_INCLUDE_PATH",
            f"CPATH_{host}",
            f"LIBRARY_PATH_{target_prefix}",
            f"CFLAGS_{host}",
            f"{target_prefix}_CONFIGURE_CHECKER_WARN",
            f"BUILDFILE_{host}",
            f"{target_prefix}_OPENSSL_LOCAL_CONFIG_DIR",
            f"RM_{target_prefix}",
        )
        for name in candidates:
            with self.subTest(name=name):
                env[name] = "hostile-override-must-not-be-printed"
                result = subprocess.run(
                    [str(WRAPPER), "true"],
                    cwd=ROOT,
                    env=env,
                    text=True,
                    capture_output=True,
                    timeout=10,
                )
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn(name, result.stderr)
                self.assertNotIn("hostile-override-must-not-be-printed", result.stdout + result.stderr)
                env.pop(name)


if __name__ == "__main__":
    unittest.main()
