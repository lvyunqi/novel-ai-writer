import React from 'react'
import { motion } from 'framer-motion'
import { Sidebar } from './Sidebar'
import { ToastContainer } from '../ui/ToastContainer'
import { Minus, Square, X } from 'lucide-react'
import { getCurrentWindow } from '@tauri-apps/api/window'

interface AppLayoutProps {
    children: React.ReactNode
}

/**
 * 应用程序根布局
 * 包含侧边栏和主内容区，应用了全局背景和拟物化玻璃效果
 */
export function AppLayout({ children }: AppLayoutProps) {
    const appWindow = getCurrentWindow();

    return (
        <div className="flex flex-col h-screen w-full overflow-hidden bg-background text-foreground transition-colors duration-300">
            <ToastContainer />
            {/* 自定义拖拽顶栏 (Tauri Frameless) */}
            <div data-tauri-drag-region className="h-8 flex-shrink-0 flex justify-end items-center z-50 bg-black/5 dark:bg-white/5 backdrop-blur-md border-b border-border/50">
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

            {/* 渐变波光背景 - 给极简界面增加层次和科技感 */}
            <div className="flex flex-1 overflow-hidden relative">
                <div className="absolute inset-0 pointer-events-none opacity-20 dark:opacity-40">
                    <div className="absolute top-[-20%] left-[-10%] w-[50%] h-[50%] rounded-full bg-primary/30 blur-[120px]" />
                    <div className="absolute bottom-[-20%] right-[-10%] w-[60%] h-[60%] rounded-full bg-secondary/20 blur-[120px]" />
                </div>

                {/* 侧边导航栏 */}
                <Sidebar />

                {/* 主内容区域 - 带有淡入淡出动效 */}
                <motion.main
                    className="flex-1 overflow-y-auto overflow-x-hidden relative"
                    initial={{ opacity: 0, scale: 0.98 }}
                    animate={{ opacity: 1, scale: 1 }}
                    transition={{ duration: 0.4, ease: "easeOut" }}
                >
                    <div className="h-full w-full p-6">
                        {children}
                    </div>
                </motion.main>
            </div>
        </div>
    )
}
