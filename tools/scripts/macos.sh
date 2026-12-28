#!/usr/bin/env bash
# Build Signed And Notarized macOS Installers With cargo-packager, Then Check The Result.
#
#   macos.sh <folder of the DMGs> <packaging command>...
#
# Without credentials it packages unsigned and succeeds. Some credentials without the others are an error.
# The packaging command signs with APPLE_SIGNING_IDENTITY and the hardened runtime. cargo-packager also
# notarizes and staples the app, but not the DMG around it, and it only warns when a credential is missing.
set -euo pipefail

# === Credentials === #

folder=$1
shift
names=(APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_SIGNING_IDENTITY APPLE_API_KEY APPLE_API_ISSUER APPLE_API_PRIVATE_KEY)
missing=()
for name in "${names[@]}"; do
  [ -n "${!name:-}" ] || missing+=("$name")
done
if [ "${#missing[@]}" -eq "${#names[@]}" ]; then
  echo "macOS signing is off: this job has no credentials."
  unset "${names[@]}"
  exec "$@"
fi
if [ "${#missing[@]}" -gt 0 ]; then
  echo "macOS signing misses ${missing[*]}" >&2
  exit 1
fi

work=$(mktemp -d)
mounted=
cleanup() {
  [ -z "$mounted" ] || hdiutil detach -quiet "$mounted" || true
  rm -rf "$work"
}
trap cleanup EXIT
(umask 077 && printf %s "$APPLE_API_PRIVATE_KEY" | base64 --decode > "$work/key.p8")
export APPLE_API_KEY_PATH="$work/key.p8"
unset APPLE_API_PRIVATE_KEY APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID APPLE_KEYCHAIN_PROFILE

# === Packaging === #

"$@"

# === Notarization And Checks === #

notary=(--key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER")
found=
for image in "$folder"/*.dmg; do
  [ -f "$image" ] || continue
  found=1
  xcrun notarytool submit "$image" "${notary[@]}" --wait --output-format json > "$work/result.json"
  if [ "$(plutil -extract status raw -o - "$work/result.json")" != Accepted ]; then
    xcrun notarytool log "$(plutil -extract id raw -o - "$work/result.json")" "${notary[@]}" >&2 || true
    echo "Apple refused to notarize $image" >&2
    exit 1
  fi
  xcrun stapler staple "$image"
  xcrun stapler validate "$image"
  codesign --verify --strict "$image"
  spctl --assess --type open --context context:primary-signature "$image"

  mounted="$work/image"
  mkdir "$mounted"
  # An Image That Shows a License Asks to Accept It First, Which `-quiet` Would Refuse.
  PAGER=cat hdiutil attach -nobrowse -readonly -mountpoint "$mounted" "$image" <<< Y > /dev/null
  for app in "$mounted"/*.app; do
    codesign --verify --deep --strict "$app"
    xcrun stapler validate "$app"
    spctl --assess --type execute "$app"
  done
  hdiutil detach -quiet "$mounted"
  rmdir "$mounted"
  mounted=
  echo "signed $image"
done
if [ -z "$found" ]; then
  echo "no DMG in $folder" >&2
  exit 1
fi
