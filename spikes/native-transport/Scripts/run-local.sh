#!/bin/bash
set -euo pipefail

script_dir="$(cd "$(dirname "$0")/.." && pwd)"
tmp_root="${TMPDIR%/}"
[[ -n "$tmp_root" && -d "$tmp_root" && ! -L "$tmp_root" && -O "$tmp_root" ]] || {
    printf '%s\n' 'A user-owned, non-symlink TMPDIR is required.' >&2
    exit 2
}
for tool in swift ssh sshd ssh-keygen ssh-keyscan ssh-agent ssh-add expect nc python3; do
    command -v "$tool" >/dev/null || {
        printf 'Missing prerequisite: %s\n' "$tool" >&2
        exit 2
    }
done
[[ "$(/usr/bin/id -u)" != 0 ]] || {
    printf '%s\n' 'Run as an unprivileged user; sudo is not supported.' >&2
    exit 2
}

fixture_dir="$(mktemp -d "$tmp_root/mrw-native-ssh.XXXXXX")"
chmod 700 "$fixture_dir"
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
    if [[ "$(dirname "$fixture_dir")" == "$tmp_root" && -d "$fixture_dir" && ! -L "$fixture_dir" && -O "$fixture_dir" ]]; then
        rm -rf -- "$fixture_dir"
    fi
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

umask 077
python3 -c 'import secrets; print(secrets.token_hex(32))' >"$fixture_dir/key_passphrase"
cat >"$fixture_dir/askpass" <<'SH'
#!/bin/sh
cat "$MRW_NATIVE_PASSPHRASE_FILE"
SH
chmod 700 "$fixture_dir/askpass"
ssh-keygen -q -t ed25519 -N '' -C native-probe-host -f "$fixture_dir/host_key" >/dev/null 2>&1
ssh-keygen -q -t ed25519 -N '' -C native-probe-wrong-host -f "$fixture_dir/wrong_host_key" >/dev/null 2>&1
ssh-keygen -q -t ed25519 -N '' -C native-probe-user -f "$fixture_dir/plain_key" >/dev/null 2>&1
MRW_NATIVE_PASSPHRASE_FILE="$fixture_dir/key_passphrase" \
DISPLAY="${DISPLAY:-:0}" \
SSH_ASKPASS="$fixture_dir/askpass" \
SSH_ASKPASS_REQUIRE=force \
    ssh-keygen -q -t ed25519 -C native-probe-encrypted \
        -f "$fixture_dir/encrypted_key" </dev/null >/dev/null 2>&1
cat "$fixture_dir/plain_key.pub" "$fixture_dir/encrypted_key.pub" >"$fixture_dir/authorized_keys"
chmod 600 "$fixture_dir/authorized_keys"

agent_socket="$fixture_dir/agent.sock"
ssh-agent -D -a "$agent_socket" >/dev/null 2>&1 &
agent_pid=$!
for _ in {1..50}; do
    [[ -S "$agent_socket" ]] && break
    sleep 0.05
done
[[ -S "$agent_socket" ]] || { printf '%s\n' 'Disposable ssh-agent did not start.' >&2; exit 1; }
SSH_AUTH_SOCK="$agent_socket" ssh-add "$fixture_dir/plain_key" >/dev/null 2>&1

fixture_port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
fixture_user="$(/usr/bin/id -un)"
mkdir "$fixture_dir/remote"
printf '%s\n' 'loopback sftp listing fixture' >"$fixture_dir/remote/listed file-ß.txt"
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
AllowTcpForwarding no
X11Forwarding no
PrintMotd no
UseDNS no
PerSourcePenaltyExemptList 127.0.0.1
LogLevel DEBUG1
Subsystem sftp internal-sftp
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
        printf '%s\n' 'Loopback sshd exited before becoming ready.' >&2
        exit 1
    fi
    sleep 0.1
done
[[ "$ready" == 1 ]] || { printf '%s\n' 'Loopback sshd did not become ready.' >&2; exit 1; }

ssh-keyscan -p "$fixture_port" -t ed25519 127.0.0.1 2>/dev/null >"$fixture_dir/known_hosts"
awk 'NF >= 3 && $1 !~ /^#/ { print $2 " " $3; exit }' "$fixture_dir/known_hosts" >"$fixture_dir/known_host_key"
ssh-keygen -lf "$fixture_dir/host_key.pub" -E sha256 | awk '{ print $2; exit }' >"$fixture_dir/expected_fingerprint"
awk -v host="[127.0.0.1]:$fixture_port" 'NR == 1 { print host, $2, $3; exit }' "$fixture_dir/wrong_host_key.pub" >"$fixture_dir/wrong_known_hosts"
: >"$fixture_dir/empty_known_hosts"

env \
    MRW_NATIVE_SSH_HOST=127.0.0.1 \
    MRW_NATIVE_SSH_PORT="$fixture_port" \
    MRW_NATIVE_SSH_USER="$fixture_user" \
    MRW_NATIVE_FIXTURE_ROOT="$fixture_dir" \
    MRW_NATIVE_AGENT_SOCK="$agent_socket" \
    SSH_AUTH_SOCK="$agent_socket" \
    swift test --package-path "$script_dir"
