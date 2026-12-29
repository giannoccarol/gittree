#!/usr/bin/env bash
# Signs GitTree.app, and has Apple check it when the credentials are set.
set -euo pipefail
app="$1"

if [[ -z "${MACOS_CSC_LINK:-}" ]]; then
  # Without a certificate macOS still wants a consistent bundle.
  codesign --force --sign - "$app"
  exit
fi

work="$(mktemp -d)"
keychain="$work/signing.keychain-db"
trap 'security delete-keychain "$keychain" 2>/dev/null || true; rm -rf "$work"' EXIT
password="$(openssl rand -hex 16)"
base64 --decode <<<"$MACOS_CSC_LINK" >"$work/certificate.p12"
security create-keychain -p "$password" "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$work/certificate.p12" -k "$keychain" -P "${MACOS_CSC_KEY_PASSWORD:-}" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null
security list-keychains -d user -s "$keychain" login.keychain-db
identity="$(security find-identity -v -p codesigning "$keychain" | awk '/Developer ID Application/ {print $2; exit}')"
if [[ -z "$identity" ]]; then
  echo "The certificate holds no Developer ID Application identity." >&2
  exit 1
fi
codesign --force --options runtime --timestamp --keychain "$keychain" --sign "$identity" "$app"

if [[ -n "${APPLE_API_KEY:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ]]; then
  key="$APPLE_API_KEY"
  if [[ ! -f "$key" ]]; then
    key="$work/key.p8"
    printf '%s\n' "$APPLE_API_KEY" >"$key"
  fi
  ditto -c -k --keepParent "$app" "$work/app.zip"
  xcrun notarytool submit "$work/app.zip" --key "$key" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER" --wait
  xcrun stapler staple "$app"
fi
