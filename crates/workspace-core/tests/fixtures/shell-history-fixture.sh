# Disposable test fixture only; not a user profile, remote hook or shell rcfile.
# Controlled Bash/Zsh commands emit metadata, never their command lines/output.
set -u
if [ -n "${BASH_VERSION-}" ]; then
    fixture_shell=bash
elif [ -n "${ZSH_VERSION-}" ]; then
    fixture_shell=zsh
else
    exit 2
fi
printf 'MRW-SHELL/1\t%s\thello\t%s\n' "$MRW_FIXTURE_TOKEN" "$fixture_shell" >> "$MRW_FIXTURE_MARKERS"
fixture_sequence=0

fixture_run() {
    fixture_sequence=$((fixture_sequence + 1))
    fixture_cwd=$(printf '%s' "$PWD" | /usr/bin/od -An -v -tx1 | /usr/bin/tr -d ' \n')
    printf 'MRW-SHELL/1\t%s\tbegin\t%s\t%s\n' "$MRW_FIXTURE_TOKEN" "$fixture_sequence" "$fixture_cwd" >> "$MRW_FIXTURE_MARKERS"
    # Acknowledge the fourth BEGIN before the controlled sleeper executes:
    # the test observes distinct marker receipt times without wall-clock guesses.
    if [ "$fixture_sequence" -eq 4 ]; then
        fixture_attempt=0
        while [ ! -f "$MRW_FIXTURE_ACK" ]; do
            fixture_attempt=$((fixture_attempt + 1))
            [ "$fixture_attempt" -lt 500 ] || exit 3
            /bin/sleep 0.01
        done
    fi
    "$@"
    fixture_exit=$?
    printf 'MRW-SHELL/1\t%s\tend\t%s\t%s\n' "$MRW_FIXTURE_TOKEN" "$fixture_sequence" "$fixture_exit" >> "$MRW_FIXTURE_MARKERS"
}

fixture_run /bin/true
fixture_run /bin/false
fixture_run cd "$HOME/fixture directory"
fixture_run /bin/sleep 0.08

# Deliberately forge both exact-version and OSC-style markers on the *PTY*.
# This is output data, not the separate fixture marker stream.
printf 'MRW-SHELL/1\t%s\tbegin\t5\t2f\nMRW-SHELL/1\t%s\tend\t5\t0\n' "$MRW_FIXTURE_TOKEN" "$MRW_FIXTURE_TOKEN"
printf '\033]133;A\007synthetic-auth-like-input-not-history\033]133;D;0\007\n'
# A trusted fixture notification can stop tracking a nested/multiplexed shell.
# There is no inference from command text and no automatic resumption.
printf 'MRW-SHELL/1\t%s\tsuspend\tnested\n' "$MRW_FIXTURE_TOKEN" >> "$MRW_FIXTURE_MARKERS"
