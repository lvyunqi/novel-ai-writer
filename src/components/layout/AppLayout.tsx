import React from 'react'
import '../../surface.css'
import { Sidebar } from './Sidebar'
import { MobileNavigation } from './MobileNavigation'
import { ToastContainer } from '../ui/ToastContainer'
import { AppDialogHost } from '../ui/AppDialog'
import { Minus, Square, X } from 'lucide-react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { useAppStore } from '../../store'
import { isMobilePlatform, useCompactLayout, useVisibleViewport } from '../../lib/platform'
import { cn } from '../../lib/utils'

interface AppLayoutProps {
    children: React.ReactNode
}

/**
 * 应用程序根布局
 * 包含侧边栏和主内容区，应用了全局背景和拟物化玻璃效果
 */
export function AppLayout({ children }: AppLayoutProps) {
    const isMobile = useCompactLayout();
    const nativeMobile = isMobilePlatform();
    const appWindow = nativeMobile ? null : getCurrentWindow();
    const shell = React.useRef<HTMLDivElement>(null);
    const writing = useAppStore(state => state.activePanel === 'write' || state.activePanel === 'studio');
    useVisibleViewport(shell, isMobile || nativeMobile);

    return (
        <div ref={shell} className={cn(
            "dream-shell flex w-full overflow-hidden bg-background text-foreground",
            isMobile ? "mobile-app-shell flex-col" : "h-screen flex-col",
            nativeMobile && "native-mobile"
        )}>
            <ToastContainer />
            <AppDialogHost />
            {/* 自定义拖拽顶栏 (Tauri Frameless) */}
            {appWindow && (
                <div data-tauri-drag-region className="window-bar h-8 flex-shrink-0 flex justify-end items-center z-50 border-b">
                    <div data-tauri-drag-region className="absolute left-4 text-xs font-semibold tracking-wider text-muted-foreground flex items-center h-full pointer-events-none select-none">
                        织梦
                    </div>
                    <div className="flex h-full">
                        <button onClick={() => appWindow.minimize()} className="h-full px-4 hover:bg-black/10 dark:hover:bg-white/10 text-muted-foreground transition-colors flex items-center justify-center">
                            <Minus className="w-3.5 h-3.5" />
                        </button>
                        <button onClick={() => appWindow.toggleMaximize()} className="h-full px-4 hover:bg-black/10 dark:hover:bg-white/10 text-muted-foreground transition-colors flex items-center justify-center">
                            <Square className="w-3.5 h-3.5" />
                        </button>
                        <button onClick={() => appWindow.close()} className="h-full px-4 hover:bg-red-500 hover:text-white text-muted-foreground transition-colors flex items-center justify-center">
                            <X className="w-3.5 h-3.5" />
                        </button>
                    </div>
                </div>
            )}

            <div className="flex flex-1 min-h-0 overflow-hidden relative">
                {/* 侧边导航栏 */}
                {!isMobile && <Sidebar />}

                {/* 主内容区域 - 带有淡入淡出动效 */}
                <main
                    className={cn(
                        "flex-1 min-w-0 relative",
                        isMobile
                            ? "mobile-scroll-root"
                            : "overflow-y-auto overflow-x-hidden"
                    )}
                >
                    <div className={cn("w-full", isMobile ? "mobile-page p-3" : "h-full p-6", writing && "h-full writing-page")}>
                        {children}
                    </div>
                </main>
            </div>
            {isMobile && <MobileNavigation />}
        </div>
    )
}
