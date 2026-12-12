#!/usr/bin/env bash
# Makes the Android release signing key (once) and stores it, with its password, as the
# GitHub secrets the release workflows sign with. Run it yourself: it asks for the password
# and never prints it or puts it on a command line.
#
# Usage: packaging/android/setup-signing.sh [keystore path]
# The default path is ~/.android/tsundoku-release.jks. An existing keystore there is reused,
# so this also restores the secrets from a backup.
set -euo pipefail

keystore=${1:-$HOME/.android/tsundoku-release.jks}
alias=tsundoku

for tool in keytool gh base64; do
    command -v "$tool" >/dev/null || { echo "Needs $tool" >&2; exit 1; }
done
gh auth status >/dev/null 2>&1 || { echo "Log in with 'gh auth login' first" >&2; exit 1; }
repo=$(gh repo view --json nameWithOwner -q .nameWithOwner)

read -rsp "Keystore password: " password; echo
if [ ! -e "$keystore" ]; then
    read -rsp "Again: " again; echo
    [ "$password" = "$again" ] || { echo "The passwords differ" >&2; exit 1; }
    [ "${#password}" -ge 6 ] || { echo "Use at least 6 characters" >&2; exit 1; }
fi
export TSUNDOKU_SIGNING_PASSWORD=$password
unset again

if [ -e "$keystore" ]; then
    echo "Using the existing keystore $keystore"
    keytool -list -keystore "$keystore" -storepass:env TSUNDOKU_SIGNING_PASSWORD -alias "$alias" >/dev/null \
        || { echo "Wrong password, or no '$alias' key in $keystore" >&2; exit 1; }
else
    mkdir -p "$(dirname "$keystore")"
    keytool -genkeypair -keystore "$keystore" -storetype PKCS12 -alias "$alias" \
        -keyalg RSA -keysize 4096 -validity 10000 -dname "CN=Tsundoku" \
        -storepass:env TSUNDOKU_SIGNING_PASSWORD -keypass:env TSUNDOKU_SIGNING_PASSWORD
    chmod 600 "$keystore"
    echo "Made $keystore"
fi

echo "Storing the secrets in $repo"
base64 -w0 "$keystore" | gh secret set ANDROID_KEYSTORE_BASE64 --repo "$repo"
printf %s "$password" | gh secret set ANDROID_KEYSTORE_PASSWORD --repo "$repo"
printf %s "$password" | gh secret set ANDROID_KEY_PASSWORD --repo "$repo"
printf %s "$alias" | gh secret set ANDROID_KEY_ALIAS --repo "$repo"
unset password TSUNDOKU_SIGNING_PASSWORD

echo
echo "Done. Back up $keystore and its password somewhere safe: every future"
echo "release must be signed with this key, or it won't install over earlier ones."
