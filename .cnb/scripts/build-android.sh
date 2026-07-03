#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"

release_tag="${RELEASE_TAG:-android-$(git rev-parse --short HEAD)}"
require_signing="${RELEASE_REQUIRE_SIGNING:-true}"
android_target="${ANDROID_TARGET:-aarch64}"
keystore_path="android-signing/release.p12"
keypass_check_path="android-signing/keypass-check.p12"
signed_dir="src-tauri/gen/android/app/build/outputs/apk/signed"
release_dir="cnb-release"
build_tools="$ANDROID_HOME/build-tools/35.0.0"

clean_android_intermediates() {
  rm -rf \
    src-tauri/gen/android/app/src/main/jniLibs \
    src-tauri/gen/android/app/build/intermediates \
    src-tauri/gen/android/app/build/tmp
}

echo "Node: $(node --version)"
echo "npm: $(npm --version)"
echo "Rust: $(rustc --version)"
echo "Android SDK: $ANDROID_HOME"
echo "Release tag: $release_tag"
echo "Android target: $android_target"

npm ci

if [ ! -d src-tauri/gen/android ]; then
  npx tauri android init --ci
else
  echo "Android project already initialized."
fi

# Tauri/Gradle can duplicate jniLibs when all ABIs are built in one split-per-ABI
# pass. Build the release target explicitly and clean generated JNI folders before
# each pass so CNB releases stay reproducible.
clean_android_intermediates
npx tauri android build --ci --apk --aab --target "$android_target"
clean_android_intermediates
npx tauri android build --ci --debug --apk --target "$android_target"

mkdir -p android-signing "$signed_dir" "$release_dir"

has_signing_secrets=true
for name in ANDROID_KEYSTORE_BASE64 ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS; do
  if [ -z "${!name:-}" ]; then
    has_signing_secrets=false
  fi
done

if [ "$has_signing_secrets" = true ]; then
  keystore_password="$ANDROID_KEYSTORE_PASSWORD"
  key_alias="$ANDROID_KEY_ALIAS"
  key_password="${ANDROID_KEY_PASSWORD:-$keystore_password}"

  printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 -d > "$keystore_path"

  if ! keytool -list \
    -storetype PKCS12 \
    -keystore "$keystore_path" \
    -storepass "$keystore_password" \
    -alias "$key_alias" >/dev/null 2>&1; then
    echo "Android signing preflight failed: release.p12 cannot be opened with ANDROID_KEYSTORE_PASSWORD, or ANDROID_KEY_ALIAS does not exist." >&2
    exit 1
  fi

  if ! keytool -importkeystore \
    -srckeystore "$keystore_path" \
    -srcstoretype PKCS12 \
    -srcstorepass "$keystore_password" \
    -srcalias "$key_alias" \
    -srckeypass "$key_password" \
    -destkeystore "$keypass_check_path" \
    -deststoretype PKCS12 \
    -deststorepass "android-signing-check" \
    -destkeypass "android-signing-check" \
    -noprompt >/dev/null 2>&1; then
    echo "Android signing preflight failed: private key password is wrong for the configured alias." >&2
    echo "If the key password equals the keystore password, leave ANDROID_KEY_PASSWORD empty." >&2
    exit 1
  fi
  rm -f "$keypass_check_path"

  while IFS= read -r apk; do
    base="$(basename "$apk" .apk)"
    signed="$signed_dir/${base%-unsigned}-signed.apk"
    aligned="android-signing/${base}-aligned.apk"
    "$build_tools/zipalign" -p -f 4 "$apk" "$aligned"
    "$build_tools/apksigner" sign \
      --ks "$keystore_path" \
      --ks-pass "pass:$keystore_password" \
      --ks-key-alias "$key_alias" \
      --key-pass "pass:$key_password" \
      --out "$signed" \
      "$aligned"
    "$build_tools/apksigner" verify --verbose "$signed"
  done < <(find src-tauri/gen/android/app/build/outputs -type f -name "*release-unsigned.apk")
else
  if [ "$require_signing" = true ]; then
    echo "Missing Android signing secrets. Import ANDROID_KEYSTORE_BASE64, ANDROID_KEYSTORE_PASSWORD, ANDROID_KEY_ALIAS, and optionally ANDROID_KEY_PASSWORD from the CNB secret vault." >&2
    exit 1
  fi
  echo "Android signing secrets are absent; keeping unsigned release APKs because RELEASE_REQUIRE_SIGNING is not true."
fi

find src-tauri/gen/android/app/build/outputs -type f \
  \( -name "*release-signed.apk" -o -name "*debug*.apk" -o -name "*.aab" \) \
  -print -exec cp {} "$release_dir"/ \;

if [ "$require_signing" != true ]; then
  find src-tauri/gen/android/app/build/outputs -type f -name "*release-unsigned.apk" -print -exec cp {} "$release_dir"/ \;
fi

cat > "$release_dir/RELEASE_NOTES.md" <<EOF
# ZhiMeng Android Build

- Source commit: $(git rev-parse --short HEAD)
- Release tag: $release_tag
- Android target: $android_target
- Signing required: $require_signing
- Signed release APKs are generated when CNB signing secrets are available.
EOF

echo "Collected CNB release files:"
ls -lah "$release_dir"
test "$(find "$release_dir" -type f \( -name "*.apk" -o -name "*.aab" \) | wc -l)" -gt 0
