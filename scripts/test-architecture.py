#!/usr/bin/env python3
"""Positive/negative architecture fixtures and compiler-backed lint policy tests."""
from copy import deepcopy
import importlib.util
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest

MODULE_PATH = Path(__file__).with_name("check-architecture.py")
SPEC = importlib.util.spec_from_file_location("architecture", MODULE_PATH)
architecture = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = architecture
SPEC.loader.exec_module(architecture)


class GraphTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.baseline = architecture.metadata(architecture.ROOT)

    def setUp(self):
        self.data = deepcopy(self.baseline)

    def package(self, name):
        return next(package for package in self.data["packages"] if package["name"] == name)

    def local(self, name, **overrides):
        return {"name": name, "kind": None, "target": None, "source": None,
                "path": str(architecture.ROOT / architecture.CRATES[name]),
                "features": [], "uses_default_features": True, "optional": False, **overrides}

    def check(self):
        return architecture.graph_errors(architecture.ROOT, self.data)

    def test_production_graph_and_alias_of_legal_edge(self):
        self.assertEqual(self.check(), [])
        native = next(dep for dep in self.package(architecture.DESKTOP)["dependencies"]
                      if dep["name"] == architecture.CORE)
        native["rename"] = "shared_policy"
        self.assertEqual(self.check(), [])

    def test_core_dependency_on_desktop_rejected_even_aliased_dev_target(self):
        self.package(architecture.CORE)["dependencies"].append(
            self.local(architecture.DESKTOP, rename="hidden_ui", kind="dev", target="cfg(windows)"))
        violations = self.check()
        self.assertTrue(any("hidden_ui" in error and architecture.DESKTOP in error for error in violations), violations)

    def test_helper_cannot_depend_on_core_or_desktop(self):
        self.package(architecture.HELPER)["dependencies"].extend([
            self.local(architecture.CORE, kind="build"), self.local(architecture.DESKTOP)])
        errors = self.check()
        self.assertEqual(sum("unreviewed dependency" in error for error in errors), 2, errors)

    def test_core_cannot_use_gpui_or_new_native_feature(self):
        gpui = next(dep for dep in self.package(architecture.DESKTOP)["dependencies"] if dep["name"] == "gpui")
        self.package(architecture.CORE)["dependencies"].append(deepcopy(gpui))
        native = next(dep for dep in self.package(architecture.CORE)["dependencies"] if dep["name"] == "windows-sys")
        native["features"].append("Win32_System_Registry")
        errors = self.check()
        self.assertEqual(sum("unreviewed dependency" in error for error in errors), 2, errors)

    def test_xml_parser_is_limited_to_core_normal_dependency(self):
        parser = next(dep for dep in self.package(architecture.CORE)["dependencies"]
                      if dep["name"] == "roxmltree")
        self.assertEqual(self.check(), [])
        # The same locked parser is not automatically allowed directly in UI
        # or helper layers, with new requested features or under a different kind.
        self.package(architecture.DESKTOP)["dependencies"].append(deepcopy(parser))
        self.package(architecture.HELPER)["dependencies"].append(deepcopy(parser))
        parser["features"].append("positions")
        errors = self.check()
        self.assertEqual(sum("unreviewed dependency roxmltree" in error for error in errors), 3, errors)
        parser["features"].clear()
        parser["kind"] = "build"
        self.assertTrue(any("workspace-core" in error and "unreviewed dependency roxmltree" in error
                            for error in self.check()))

    def test_wrong_source_for_approved_crate_and_wrong_helper_path_are_rejected(self):
        dependency = next(dep for dep in self.package(architecture.CORE)["dependencies"] if dep["name"] == "sha2")
        dependency["source"] = "git+https://example.test/sha"
        local = next(dep for dep in self.package(architecture.DESKTOP)["dependencies"] if dep["name"] == architecture.CORE)
        local["path"] = str(architecture.ROOT / architecture.CRATES[architecture.HELPER])
        errors = self.check()
        self.assertTrue(any("unreviewed dependency source" in error for error in errors), errors)
        self.assertTrue(any("reviewed local crate" in error for error in errors), errors)


class PolicyFileTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        paths = ["Cargo.toml", *(f"{path}/Cargo.toml" for path in architecture.CRATES.values()),
                 *architecture.ENTITLEMENTS]
        for path in paths:
            dest = self.root / path
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(architecture.ROOT / path, dest)

    def test_inherited_compiler_lints_and_reviewed_entitlements_pass(self):
        self.assertEqual(architecture.manifest_errors(self.root), [])
        self.assertEqual(architecture.entitlement_errors(self.root), [])

    def test_workspace_lint_or_member_override_rejected(self):
        manifest = self.root / "Cargo.toml"
        manifest.write_text(manifest.read_text(encoding="utf-8").replace('unsafe_code = "deny"', 'unsafe_code = "allow"'), encoding="utf-8")
        member = self.root / architecture.CRATES[architecture.DESKTOP] / "Cargo.toml"
        member.write_text(member.read_text(encoding="utf-8").replace('workspace = true\n\n[dependencies]', 'workspace = false\n\n[dependencies]'), encoding="utf-8")
        self.assertEqual(len(architecture.manifest_errors(self.root)), 2)

    def test_entitlement_broadening_or_new_file_rejected(self):
        (self.root / "scripts/RdpAudio.entitlements").write_bytes(plistlib.dumps({"com.apple.security.device.audio-input": True, "com.apple.security.get-task-allow": True}))
        (self.root / "scripts/extra.entitlements").write_bytes(plistlib.dumps({}))
        self.assertEqual(len(architecture.entitlement_errors(self.root)), 2)


class AttributeTests(unittest.TestCase):
    def test_actual_reviewed_exceptions_and_comments_strings_ignored(self):
        self.assertEqual(architecture.rust_attribute_errors(architecture.ROOT), [])
        source = '''//! Do not use #[allow(unsafe_code)].
/// String and raw string examples are data, not attributes.
const NORMAL: &str = "#[warn(unsafe_code)]";
const RAW: &str = r##"#![allow(unsafe_code)]"##;
/* #[allow(warnings)] /* nested */ */
#[allow(clippy::too_many_arguments)]
fn safe() {}
'''
        self.assertEqual(architecture.attribute_errors("view.rs", source), [])

    def test_inline_nested_and_blanket_downgrades_rejected(self):
        for directive in ["#[allow(unsafe_code)]", "#![expect(unsafe_code)]", "#[warn(unsafe_code)]",
                          '#[cfg_attr(unix, allow(unsafe_code))]', '#[r#allow(r#unsafe_code)]',
                          "#![allow(warnings)]", "#[allow(clippy::all)]", "#[expect(unsafe_op_in_unsafe_fn)]"]:
            with self.subTest(directive=directive):
                self.assertTrue(architecture.attribute_errors("unreviewed.rs", directive + "\nfn x() {}"))

    def test_reviewed_scope_cannot_move_or_duplicate(self):
        rule = architecture.outer("test-only reason", "fn native(")
        valid = '#[allow(unsafe_code, reason = "test-only reason")]\nfn native() {}'
        self.assertEqual(architecture.attribute_errors("test.rs", valid, [rule]), [])
        self.assertTrue(architecture.attribute_errors("test.rs", valid.replace("native", "other"), [rule]))
        self.assertTrue(architecture.attribute_errors("test.rs", valid + "\n" + valid, [rule]))
        self.assertTrue(architecture.attribute_errors("test.rs", "fn native() {}", [rule]))


class CompilerLintTests(unittest.TestCase):
    def compile_only(self, text):
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp) / "fixture.rs"
            source.write_text(text, encoding="utf-8")
            return subprocess.run(
                ["rustc", "--crate-name", "architecture_fixture", "--edition=2024", "--crate-type=lib",
                 "--emit=metadata", "-Dunsafe-code", "-o", str(Path(temp) / "fixture.rmeta"), str(source)],
                capture_output=True,
            )

    def test_real_dependency_free_draft_scope_fixture(self):
        # Compile and run the exact pure policy module from desktop, avoiding
        # GPUI/native dependencies. The full Cargo test exercises integration.
        source = architecture.ROOT / "crates/workspace-desktop/src/ai_ui/draft_scope.rs"
        with tempfile.TemporaryDirectory() as directory:
            wrapper = Path(directory) / "scope.rs"
            wrapper.write_text(f'#[path = r#"{source.as_posix()}"#] mod draft_scope;\n',
                               encoding="utf-8")
            binary = Path(directory) / ("scope-test.exe" if sys.platform == "win32" else "scope-test")
            subprocess.run(["rustc", "--edition=2024", "--test", "-Dunsafe-code",
                            str(wrapper), "-o", str(binary)], check=True)
            subprocess.run([str(binary)], check=True)

    def test_compiler_rejects_unsafe_outside_reviewed_scope(self):
        # Compile metadata only; no fixture executable is produced or run.
        reviewed = '#[allow(unsafe_code)]\nmod native { pub unsafe fn owned_boundary() {} }\n'
        self.assertEqual(self.compile_only(reviewed).returncode, 0)
        rejected = self.compile_only(reviewed + "pub unsafe fn ui_bypass() {}")
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn(b"unsafe", rejected.stderr)


if __name__ == "__main__":
    unittest.main()
