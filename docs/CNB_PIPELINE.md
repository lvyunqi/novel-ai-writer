# CNB 流水线说明

后续发布构建以 CNB 为主，不再依赖 GitHub tag。

## 已配置入口

- `main.push`：只执行 `npm run build` 和 `cargo check`，用于日常提交验证。
- `tag_push`：推送 `vX.Y.Z` 等 tag 到 CNB 时自动构建 Android arm64 APK/AAB、Linux 桌面 deb/rpm/AppImage、Windows 桌面 exe/msi，创建同名 CNB Release 并上传附件。
- `web_trigger_android_release`：在 CNB 分支详情页点击“构建 Android 发布包”，默认构建 `aarch64` / `arm64-v8a` APK/AAB、创建 CNB Release 并上传附件。默认 Release 标签为 `android-latest`，每次覆盖更新；也可以在按钮里手动输入其他 CNB Release 标签。
- `web_trigger_linux_desktop_release`：在 CNB 分支详情页点击“构建 Linux 桌面发布包”，构建 deb/rpm/AppImage、创建 CNB Release 并上传附件。默认 Release 标签为 `linux-latest`。
- `web_trigger_windows_desktop_release`：在 CNB 分支详情页点击“构建 Windows 桌面发布包”，构建 exe/msi、创建 CNB Release 并上传附件。默认 Release 标签为 `windows-latest`。

CNB 默认是 Linux Docker 构建环境；Windows 构建依赖 `cnb:os:windows` Runner。若没有可调度的 Windows Runner，tag 发布里的 Windows job 会排队或失败，但 Android/Linux 不受影响。macOS、iOS 仍需要后续接入 CNB Mac Runner 后再补齐，不能由 Linux Docker 原生生成可信的 `.dmg/.ipa`。

## Tag 发布

后续需要自动发布 Android + Linux + Windows 桌面包时，推送 tag 到 CNB：

```bash
git tag v0.3.0
git push cnb v0.3.0
```

CNB 会使用 tag 名作为 Release 标签，例如 `v0.3.0`，并上传 Android arm64 APK/AAB、Linux deb/rpm/AppImage、Windows exe/msi。手动按钮仍使用 `android-latest` / `linux-latest` / `windows-latest`，用于不发版本号的日常安装测试。

## Android 签名密钥

CNB 流水线通过 `imports` 导入密钥仓库：

```text
https://cnb.cool/acmecloud/secrets/novel-ai-writer/-/blob/main/android-signing.yml
```

请在 CNB 中创建私有密钥仓库或密钥文件，内容如下：

```yaml
ANDROID_KEYSTORE_BASE64: "<release.p12 的单行 base64 文本>"
ANDROID_KEYSTORE_PASSWORD: "<keystore 密码>"
ANDROID_KEY_ALIAS: "<alias>"
# 如果 key 密码与 keystore 密码相同，可以不填或留空
ANDROID_KEY_PASSWORD: ""
```

如果 base64 文本被换行，也可以使用 YAML 块文本：

```yaml
ANDROID_KEYSTORE_BASE64: |
  <第一行 base64>
  <第二行 base64>
ANDROID_KEYSTORE_PASSWORD: "<keystore 密码>"
ANDROID_KEY_ALIAS: "<alias>"
ANDROID_KEY_PASSWORD: ""
```

不要使用 `.env` 写法，例如 `ANDROID_KEY_ALIAS=release`；CNB 会把它当作非法 YAML，流水线会在 `Pipeline init error: Failed to parse file` 阶段直接失败。

若签名失败：

- `release.p12 cannot be opened...`：检查 `ANDROID_KEYSTORE_BASE64`、`ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_ALIAS`。
- `Failed to obtain key with alias ... Wrong password?`：通常是 `ANDROID_KEY_PASSWORD` 与真实私钥密码不一致。CNB 脚本会依次尝试 `ANDROID_KEY_PASSWORD`、`ANDROID_KEYSTORE_PASSWORD` 和 apksigner 默认模式；如果仍失败，优先把 `ANDROID_KEY_PASSWORD` 留空重试。

若 Gradle 在 `buildSrc` / Android assemble 阶段下载依赖失败，例如 `Remote host terminated the handshake` 或 `Could not download trove4j...`，通常是 CNB 到 Maven Central / Gradle Plugin Portal 的网络握手问题，不是 Rust/Tauri 代码编译错误。`.cnb/scripts/build-android.sh` 会先调用 `.cnb/scripts/configure-gradle-network.sh`，给 Gradle 注入腾讯云、阿里云、华为云 Maven 镜像和超时/重试配置；如仍失败，优先重跑流水线，或检查 CNB 当前网络到这些 Maven 镜像是否可达。

## Release 产物

Android 发布按钮会生成：

- `app-arm64-release-signed.apk` 或同等 arm64 release signed APK：手机直接安装优先用这个。
- `app-*-release.aab`：arm64 目标的 bundle，后续如需商店全 ABI 包再单独扩展。
- `app-*-debug.apk`：仅用于临时排查。

正式安装 Android 设备优先选择 `app-arm64-release-signed.apk`。

当前 CNB Android release 默认只构建 `aarch64`，避免 Tauri/Gradle 在 `--split-per-abi` 全 ABI 构建中重复合并 `jniLibs` 导致 `Duplicate resources`。如需临时改目标，可在 CNB 环境中设置 `ANDROID_TARGET`。

Linux 桌面发布按钮会生成：

- `*.deb`：Debian/Ubuntu 系安装包。
- `*.rpm`：Fedora/openSUSE/RHEL 系安装包。
- `*.AppImage`：便携运行包。

Linux 构建使用 `.cnb/desktop-linux.Dockerfile`，安装 WebKitGTK、AppIndicator、librsvg、patchelf、rpm、fakeroot、libfuse2 等 Tauri Linux 打包依赖，并通过 `.cnb/scripts/build-linux-desktop.sh` 收集 release 附件。

Windows 桌面发布按钮和 tag 发布会生成：

- `*.exe`：Windows NSIS 安装包。
- `*.msi`：Windows MSI 安装包。

Windows 构建使用 CNB Windows Runner，脚本为 `.cnb/scripts/build-windows-desktop.ps1`，会同步 tag 版本号、执行 `npm ci` 与 `npx tauri build --ci`，再收集 exe/msi 附件。
