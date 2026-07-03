#!/usr/bin/env bash
set -euo pipefail

gradle_home="${GRADLE_USER_HOME:-$HOME/.gradle}"
mkdir -p "$gradle_home/init.d"

cat > "$gradle_home/gradle.properties" <<'EOF'
org.gradle.daemon=false
org.gradle.parallel=true
org.gradle.caching=true
org.gradle.jvmargs=-Xmx4g -Dfile.encoding=UTF-8
systemProp.org.gradle.internal.http.connectionTimeout=120000
systemProp.org.gradle.internal.http.socketTimeout=120000
systemProp.org.gradle.internal.repository.max.retries=6
systemProp.org.gradle.internal.repository.initial.backoff=1000
EOF

cat > "$gradle_home/init.d/zhimeng-mirrors.gradle" <<'EOF'
def zhimengApplyRepositories = { repos ->
  repos.clear()
  repos.maven { url = uri("https://mirrors.cloud.tencent.com/nexus/repository/maven-public/") }
  repos.maven { url = uri("https://maven.aliyun.com/repository/public") }
  repos.maven { url = uri("https://maven.aliyun.com/repository/google") }
  repos.maven { url = uri("https://maven.aliyun.com/repository/gradle-plugin") }
  repos.maven { url = uri("https://repo.huaweicloud.com/repository/maven/") }
  repos.google()
  repos.mavenCentral()
  repos.gradlePluginPortal()
}

settingsEvaluated { settings ->
  settings.pluginManagement {
    repositories { zhimengApplyRepositories(delegate) }
  }
  settings.dependencyResolutionManagement {
    repositories { zhimengApplyRepositories(delegate) }
  }
}

allprojects {
  buildscript {
    repositories { zhimengApplyRepositories(delegate) }
  }
}
EOF

echo "Configured Gradle dependency mirrors and retry timeouts in $gradle_home."
