/**
 * 轻量平台判断。移动端 Tauri WebView 会带 Android/iOS User-Agent，
 * 这里先用前端可同步读取的信号控制布局分支。
 */
export function getRuntimeUserAgent(): string {
    if (typeof navigator === 'undefined') return '';
    return navigator.userAgent || '';
}

export function isAndroidPlatform(userAgent = getRuntimeUserAgent()): boolean {
    return /Android/i.test(userAgent);
}

export function isIOSPlatform(userAgent = getRuntimeUserAgent()): boolean {
    return /iPhone|iPad|iPod/i.test(userAgent);
}

export function isMobilePlatform(userAgent = getRuntimeUserAgent()): boolean {
    return isAndroidPlatform(userAgent) || isIOSPlatform(userAgent);
}
