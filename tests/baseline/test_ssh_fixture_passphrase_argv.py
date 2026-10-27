import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
FIXTURE_SCRIPT = ROOT / "tests" / "integration" / "ssh-sftp" / "run-local.sh"


def encrypted_keygen_invocation(script):
    lines = script.splitlines()
    end = next(
        index
        for index, line in enumerate(lines)
        if "ssh-keygen" in line and "mrw-fixture-encrypted" in line
    )
    start = end
    while start and lines[start - 1].rstrip().endswith("\\"):
        start -= 1
    while lines[end].rstrip().endswith("\\"):
        end += 1
    return "\n".join(lines[start : end + 1])


def assert_passphrase_not_in_ssh_keygen_argv(invocation):
    argv = invocation[invocation.index("ssh-keygen") :]
    if "$fixture_passphrase" in argv or "-N" in argv:
        raise AssertionError("fixture passphrase option must not appear in ssh-keygen argv")


class SshFixturePassphraseArgvTests(unittest.TestCase):
    def test_encrypted_key_passphrase_uses_askpass_file_not_ssh_keygen_argv(self):
        script = FIXTURE_SCRIPT.read_text()
        invocation = encrypted_keygen_invocation(script)

        assert_passphrase_not_in_ssh_keygen_argv(invocation)
        self.assertIn('MRW_FIXTURE_KEY_PASSPHRASE_FILE="$fixture_passphrase_file"', invocation)
        self.assertIn('SSH_ASKPASS="$fixture_dir/ssh-askpass"', invocation)
        self.assertIn('SSH_ASKPASS_REQUIRE=force', invocation)
        self.assertIn('printf \'%s\\n\' "$fixture_passphrase" >"$fixture_passphrase_file"', script)
        self.assertIn('chmod 600 "$fixture_passphrase_file"', script)
        self.assertIn('cat "$MRW_FIXTURE_KEY_PASSPHRASE_FILE"', script)

    def test_rejects_the_previous_passphrase_argv_shape(self):
        unsafe_invocation = 'ssh-keygen -N "$fixture_passphrase" -f "$fixture_dir/encrypted_key"'

        with self.assertRaisesRegex(AssertionError, "must not appear"):
            assert_passphrase_not_in_ssh_keygen_argv(unsafe_invocation)


if __name__ == "__main__":
    unittest.main()
