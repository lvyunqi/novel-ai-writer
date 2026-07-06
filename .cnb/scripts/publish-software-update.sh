#!/usr/bin/env bash
set -euo pipefail

project="zhimeng"
repo_url="${ZHIMENG_SOFTWARE_REPO_URL:-https://cnb.cool/acmecloud/software}"
repo_username="${ZHIMENG_SOFTWARE_REPO_USERNAME:-cnb}"
repo_branch="${ZHIMENG_SOFTWARE_REPO_BRANCH:-main}"
repo_token="${ZHIMENG_SOFTWARE_REPO_TOKEN:-${CNB_TOKEN:-}}"
release_dir="${ZHIMENG_RELEASE_DIR:-cnb-release}"
channel="${ZHIMENG_UPDATE_CHANNEL:-stable}"
base_url="${ZHIMENG_SOFTWARE_BASE_URL:-https://cnb.cool/acmecloud/software/-/git/raw/${repo_branch}}"
release_tag="${RELEASE_TAG:-${CNB_BRANCH:-}}"

log() {
  printf '[zhimeng-update-publish] %s\n' "$*"
}

fail() {
  printf '[zhimeng-update-publish] ERROR: %s\n' "$*" >&2
  exit 1
}

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || fail "missing required command: $1"
}

if [ -n "${ZHIMENG_SOFTWARE_REPO_TOKEN_FILE:-}" ]; then
  [ -r "$ZHIMENG_SOFTWARE_REPO_TOKEN_FILE" ] || fail "token file is not readable: $ZHIMENG_SOFTWARE_REPO_TOKEN_FILE"
  repo_token="$(tr -d '\r\n' <"$ZHIMENG_SOFTWARE_REPO_TOKEN_FILE")"
fi

require_cmd git
require_cmd node
require_cmd sha256sum
require_cmd stat
require_cmd mktemp

[ -n "$repo_token" ] || fail "software repository token is unavailable"
[ -n "$release_tag" ] || fail "RELEASE_TAG/CNB_BRANCH is empty"

if ! printf '%s' "$release_tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$'; then
  log "skip public update manifest for non-semver tag: $release_tag"
  exit 0
fi

version="${release_tag#v}"
package_version="$(node -p "require('./package.json').version")"
[ "$package_version" = "$version" ] || fail "package.json version $package_version does not match tag $release_tag"
[ -d "$release_dir" ] || fail "release dir does not exist: $release_dir"

project_root="$(pwd)"
artifact_source_dir="${project_root}/$release_dir"
source_count="$(find "$artifact_source_dir" -maxdepth 1 -type f \( -name "*.apk" -o -name "*.aab" -o -name "*.AppImage" -o -name "*.deb" -o -name "*.rpm" -o -name "*.dmg" -o -name "*.exe" -o -name "*.msi" \) | wc -l)"
[ "$source_count" -gt 0 ] || fail "no release artifacts found in $release_dir"

# CNB tag builds may use shallow checkouts. Fetch enough tag/history metadata so
# per-version changelog generation does not fall back to unrelated old commits.
if git -C "$project_root" remote get-url origin >/dev/null 2>&1; then
  git -C "$project_root" fetch --force --tags --prune origin 'refs/tags/*:refs/tags/*' >/dev/null 2>&1 || true
  if [ "$(git -C "$project_root" rev-parse --is-shallow-repository 2>/dev/null || printf false)" = "true" ]; then
    git -C "$project_root" fetch --force --tags --prune --unshallow origin >/dev/null 2>&1 \
      || git -C "$project_root" fetch --force --tags --prune --deepen=200 origin >/dev/null 2>&1 \
      || true
  fi
fi

release_commit="$(git -C "$project_root" rev-parse "${release_tag}^{}" 2>/dev/null || git -C "$project_root" rev-parse HEAD 2>/dev/null || printf unknown)"
previous_tag=""
if [ "$release_commit" != "unknown" ] && git -C "$project_root" rev-parse "${release_commit}^" >/dev/null 2>&1; then
  previous_tag="$(git -C "$project_root" describe --tags --abbrev=0 --match 'v[0-9]*' "${release_commit}^" 2>/dev/null || true)"
fi

tmp_dir="$(mktemp -d)"
askpass="$(mktemp)"
cleanup() {
  rm -rf "$tmp_dir"
  rm -f "$askpass"
}
trap cleanup EXIT

cat >"$askpass" <<'ASKPASS'
#!/usr/bin/env sh
case "$1" in
  *Username*|*username*) printf '%s\n' "${SOFTWARE_REPO_USERNAME:-cnb}" ;;
  *) printf '%s\n' "$SOFTWARE_REPO_TOKEN" ;;
esac
ASKPASS
chmod 0700 "$askpass"

export GIT_ASKPASS="$askpass"
export GIT_TERMINAL_PROMPT=0
export SOFTWARE_REPO_TOKEN="$repo_token"
export SOFTWARE_REPO_USERNAME="$repo_username"

publish_once() {
  local attempt="$1"
  local repo_dir="$tmp_dir/repo-$attempt"

  cd "$project_root"
  log "cloning software repository: $repo_url (attempt $attempt)"
  if ! git -c credential.helper= clone --depth 1 --branch "$repo_branch" "$repo_url" "$repo_dir"; then
    git -c credential.helper= clone "$repo_url" "$repo_dir"
  fi

  cd "$repo_dir"
  git checkout -B "$repo_branch"
  git config user.name "${ZHIMENG_SOFTWARE_GIT_NAME:-ZhiMeng Release Bot}"
  git config user.email "${ZHIMENG_SOFTWARE_GIT_EMAIL:-release-bot@zhimeng.local}"

  cat >.gitattributes <<'ATTRS'
*.apk binary
*.aab binary
*.AppImage binary
*.deb binary
*.rpm binary
*.dmg binary
*.exe binary
*.msi binary
*.sha256 text eol=lf
*.json text eol=lf
ATTRS

  release_path="${project}/releases/${release_tag}"
  version_path="${project}/versions/${release_tag}.json"
  version_index_path="${project}/versions/index.json"
  channel_path="${project}/channels/${channel}.json"
  latest_path="${project}/channels/latest.json"

  mkdir -p "$release_path" "${project}/versions" "${project}/channels"

  find "$artifact_source_dir" -maxdepth 1 -type f \
    \( -name "*.apk" -o -name "*.aab" -o -name "*.AppImage" -o -name "*.deb" -o -name "*.rpm" -o -name "*.dmg" -o -name "*.exe" -o -name "*.msi" \) \
    -print -exec cp {} "$release_path"/ \;

  artifact_count="$(find "$release_path" -maxdepth 1 -type f ! -name "*.sha256" | wc -l)"
  [ "$artifact_count" -gt 0 ] || fail "no release artifacts found in $release_path"

  (
    cd "$release_path"
    for file in *; do
      [ -f "$file" ] || continue
      case "$file" in
        *.sha256) continue ;;
      esac
      sha256sum "$file" >"${file}.sha256"
    done
  )

  commit="$(git -C "$project_root" rev-parse HEAD 2>/dev/null || printf unknown)"
  commit_short="$(git -C "$project_root" rev-parse --short HEAD 2>/dev/null || printf unknown)"
  released_at="$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
  generated_changelog="${ZHIMENG_CHANGELOG:-}"
  if [ -z "$generated_changelog" ]; then
    if [ -n "$previous_tag" ]; then
      generated_changelog="$(git -C "$project_root" log --pretty=format:'%s' "${previous_tag}..${release_commit}" 2>/dev/null | sed '/^[[:space:]]*$/d' | head -n 20 || true)"
    else
      generated_changelog="$(git -C "$project_root" log --pretty=format:'%s' -n 1 "$release_commit" 2>/dev/null | sed '/^[[:space:]]*$/d' || true)"
    fi
  fi
  if [ -z "$generated_changelog" ]; then
    generated_changelog="本次版本包含稳定性与体验优化。"
  fi
  summary="${ZHIMENG_RELEASE_SUMMARY:-$(printf '%s\n' "$generated_changelog" | head -n 1)}"
  base_url="${base_url%/}"

  export ZHIMENG_PROJECT="$project"
  export ZHIMENG_VERSION="$version"
  export ZHIMENG_TAG="$release_tag"
  export ZHIMENG_CHANNEL="$channel"
  export ZHIMENG_RELEASED_AT="$released_at"
  export ZHIMENG_COMMIT="$commit"
  export ZHIMENG_COMMIT_SHORT="$commit_short"
  export ZHIMENG_SUMMARY="$summary"
  export ZHIMENG_CHANGELOG="$generated_changelog"
  export ZHIMENG_RELEASE_PATH="$release_path"
  export ZHIMENG_VERSION_PATH="$version_path"
  export ZHIMENG_VERSION_INDEX_PATH="$version_index_path"
  export ZHIMENG_CHANNEL_PATH="$channel_path"
  export ZHIMENG_LATEST_PATH="$latest_path"
  export ZHIMENG_BASE_URL="$base_url"

  node <<'NODE'
const fs = require('fs');
const path = require('path');
const env = process.env;

function urlFor(pathname) {
  return `${env.ZHIMENG_BASE_URL}/${pathname.split('/').map(encodeURIComponent).join('/')}`;
}

function classify(file) {
  const lower = file.toLowerCase();
  const artifact = {
    name: file,
    filename: file,
    os: 'unknown',
    arch: 'unknown',
    target: 'unknown',
    kind: 'installer',
    path: `${env.ZHIMENG_RELEASE_PATH}/${file}`,
    url: urlFor(`${env.ZHIMENG_RELEASE_PATH}/${file}`),
    checksum_path: `${env.ZHIMENG_RELEASE_PATH}/${file}.sha256`,
    checksum_url: urlFor(`${env.ZHIMENG_RELEASE_PATH}/${file}.sha256`),
    sha256: fs.readFileSync(path.join(env.ZHIMENG_RELEASE_PATH, `${file}.sha256`), 'utf8').trim().split(/\s+/)[0],
    size_bytes: fs.statSync(path.join(env.ZHIMENG_RELEASE_PATH, file)).size,
    install_hint: ''
  };

  if (lower.endsWith('.apk')) {
    artifact.os = 'android';
    artifact.kind = lower.includes('debug') ? 'debug-apk' : 'apk';
    artifact.arch = lower.includes('arm64') || lower.includes('aarch64') ? 'arm64' : lower.includes('arm-') ? 'arm' : lower.includes('x86_64') ? 'x86_64' : 'unknown';
    artifact.target = `android-${artifact.arch}`;
    artifact.install_hint = '下载 APK 后在 Android 设备上安装。';
  } else if (lower.endsWith('.aab')) {
    artifact.os = 'android';
    artifact.kind = 'aab';
    artifact.arch = lower.includes('arm64') || lower.includes('aarch64') ? 'arm64' : lower.includes('arm-') ? 'arm' : lower.includes('x86_64') ? 'x86_64' : 'unknown';
    artifact.target = `android-${artifact.arch}`;
    artifact.install_hint = 'AAB 适合应用商店分发，手机侧通常请选择 APK。';
  } else if (lower.endsWith('.appimage') || lower.endsWith('.deb') || lower.endsWith('.rpm')) {
    artifact.os = 'linux';
    artifact.arch = lower.includes('aarch64') || lower.includes('arm64') ? 'arm64' : lower.includes('x86_64') || lower.includes('amd64') ? 'x86_64' : 'unknown';
    artifact.kind = lower.endsWith('.appimage') ? 'appimage' : lower.endsWith('.deb') ? 'deb' : 'rpm';
    artifact.target = `linux-${artifact.arch}`;
    artifact.install_hint = artifact.kind === 'appimage' ? '下载后添加可执行权限运行。' : '使用系统包管理器安装。';
  } else if (lower.endsWith('.exe') || lower.endsWith('.msi')) {
    artifact.os = 'windows';
    artifact.arch = lower.includes('arm64') || lower.includes('aarch64') ? 'arm64' : 'x64';
    artifact.kind = lower.endsWith('.msi') ? 'msi' : 'setup-exe';
    artifact.target = `windows-${artifact.arch}`;
    artifact.install_hint = '下载安装包后运行安装。';
  } else if (lower.endsWith('.dmg')) {
    artifact.os = 'macos';
    artifact.arch = lower.includes('aarch64') || lower.includes('arm64') ? 'arm64' : 'x64';
    artifact.kind = 'dmg';
    artifact.target = `macos-${artifact.arch}`;
    artifact.install_hint = '下载 DMG 后拖入 Applications。';
  }

  artifact.name = `${artifact.os}-${artifact.arch}-${artifact.kind}`;
  return artifact;
}

const files = fs.readdirSync(env.ZHIMENG_RELEASE_PATH)
  .filter((file) => !file.endsWith('.sha256'))
  .sort();
const artifacts = files.map(classify);
const rawChangelog = env.ZHIMENG_CHANGELOG
  ? env.ZHIMENG_CHANGELOG.split(/\r?\n/).map((line) => line.trim()).filter(Boolean)
  : [env.ZHIMENG_SUMMARY];
const seenChanges = new Set();
const changelog = rawChangelog.filter((line) => {
  if (!line || line === env.ZHIMENG_SUMMARY || seenChanges.has(line)) return false;
  seenChanges.add(line);
  return true;
});
const manifest = {
  schema_version: 1,
  project: env.ZHIMENG_PROJECT,
  product_name: '织梦',
  version: env.ZHIMENG_VERSION,
  tag: env.ZHIMENG_TAG,
  channel: env.ZHIMENG_CHANNEL,
  released_at: env.ZHIMENG_RELEASED_AT,
  commit: env.ZHIMENG_COMMIT,
  commit_short: env.ZHIMENG_COMMIT_SHORT,
  title: `织梦 ${env.ZHIMENG_TAG}`,
  summary: env.ZHIMENG_SUMMARY,
  changelog,
  requires_restart: true,
  artifacts,
  integrity: { hash: 'sha256', signed: false, signature_url: null }
};
const channel = {
  schema_version: 1,
  project: env.ZHIMENG_PROJECT,
  product_name: '织梦',
  channel: env.ZHIMENG_CHANNEL,
  latest_version: env.ZHIMENG_VERSION,
  latest_tag: env.ZHIMENG_TAG,
  updated_at: env.ZHIMENG_RELEASED_AT,
  manifest_path: env.ZHIMENG_VERSION_PATH,
  manifest_url: urlFor(env.ZHIMENG_VERSION_PATH),
  artifact_count: artifacts.length
};
const historyEntry = {
  version: manifest.version,
  tag: manifest.tag,
  released_at: manifest.released_at,
  title: manifest.title,
  summary: manifest.summary,
  changelog: manifest.changelog,
  requires_restart: manifest.requires_restart,
  commit_short: manifest.commit_short
};
let index = { schema_version: 1, project: env.ZHIMENG_PROJECT, channel: env.ZHIMENG_CHANNEL, updated_at: env.ZHIMENG_RELEASED_AT, versions: [] };
if (fs.existsSync(env.ZHIMENG_VERSION_INDEX_PATH)) {
  try {
    const old = JSON.parse(fs.readFileSync(env.ZHIMENG_VERSION_INDEX_PATH, 'utf8'));
    if (Array.isArray(old.versions)) index = { ...index, ...old, updated_at: env.ZHIMENG_RELEASED_AT };
  } catch (_) {}
}
const byTag = new Map(index.versions.map((entry) => [entry.tag, entry]));
byTag.set(historyEntry.tag, historyEntry);
function parts(value) {
  const match = String(value || '').replace(/^v/, '').match(/^(\d+)\.(\d+)\.(\d+)/);
  return match ? match.slice(1, 4).map(Number) : [0, 0, 0];
}
index.versions = Array.from(byTag.values()).sort((a, b) => {
  const pa = parts(a.version || a.tag);
  const pb = parts(b.version || b.tag);
  for (let i = 0; i < 3; i += 1) if (pb[i] !== pa[i]) return pb[i] - pa[i];
  return String(b.released_at || '').localeCompare(String(a.released_at || ''));
}).slice(0, 80);

fs.writeFileSync(env.ZHIMENG_VERSION_PATH, `${JSON.stringify(manifest, null, 2)}\n`);
fs.writeFileSync(env.ZHIMENG_VERSION_INDEX_PATH, `${JSON.stringify(index, null, 2)}\n`);
fs.writeFileSync(env.ZHIMENG_CHANNEL_PATH, `${JSON.stringify(channel, null, 2)}\n`);
fs.writeFileSync(env.ZHIMENG_LATEST_PATH, `${JSON.stringify(channel, null, 2)}\n`);
NODE

  git add .gitattributes "$release_path" "$version_path" "$version_index_path" "$channel_path" "$latest_path"
  if git diff --cached --quiet; then
    log "software repository already has $release_tag"
    return 0
  fi

  git commit -m "publish ZhiMeng ${release_tag} [skip ci]"
  git -c credential.helper= push origin "HEAD:${repo_branch}"
}

for attempt in 1 2 3; do
  if publish_once "$attempt"; then
    log "published update channel: ${base_url%/}/${project}/channels/${channel}.json"
    exit 0
  fi
  log "publish attempt $attempt failed; retrying from fresh repository clone"
  sleep $((attempt * 2))
done

fail "failed to publish update channel after retries"
