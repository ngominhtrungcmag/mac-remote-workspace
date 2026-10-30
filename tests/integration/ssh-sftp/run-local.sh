#!/bin/bash
set -euo pipefail

if [[ "$(/usr/bin/id -u)" == "0" ]]; then
    printf '%s\n' 'Run this fixture as an unprivileged user; sudo is not supported.' >&2
    exit 2
fi
task_tmp_root="${TMPDIR%/}"
if [[ -z "$task_tmp_root" || ! -d "$task_tmp_root" || -L "$task_tmp_root" || ! -O "$task_tmp_root" ]]; then
    printf '%s\n' 'A user-owned, non-symlink TMPDIR is required for the fixture.' >&2
    exit 2
fi

for tool in cargo ssh-keygen ssh-agent ssh-add python3 nc; do
    command -v "$tool" >/dev/null || {
        printf 'Missing fixture prerequisite: %s\n' "$tool" >&2
        exit 2
    }
done
[[ -x /usr/sbin/sshd ]] || {
    printf '%s\n' 'OpenSSH sshd is unavailable.' >&2
    exit 2
}
repo_root="$(cd "$(dirname "$0")/../../.." && pwd)"
python3_bin="$(command -v python3)"

fixture_dir="$(mktemp -d "$task_tmp_root/mrw-ssh-fixture.XXXXXX")"
sshd_pid=''
agent_pid=''

cleanup() {
    if [[ -n "$agent_pid" ]]; then
        kill "$agent_pid" >/dev/null 2>&1 || true
        wait "$agent_pid" >/dev/null 2>&1 || true
    fi
    if [[ -n "$sshd_pid" ]]; then
        kill "$sshd_pid" >/dev/null 2>&1 || true
        wait "$sshd_pid" >/dev/null 2>&1 || true
    fi
    if [[ "$(dirname "$fixture_dir")" == "$task_tmp_root" && -d "$fixture_dir" && ! -L "$fixture_dir" && -O "$fixture_dir" ]]; then
        rm -rf -- "$fixture_dir"
    fi
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

chmod 700 "$fixture_dir"
publickey_mode_file="$fixture_dir/publickey-mode"
printf '%s\n' 'v1' >"$publickey_mode_file"
chmod 600 "$publickey_mode_file"

fixture_passphrase="mrw-ephemeral-pass-$(python3 -c 'import uuid; print(uuid.uuid4())')"
fixture_passphrase_file="$fixture_dir/key_passphrase"
(umask 077; printf '%s\n' "$fixture_passphrase" >"$fixture_passphrase_file")
chmod 600 "$fixture_passphrase_file"
cat >"$fixture_dir/ssh-askpass" <<'SH'
#!/bin/sh
cat "$MRW_FIXTURE_KEY_PASSPHRASE_FILE"
SH
chmod 700 "$fixture_dir/ssh-askpass"
ssh-keygen -q -t ed25519 -N '' -C mrw-fixture-host -f "$fixture_dir/host_key" >/dev/null 2>&1
ssh-keygen -q -t ecdsa -b 256 -m PEM -N '' -C mrw-fixture-allowed -f "$fixture_dir/allowed_key" >/dev/null 2>&1
ssh-keygen -q -t ecdsa -b 256 -m PEM -N '' -C mrw-fixture-rejected -f "$fixture_dir/rejected_key" >/dev/null 2>&1
MRW_FIXTURE_KEY_PASSPHRASE_FILE="$fixture_passphrase_file" \
DISPLAY="${DISPLAY:-:0}" \
SSH_ASKPASS="$fixture_dir/ssh-askpass" \
SSH_ASKPASS_REQUIRE=force \
    ssh-keygen -q -t ecdsa -b 256 -m PEM -C mrw-fixture-encrypted \
        -f "$fixture_dir/encrypted_key" </dev/null >/dev/null 2>&1
ssh-keygen -q -t ed25519 -N '' -C mrw-fixture-agent -f "$fixture_dir/agent_key" >/dev/null 2>&1
cat "$fixture_dir/allowed_key.pub" "$fixture_dir/encrypted_key.pub" "$fixture_dir/agent_key.pub" >"$fixture_dir/authorized_keys"
chmod 600 "$fixture_dir/authorized_keys"

agent_sock="$fixture_dir/agent.sock"
ssh-agent -D -a "$agent_sock" >/dev/null 2>&1 &
agent_pid=$!
for _ in {1..30}; do
    [[ -S "$agent_sock" ]] && break
    sleep 0.05
done
SSH_AUTH_SOCK="$agent_sock" ssh-add "$fixture_dir/agent_key" >/dev/null 2>&1

fixture_port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
fixture_user="$(/usr/bin/id -un)"
fixture_host_fingerprint="$(ssh-keygen -lf "$fixture_dir/host_key.pub" -E sha256)"
fixture_host_fingerprint="${fixture_host_fingerprint#* }"
fixture_host_fingerprint="${fixture_host_fingerprint%% *}"
cat >"$fixture_dir/sshd_config" <<EOF
Port $fixture_port
ListenAddress 127.0.0.1
HostKey $fixture_dir/host_key
PidFile $fixture_dir/sshd.pid
AuthorizedKeysFile $fixture_dir/authorized_keys
AllowUsers $fixture_user
StrictModes yes
PubkeyAuthentication yes
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
PermitRootLogin no
PermitTTY yes
AllowTcpForwarding local
X11Forwarding no
PrintMotd no
UseDNS no
# Trust-policy tests intentionally close loopback sessions before authentication.
PerSourcePenaltyExemptList 127.0.0.1
LogLevel ERROR
Subsystem sftp internal-sftp
SetEnv MRW_PUBLICKEY_MODE_FILE="$publickey_mode_file"
Subsystem publickey $python3_bin $repo_root/tests/integration/ssh-sftp/publickey-subsystem.py
EOF
chmod 600 "$fixture_dir/sshd_config"
/usr/sbin/sshd -t -f "$fixture_dir/sshd_config"
/usr/sbin/sshd -D -e -f "$fixture_dir/sshd_config" >"$fixture_dir/sshd.log" 2>&1 &
sshd_pid=$!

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

# Confirm the disposable server and generated key pair before isolating ssh2 behavior.
ssh-keyscan -p "$fixture_port" 127.0.0.1 >"$fixture_dir/known_hosts" 2>/dev/null
if ! ssh -F /dev/null -o BatchMode=yes -o IdentitiesOnly=yes \
    -o IdentityAgent=none -o PasswordAuthentication=no \
    -o PreferredAuthentications=publickey -o StrictHostKeyChecking=yes \
    -o GlobalKnownHostsFile=/dev/null \
    -o "UserKnownHostsFile=$fixture_dir/known_hosts" \
    -p "$fixture_port" -i "$fixture_dir/allowed_key" \
    "$fixture_user@127.0.0.1" true >/dev/null 2>&1; then
    printf '%s\n' 'OpenSSH client could not authenticate to the disposable fixture.' >&2
    exit 1
fi

MRW_FIXTURE_ADDR="127.0.0.1:$fixture_port" \
MRW_FIXTURE_USER="$fixture_user" \
MRW_FIXTURE_ALLOWED_KEY="$fixture_dir/allowed_key" \
MRW_FIXTURE_REJECTED_KEY="$fixture_dir/rejected_key" \
MRW_FIXTURE_HOST_FINGERPRINT="$fixture_host_fingerprint" \
MRW_FIXTURE_ENCRYPTED_KEY="$fixture_dir/encrypted_key" \
MRW_FIXTURE_KEY_PASSPHRASE="$fixture_passphrase" \
MRW_FIXTURE_AGENT_SOCK="$agent_sock" \
MRW_FIXTURE_ROOT="$fixture_dir" \
    "$repo_root/scripts/with-fixed-openssl.sh" cargo test \
        --manifest-path "$repo_root/tests/feasibility/Cargo.toml" --locked -- --test-threads=1 --nocapture

MRW_FIXTURE_ADDR="127.0.0.1:$fixture_port" \
MRW_FIXTURE_USER="$fixture_user" \
MRW_FIXTURE_ALLOWED_KEY="$fixture_dir/allowed_key" \
MRW_FIXTURE_REJECTED_KEY="$fixture_dir/rejected_key" \
MRW_FIXTURE_HOST_FINGERPRINT="$fixture_host_fingerprint" \
MRW_FIXTURE_ENCRYPTED_KEY="$fixture_dir/encrypted_key" \
MRW_FIXTURE_KEY_PASSPHRASE="$fixture_passphrase" \
MRW_FIXTURE_AGENT_SOCK="$agent_sock" \
MRW_FIXTURE_ROOT="$fixture_dir" \
    "$repo_root/scripts/with-fixed-openssl.sh" cargo test \
        --manifest-path "$repo_root/apps/desktop/src-tauri/Cargo.toml" --locked -- --test-threads=1 --nocapture
