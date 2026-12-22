#!/bin/bash
# Registers a GitHub Actions runner for exlee/inboxctl on Proxima and starts
# it as a LaunchAgent, beside the two RACE runners already there.
#
# Run it ON Proxima, in a shell belonging to a logged-in session of the
# account that owns the runners:
#
#   token="$(gh api -X POST repos/exlee/inboxctl/actions/runners/registration-token --jq .token)"
#   ssh gh-runner@Proxima.local 'bash -s' "$token" < dev/proxima_runner.sh
#
# The token is good for an hour. No sudo: a LaunchAgent belongs to the
# user, and that is the point of it.
#
# A LaunchDaemon is what this used to install, and codesigning cannot work
# under one. A daemon has no user security session, so `security` and
# `codesign` resolve identities against the system keychain search list;
# a keychain the job creates is written to the user domain, which nothing
# in that session reads. `codesign --keychain` does not override it. The
# symptom is `0 identities found` from the search list while the same
# keychain named explicitly reports `1 valid identities found`, and then
# `no identity found` from codesign.
#
# A LaunchAgent runs inside the user's session and gets a real keychain
# domain, which is what every hosted macOS runner has. It also means the
# account must be logged in for the runner to run: see AUTOMATIC LOGIN
# at the bottom.
#
# Runner registrations are per repository for a user account, so the RACE
# runners cannot take inboxctl jobs however their labels match. This one
# carries the same `self-hosted, macOS, ARM64` labels, which is what
# `task ci:setup` points the workflows at.
set -euo pipefail

token="${1:?usage: proxima_runner.sh <registration token>}"
repository="https://github.com/exlee/inboxctl"
name="${RUNNER_NAME:-Proxima-inboxctl}"
dir="$HOME/actions-runner-inboxctl"
sibling="$HOME/actions-runner"

if [[ -f "$dir/.runner" ]]; then
  echo "$dir is already configured:" >&2
  cat "$dir/.runner" >&2
  exit 1
fi

# The runner package the RACE runners use is the one to match; failing a
# sibling, the latest release.
if [[ -x "$sibling/bin/Runner.Listener" ]]; then
  version="$("$sibling/bin/Runner.Listener" --version)"
else
  version="$(curl -fsSL https://api.github.com/repos/actions/runner/releases/latest | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p')"
fi
echo "installing runner $version into $dir"
mkdir -p "$dir"
curl -fsSL -o "$dir/runner.tar.gz" \
  "https://github.com/actions/runner/releases/download/v$version/actions-runner-osx-arm64-$version.tar.gz"
tar -xzf "$dir/runner.tar.gz" -C "$dir"
rm "$dir/runner.tar.gz"

cd "$dir"
./config.sh --unattended \
  --url "$repository" \
  --token "$token" \
  --name "$name" \
  --labels self-hosted,macOS,ARM64 \
  --work _work \
  --replace

# The service starts with a spare PATH; `.path` is what the runner hands
# every job instead. Copied from the RACE runner so both find the same
# Homebrew ruby, magick, gh and the rustup toolchain.
if [[ -f "$sibling/.path" ]]; then
  cp "$sibling/.path" .path
else
  echo "$HOME/.cargo/bin:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" > .path
fi
echo "PATH for jobs: $(cat .path)"

# Without sudo, `svc.sh` writes the plist into ~/Library/LaunchAgents and
# loads it into this session.
./svc.sh install
./svc.sh start
./svc.sh status

echo
echo "keychain domains this runner will sign under:"
echo "  session: $(security list-keychains | tr -d ' "' | tr '\n' ' ')"
echo "  user:    $(security list-keychains -d user | tr -d ' "' | tr '\n' ' ')"
echo
echo "The session list must name a keychain under $HOME. If it says only"
echo "/Library/Keychains/System.keychain, this shell is not in a user"
echo "session either and codesigning will still fail."
echo
cat <<'NOTE'
LOGGING THE ACCOUNT IN

A LaunchAgent runs when its user logs in, so this account has to be logged
in for the runner to exist at all.

FileVault rules out automatic login: the setting is disabled while it is
on, not merely delayed. It also means someone types a password at every
cold boot anyway, and that entry is a login. So the question is which
account opens the disk.

Enable this account for FileVault and open the disk as it, and the runner
comes back with the machine:

  sudo fdesetup list                          # who can open the disk
  sudo fdesetup add -usertoadd <this account>

Failing that, log in as this account at the login window after each boot.

Check the result from a shell in that session, over Screen Sharing or the
console; SSH does not prove it:

  security list-keychains

It must name a keychain under this account's home. Only
/Library/Keychains/System.keychain means there is no user session and
codesigning will fail whatever the keychain holds.
NOTE
