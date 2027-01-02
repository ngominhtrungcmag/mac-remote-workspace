#!/bin/bash
set -euo pipefail

# Disposable loopback fixture for Rust SSH trust, PTY, diagnostics and local forwarding.

if [[ "$(/usr/bin/id -u)" == "0" ]]; then
    printf '%s\n' 'Run this fixture as an unprivileged user; sudo is not supported.' >&2
    exit 2
fi

task_tmp_root="${TMPDIR%/}"
if [[ -z "$task_tmp_root" || ! -d "$task_tmp_root" || -L "$task_tmp_root" || ! -O "$task_tmp_root" ]]; then
    task_tmp_root="/tmp"
fi

for tool in ssh-keygen ssh-keyscan ssh-agent ssh-add sftp nc /usr/sbin/sshd cargo python3; do
    command -v "$tool" >/dev/null || {
        printf 'Missing fixture prerequisite: %s\n' "$tool" >&2
        exit 2
    }
done

script_dir="$(cd "$(dirname "$0")" && pwd)"
fixture_dir="$(mktemp -d "$task_tmp_root/mrw-native-ssh-fixture.XXXXXX")"
sshd_pid=''
jump_pid=''
agent_pid=''
echo_server_pid=''
askpass_service=''
askpass_account=''

cleanup() {
    if [[ -n "$askpass_service" ]]; then
        cleanup_askpass_canary || true
    fi
    if [[ -n "$echo_server_pid" ]]; then
        kill "$echo_server_pid" >/dev/null 2>&1 || true
        wait "$echo_server_pid" >/dev/null 2>&1 || true
    fi
    if [[ -n "$agent_pid" ]]; then
        kill "$agent_pid" >/dev/null 2>&1 || true
        wait "$agent_pid" >/dev/null 2>&1 || true
    fi
    if [[ -n "$jump_pid" ]]; then
        kill "$jump_pid" >/dev/null 2>&1 || true
        wait "$jump_pid" >/dev/null 2>&1 || true
    fi
    if [[ -n "$sshd_pid" ]]; then
        kill "$sshd_pid" >/dev/null 2>&1 || true
        wait "$sshd_pid" >/dev/null 2>&1 || true
    fi
    if [[ -d "$fixture_dir" && ! -L "$fixture_dir" && -O "$fixture_dir" ]]; then
        rm -rf -- "$fixture_dir"
    fi
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

chmod 700 "$fixture_dir"

# Generate host keys: valid server host key, plus an unrelated mismatched key
ssh-keygen -q -t ed25519 -N '' -C mrw-fixture-host -f "$fixture_dir/host_key" >/dev/null 2>&1
ssh-keygen -q -t ed25519 -N '' -C mrw-wrong-host -f "$fixture_dir/wrong_host_key" >/dev/null 2>&1

# Generate client auth key
ssh-keygen -q -t ed25519 -N '' -C mrw-fixture-agent -f "$fixture_dir/agent_key" >/dev/null 2>&1
cp "$fixture_dir/agent_key.pub" "$fixture_dir/authorized_keys"
chmod 600 "$fixture_dir/authorized_keys"

# TC-006: passphrase-protected client key + Keychain canary for askpass auth.
# These values belong only to this disposable run and are deleted by cleanup.
enc_key_passphrase="mrw-fixture-$(python3 -c 'import secrets; print(secrets.token_urlsafe(18))')"
ssh-keygen -q -t ed25519 -N "$enc_key_passphrase" -C mrw-fixture-enc-agent -f "$fixture_dir/enc_agent_key" >/dev/null 2>&1
cat "$fixture_dir/enc_agent_key.pub" >>"$fixture_dir/authorized_keys"

askpass_service="com.macremoteworkspace.tests.credentials"
askpass_account="$(python3 -c 'import uuid; print(str(uuid.uuid4()).lower())')"
/usr/bin/security add-generic-password -s "$askpass_service" -a "$askpass_account" -w "$enc_key_passphrase" -U >/dev/null 2>&1

cleanup_askpass_canary() {
    /usr/bin/security delete-generic-password -s "$askpass_service" -a "$askpass_account" >/dev/null 2>&1 || true
}

# Set up ephemeral ssh-agent
agent_sock="$fixture_dir/agent.sock"
ssh-agent -D -a "$agent_sock" >/dev/null 2>&1 &
agent_pid=$!

for _ in {1..30}; do
    [[ -S "$agent_sock" ]] && break
    sleep 0.05
done
SSH_AUTH_SOCK="$agent_sock" ssh-add "$fixture_dir/agent_key" >/dev/null 2>&1

# Pick random available loopback port
fixture_port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
target_port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
jump_port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
[[ "$jump_port" != "$fixture_port" && "$jump_port" != "$target_port" ]]
fixture_user="$(/usr/bin/id -un)"

python3 -c '
import socketserver, sys

class EchoHandler(socketserver.BaseRequestHandler):
    def handle(self):
        while True:
            data = self.request.recv(4096)
            if not data:
                return
            self.request.sendall(data)

class EchoServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

EchoServer(("127.0.0.1", int(sys.argv[1])), EchoHandler).serve_forever()
' "$target_port" >/dev/null 2>&1 &
echo_server_pid=$!

cat >"$fixture_dir/sshd_config" <<EOF
Port $fixture_port
ListenAddress 127.0.0.1
HostKey $fixture_dir/host_key
PidFile $fixture_dir/sshd.pid
AuthorizedKeysFile $fixture_dir/authorized_keys
AllowUsers $fixture_user
# The fixture stores its generated authorized_keys below the disposable
# TMPDIR. macOS commonly maps /tmp to /private/tmp, whose parent permissions
# fail sshd StrictModes even though the fixture directory itself is 0700. The
# fixture has no persistent credentials, so disable this filesystem ownership
# check while retaining explicit key-only authentication below.
StrictModes no
PubkeyAuthentication yes
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
PermitRootLogin no
PermitTTY yes
AllowTcpForwarding local
X11Forwarding no
Subsystem sftp /usr/libexec/sftp-server
PrintMotd no
UseDNS no
PerSourcePenaltyExemptList 127.0.0.1
LogLevel DEBUG3
EOF
chmod 600 "$fixture_dir/sshd_config"

/usr/sbin/sshd -t -f "$fixture_dir/sshd_config"
/usr/sbin/sshd -D -e -f "$fixture_dir/sshd_config" >"$fixture_dir/sshd.log" 2>&1 &
sshd_pid=$!

/usr/sbin/sshd -t -f "$fixture_dir/sshd_config" -p "$jump_port" \
    -h "$fixture_dir/wrong_host_key" -o "PidFile=$fixture_dir/jump.pid"
/usr/sbin/sshd -D -e -f "$fixture_dir/sshd_config" -p "$jump_port" \
    -h "$fixture_dir/wrong_host_key" -o "PidFile=$fixture_dir/jump.pid" >"$fixture_dir/jump.log" 2>&1 &
jump_pid=$!
for _ in {1..50}; do
    if nc -z 127.0.0.1 "$jump_port" >/dev/null 2>&1; then break; fi
    kill -0 "$jump_pid"
    sleep 0.1
done
nc -z 127.0.0.1 "$jump_port"

ready=0
for _ in {1..50}; do
    if nc -z 127.0.0.1 "$fixture_port" >/dev/null 2>&1; then
        ready=1
        break
    fi
    if ! kill -0 "$sshd_pid" >/dev/null 2>&1; then
        printf '%s\n' 'Loopback sshd exited before becoming ready; fixture stopped.' >&2
        exit 1
    fi
    sleep 0.1
done

if [[ "$ready" != "1" ]]; then
    printf '%s\n' 'Loopback sshd did not become ready.' >&2
    exit 1
fi

echo_ready=0
for _ in {1..50}; do
    if nc -z 127.0.0.1 "$target_port" >/dev/null 2>&1; then
        echo_ready=1
        break
    fi
    if ! kill -0 "$echo_server_pid" >/dev/null 2>&1; then
        printf '%s\n' 'Loopback echo server exited before becoming ready; fixture stopped.' >&2
        exit 1
    fi
    sleep 0.1
done

if [[ "$echo_ready" != "1" ]]; then
    printf '%s\n' 'Loopback echo server did not become ready.' >&2
    exit 1
fi

# Prepare known_hosts files
# 1. Trusted known_hosts: correct host key from server
ssh-keyscan -p "$fixture_port" 127.0.0.1 >"$fixture_dir/known_hosts" 2>/dev/null
# 2. Wrong known_hosts: mismatched host key
wrong_pub="$(cat "$fixture_dir/wrong_host_key.pub")"
wrong_key_type="${wrong_pub%% *}"
wrong_key_b64="$(echo "$wrong_pub" | awk '{print $2}')"
echo "[127.0.0.1]:$fixture_port $wrong_key_type $wrong_key_b64" >"$fixture_dir/wrong_known_hosts"
# 3. Empty known_hosts
touch "$fixture_dir/empty_known_hosts"

# Exercise the OpenSSH SFTP protocol independently of the Rust client. The
# fixture uses generated keys and a temporary directory only, and cleanup above
# removes all artifacts after the run. This gives the release gate direct
# evidence for basic SFTP verbs and the protocol's collision semantics.
run_sftp_cli_fixture() {
    local smoke_dir="$fixture_dir/sftp-smoke-$(python3 -c 'import uuid; print(uuid.uuid4().hex[:8])')"
    local smoke_name="${smoke_dir##*/}"
    local unicode_name='café ü file.txt'
    local local_source="$fixture_dir/local-$unicode_name"
    local local_download="$fixture_dir/download-$unicode_name"
    local renamed_remote="$smoke_dir/renamed-$unicode_name"
    local collision_remote="$smoke_dir/collision.txt"
    local collision_source="$fixture_dir/collision-source.txt"
    local collision_before="$fixture_dir/collision-before.txt"
    local collision_after="$fixture_dir/collision-after.txt"
    local batch="$fixture_dir/sftp-smoke.batch"
    local listing="$fixture_dir/sftp-smoke.listing"

    printf '%s\n' 'unicode payload' >"$local_source"
    printf '%s\n' 'first writer' >"$collision_before"
    printf '%s\n' 'second writer' >"$collision_source"

    # Keep SSH options explicit so the fixture cannot consult a user's global
    # config or known_hosts file. Authentication is agent-backed.
    local -a sftp_opts=(
        -q -oBatchMode=yes -oIdentitiesOnly=no
        -oStrictHostKeyChecking=yes
        -oUserKnownHostsFile="$fixture_dir/known_hosts"
        -oGlobalKnownHostsFile=/dev/null
        -oIdentityAgent="$agent_sock"
        -P "$fixture_port"
    )

    {
        printf 'mkdir "%s"\n' "$smoke_dir"
        printf 'put "%s" "%s/%s"\n' "$local_source" "$smoke_dir" "$unicode_name"
        printf 'ls -1 "%s"\n' "$smoke_dir"
        printf 'get "%s/%s" "%s"\n' "$smoke_dir" "$unicode_name" "$local_download"
        printf 'rename "%s/%s" "%s"\n' "$smoke_dir" "$unicode_name" "${smoke_dir}/renamed-$unicode_name"
        printf 'mkdir "%s/empty"\n' "$smoke_dir"
        printf 'rm "%s"\n' "$renamed_remote"
        printf 'rmdir "%s/empty"\n' "$smoke_dir"
    } >"$batch"

    SSH_AUTH_SOCK="$agent_sock" sftp "${sftp_opts[@]}" -b "$batch" \
        "$fixture_user@127.0.0.1" >"$listing"
    grep -F -- "$unicode_name" "$listing" >/dev/null || {
        printf '%s\n' 'SFTP fixture listing did not contain the Unicode filename.' >&2
        return 1
    }
    cmp -s "$local_source" "$local_download" || {
        printf '%s\n' 'SFTP fixture download did not preserve the uploaded bytes.' >&2
        return 1
    }
    [[ ! -e "$smoke_dir/$unicode_name" && ! -e "$renamed_remote" && -d "$smoke_dir" ]] || {
        printf '%s\n' 'SFTP fixture cleanup commands did not leave the expected directory state.' >&2
        return 1
    }

    # OpenSSH sftp protocol v3 has no atomic create-with-no-replace operation.
    # A second put therefore overwrites an existing path. Capture this as
    # explicit fixture evidence instead of treating it as safe no-clobber.
    printf 'put "%s" "%s/collision.txt"\n' \
        "$collision_before" "$smoke_dir" >"$batch"
    SSH_AUTH_SOCK="$agent_sock" sftp "${sftp_opts[@]}" -b "$batch" \
        "$fixture_user@127.0.0.1" >/dev/null
    printf 'put "%s" "%s/collision.txt"\nget "%s/collision.txt" "%s"\n' \
        "$collision_source" "$smoke_dir" "$smoke_dir" "$collision_after" >"$batch"
    SSH_AUTH_SOCK="$agent_sock" sftp "${sftp_opts[@]}" -b "$batch" \
        "$fixture_user@127.0.0.1" >/dev/null
    if cmp -s "$collision_before" "$collision_after"; then
        printf '%s\n' 'SFTP_FIXTURE_NO_CLOBBER=UNEXPECTED (server preserved destination)' >&2
        return 1
    fi
    cmp -s "$collision_source" "$collision_after" || {
        printf '%s\n' 'SFTP fixture collision result was neither complete writer payload.' >&2
        return 1
    }
    printf '%s\n' 'SFTP_FIXTURE_NO_CLOBBER=UNAVAILABLE (OpenSSH sftp put overwrote an existing path; app staging/link policy must enforce no-clobber)' >&2

    # Two simultaneous puts make the server-side race observable. The final
    # file must be one complete payload, while the protocol provides no
    # no-replace guarantee. Payloads are distinct and small enough for CI.
    local race_a="$fixture_dir/race-a.bin"
    local race_b="$fixture_dir/race-b.bin"
    local race_remote="$smoke_dir/race.bin"
    python3 - "$race_a" "$race_b" <<'PY'
from pathlib import Path
import sys
Path(sys.argv[1]).write_bytes(b"A" * (4 * 1024 * 1024))
Path(sys.argv[2]).write_bytes(b"B" * (4 * 1024 * 1024))
PY
    local race_batch_a="$fixture_dir/sftp-race-a.batch"
    local race_batch_b="$fixture_dir/sftp-race-b.batch"
    printf 'put "%s" "%s/race.bin"\n' "$race_a" "$smoke_dir" >"$race_batch_a"
    printf 'put "%s" "%s/race.bin"\n' "$race_b" "$smoke_dir" >"$race_batch_b"
    (SSH_AUTH_SOCK="$agent_sock" sftp "${sftp_opts[@]}" -b "$race_batch_a" \
        "$fixture_user@127.0.0.1" >"$fixture_dir/sftp-race-a.log" 2>&1) &
    local race_pid_a=$!
    (SSH_AUTH_SOCK="$agent_sock" sftp "${sftp_opts[@]}" -b "$race_batch_b" \
        "$fixture_user@127.0.0.1" >"$fixture_dir/sftp-race-b.log" 2>&1) &
    local race_pid_b=$!
    wait "$race_pid_a"
    wait "$race_pid_b"
    if cmp -s "$race_a" "$race_remote" || cmp -s "$race_b" "$race_remote"; then
        printf '%s\n' 'SFTP_FIXTURE_RACE=LAST_WRITER_WINS (both concurrent puts completed, no CAS/no-replace primitive).' >&2
    else
        # The protocol also permits an interrupted or interleaved destination.
        # Keep this as evidence of the unsafe race instead of making the
        # disposable fixture flaky across OpenSSH server versions.
        printf '%s\n' 'SFTP_FIXTURE_RACE=TORN_WRITE (concurrent puts produced bytes from neither complete writer; no CAS/no-replace primitive).' >&2
    fi

    # Remove race and collision artifacts through SFTP as part of the exercise.
    printf 'rm "%s/race.bin"\nrm "%s/collision.txt"\nrmdir "%s"\n' \
        "$smoke_dir" "$smoke_dir" "$smoke_dir" >"$batch"
    SSH_AUTH_SOCK="$agent_sock" sftp "${sftp_opts[@]}" -b "$batch" \
        "$fixture_user@127.0.0.1" >/dev/null
}

run_sftp_cli_fixture

echo "Running Rust SSH trust, PTY, diagnostics, tunnel and SFTP tests on loopback..."
# All reviewed-upload stages stay in this disposable root. Serial native
# tests avoid competing sshd startups and make stage-cleanup checks isolated.
TMPDIR="$fixture_dir" \
MRW_RUST_TEST_ECHO_PORT="$target_port" \
MRW_RUST_TEST_SSH_PORT="$fixture_port" \
MRW_RUST_TEST_JUMP_PORT="$jump_port" \
MRW_RUST_TEST_SSH_USER="$fixture_user" \
SSH_AUTH_SOCK="$agent_sock" \
cargo test --locked --package workspace-core --lib tests::loopback_ -- --ignored --nocapture --test-threads=1

MRW_RUST_TEST_SSH_PORT="$fixture_port" \
cargo test --locked --package workspace-desktop loopback_first_trust_requires_review_and_reprobes_before_connect -- --ignored
