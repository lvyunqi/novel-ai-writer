#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"

release_tag="${RELEASE_TAG:-android-$(git rev-parse --short HEAD)}"
require_signing="${RELEASE_REQUIRE_SIGNING:-true}"
android_target="${ANDROID_TARGET:-aarch64}"
keystore_path="android-signing/release.p12"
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

bash .cnb/scripts/configure-gradle-network.sh
bash .cnb/scripts/sync-version-from-tag.sh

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

  printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 -d > "$keystore_path"

  if ! keytool -list \
    -storetype PKCS12 \
    -keystore "$keystore_path" \
    -storepass "$keystore_password" \
    -alias "$key_alias" >/dev/null 2>&1; then
    echo "Android signing preflight failed: release.p12 cannot be opened with ANDROID_KEYSTORE_PASSWORD, or ANDROID_KEY_ALIAS does not exist." >&2
    exit 1
  fi

  key_password_labels=()
  key_password_values=()
  add_key_password_candidate() {
    local label="$1"
    local value="$2"
    local existing
    for existing in "${key_password_values[@]}"; do
      if [ "$existing" = "$value" ]; then
        return
      fi
    done
    key_password_labels+=("$label")
    key_password_values+=("$value")
  }

  if [ -n "${ANDROID_KEY_PASSWORD:-}" ]; then
    add_key_password_candidate "ANDROID_KEY_PASSWORD" "$ANDROID_KEY_PASSWORD"
  fi
  add_key_password_candidate "ANDROID_KEYSTORE_PASSWORD" "$keystore_password"
  add_key_password_candidate "apksigner default key password" "__APKSIGNER_DEFAULT__"

  sign_aligned_apk() {
    local aligned="$1"
    local signed="$2"
    local attempt_log
    local signed_tmp
    local i

    for i in "${!key_password_values[@]}"; do
      attempt_log="android-signing/apksigner-attempt-${i}.log"
      signed_tmp="${signed}.tmp"
      rm -f "$attempt_log" "$signed_tmp"

      echo "Signing $(basename "$signed") with ${key_password_labels[$i]}."
      if [ "${key_password_values[$i]}" = "__APKSIGNER_DEFAULT__" ]; then
        if "$build_tools/apksigner" sign \
          --ks "$keystore_path" \
          --ks-pass "pass:$keystore_password" \
          --ks-key-alias "$key_alias" \
          --out "$signed_tmp" \
          "$aligned" >"$attempt_log" 2>&1; then
          mv "$signed_tmp" "$signed"
          return 0
        fi
      else
        if "$build_tools/apksigner" sign \
          --ks "$keystore_path" \
          --ks-pass "pass:$keystore_password" \
          --ks-key-alias "$key_alias" \
          --key-pass "pass:${key_password_values[$i]}" \
          --out "$signed_tmp" \
          "$aligned" >"$attempt_log" 2>&1; then
          mv "$signed_tmp" "$signed"
          return 0
        fi
      fi
      rm -f "$signed_tmp"
    done

    echo "Android signing failed for $(basename "$aligned"). Tried ANDROID_KEY_PASSWORD, ANDROID_KEYSTORE_PASSWORD, and apksigner default key password without exposing secret values." >&2
    for attempt_log in android-signing/apksigner-attempt-*.log; do
      [ -f "$attempt_log" ] || continue
      echo "--- $attempt_log ---" >&2
      cat "$attempt_log" >&2
    done
    return 1
  }

  while IFS= read -r apk; do
    base="$(basename "$apk" .apk)"
    signed="$signed_dir/${base%-unsigned}-signed.apk"
    aligned="android-signing/${base}-aligned.apk"
    "$build_tools/zipalign" -p -f 4 "$apk" "$aligned"
    sign_aligned_apk "$aligned" "$signed"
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
bash .cnb/scripts/publish-software-update.sh
