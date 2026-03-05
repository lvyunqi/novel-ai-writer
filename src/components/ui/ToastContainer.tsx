import { useState, useEffect, useCallback } from 'react'
import { motion, AnimatePresence } from 'framer-motion'
import { listen } from '@tauri-apps/api/event'
import { X, AlertTriangle, CheckCircle2, Info, AlertCircle } from 'lucide-react'

type ToastType = 'error' | 'success' | 'info' | 'warning'

interface Toast {
    id: number
    message: string
    type: ToastType
}

const toastConfig: Record<ToastType, { icon: React.ElementType; borderClass: string; bgClass: string; titleColor: string; title: string }> = {
    error: { icon: AlertTriangle, borderClass: 'border-destructive/30', bgClass: 'bg-destructive/15', titleColor: 'text-destructive', title: '请求失败' },
    success: { icon: CheckCircle2, borderClass: 'border-green-500/30', bgClass: 'bg-green-500/15', titleColor: 'text-green-500', title: '操作成功' },
    info: { icon: Info, borderClass: 'border-blue-500/30', bgClass: 'bg-blue-500/15', titleColor: 'text-blue-500', title: '提示' },
    warning: { icon: AlertCircle, borderClass: 'border-amber-500/30', bgClass: 'bg-amber-500/15', titleColor: 'text-amber-500', title: '警告' },
}

// 简单的前端 toast 触发器
type ToastListener = (message: string, type: ToastType, duration?: number) => void
const listeners: Set<ToastListener> = new Set()

export function showToast(message: string, type: ToastType = 'info', duration?: number) {
    listeners.forEach(fn => fn(message, type, duration))
}

/**
 * 全局 Toast 通知容器
 * 监听后端 `llm-error` 事件 + 前端 showToast 调用
 */
export function ToastContainer() {
    const [toasts, setToasts] = useState<Toast[]>([])

    const addToast = useCallback((message: string, type: ToastType, duration?: number) => {
        const dur = duration ?? (type === 'error' ? 10000 : type === 'warning' ? 8000 : 5000)
        const id = Date.now() + Math.random()
        setToasts(prev => [...prev, { id, message, type }])
        setTimeout(() => {
            setToasts(prev => prev.filter(t => t.id !== id))
        }, dur)
    }, [])

    useEffect(() => {
        // 注册前端监听
        listeners.add(addToast)

        // 注册后端 Tauri 事件监听
        let unlisten: (() => void) | null = null
        listen<string>('llm-error', (event) => {
            addToast(event.payload, 'error', 10000)
        }).then(fn => { unlisten = fn })

        return () => {
            listeners.delete(addToast)
            if (unlisten) unlisten()
        }
    }, [addToast])

    const dismiss = useCallback((id: number) => {
        setToasts(prev => prev.filter(t => t.id !== id))
    }, [])

    if (toasts.length === 0) return null

    return (
        <div className="fixed top-10 right-4 z-[9999] flex flex-col gap-2.5 max-w-sm pointer-events-none">
            <AnimatePresence mode="popLayout">
                {toasts.map(toast => {
                    const config = toastConfig[toast.type]
                    const Icon = config.icon
                    return (
                        <motion.div
                            key={toast.id}
                            layout
                            initial={{ opacity: 0, x: 80, scale: 0.9 }}
                            animate={{ opacity: 1, x: 0, scale: 1 }}
                            exit={{ opacity: 0, x: 80, scale: 0.9 }}
                            transition={{ type: 'spring', damping: 25, stiffness: 300 }}
                            className={`pointer-events-auto bg-card/80 backdrop-blur-xl border ${config.borderClass} rounded-xl p-4 shadow-lg`}
                        >
                            <div className="flex items-start gap-3">
                                <div className={`w-8 h-8 rounded-lg ${config.bgClass} flex items-center justify-center shrink-0`}>
                                    <Icon className={`w-4 h-4 ${config.titleColor}`} />
                                </div>
                                <div className="flex-1 min-w-0">
                                    <p className={`text-xs font-semibold ${config.titleColor} tracking-wide`}>{config.title}</p>
                                    <p className="text-sm text-foreground/80 mt-1 break-words leading-relaxed">{toast.message}</p>
                                </div>
                                <button
                                    onClick={() => dismiss(toast.id)}
                                    className="shrink-0 w-6 h-6 rounded-md flex items-center justify-center text-muted-foreground hover:text-foreground hover:bg-muted/50 transition-colors"
                                >
                                    <X className="w-3.5 h-3.5" />
                                </button>
                            </div>
                        </motion.div>
                    )
                })}
            </AnimatePresence>
        </div>
    )
}
