import { useEffect, useState } from 'react'
import {
    BarChart3,
    BookOpen,
    Brain,
    FolderOpen,
    Info,
    Layers,
    LibraryBig,
    Lightbulb,
    MoreHorizontal,
    ScrollText,
    Search,
    Settings,
} from 'lucide-react'
import { useAppStore, type ActivePanel } from '../../store'
import { cn } from '../../lib/utils'

interface MobileNavItem {
    id: ActivePanel | 'more'
    label: string
    icon: React.ElementType
}

const primaryItems: MobileNavItem[] = [
    { id: 'dashboard', label: '项目', icon: FolderOpen },
    { id: 'write', label: '写作', icon: BookOpen },
    { id: 'outline', label: '大纲', icon: Search },
    { id: 'knowledge', label: '知识', icon: LibraryBig },
    { id: 'more', label: '更多', icon: MoreHorizontal },
]

const moreItems: MobileNavItem[] = [
    { id: 'progress', label: '进度', icon: BarChart3 },
    { id: 'summaries', label: '摘要', icon: ScrollText },
    { id: 'inspiration', label: '灵感', icon: Lightbulb },
    { id: 'skills', label: '技能', icon: Brain },
    { id: 'settings', label: '设置', icon: Settings },
    { id: 'about', label: '关于', icon: Info },
]

/**
 * 移动端主导航：保留五个高频入口，低频页面收进更多面板。
 */
export function MobileNavigation() {
    const { activePanel, setActivePanel, bookTitle } = useAppStore()
    const [moreOpen, setMoreOpen] = useState(false)
    useEffect(() => {
        if (!moreOpen) return
        const close = (event: KeyboardEvent) => {
            if (event.key === 'Escape') setMoreOpen(false)
        }
        window.addEventListener('keydown', close)
        return () => window.removeEventListener('keydown', close)
    }, [moreOpen])

    const activeInMore = moreItems.some(item => item.id === activePanel)

    const selectPanel = (panel: ActivePanel) => {
        setActivePanel(panel)
        setMoreOpen(false)
    }

    return (
        <div className="mobile-nav relative z-40 shrink-0">
            {moreOpen && (
                <button
                    aria-label="关闭更多菜单"
                    className="fixed inset-0 bg-background/40 backdrop-blur-sm"
                    onClick={() => setMoreOpen(false)}
                />
            )}

            {moreOpen && (
                <div className="absolute bottom-full inset-x-0 mx-3 mb-2 max-h-[65dvh] overflow-y-auto rounded-xl border border-border/70 bg-background/95 p-2.5 shadow-2xl backdrop-blur-xl">
                    {bookTitle && (
                        <div className="mb-2 flex items-center gap-2 rounded-lg bg-primary/5 px-3 py-2 text-xs font-medium text-primary">
                            <Layers className="h-[18px] w-[18px] shrink-0" />
                            <span className="truncate">{bookTitle}</span>
                        </div>
                    )}
                    <div className="grid grid-cols-3 gap-2">
                        {moreItems.map((item) => {
                            const Icon = item.icon
                            const isActive = activePanel === item.id
                            return (
                                <button
                                    key={item.id}
                                    onClick={() => selectPanel(item.id as ActivePanel)}
                                    className={cn(
                                        'flex min-h-12 flex-col items-center justify-center gap-0.5 rounded-lg border text-xs transition-colors',
                                        isActive
                                            ? 'border-primary/30 bg-primary/10 text-primary'
                                            : 'border-border/50 bg-muted/20 text-muted-foreground hover:bg-muted/50 hover:text-foreground'
                                    )}
                                >
                                    <Icon className="h-[18px] w-[18px]" />
                                    <span>{item.label}</span>
                                </button>
                            )
                        })}
                    </div>
                </div>
            )}

            <nav aria-label="主导航" className="relative border-t border-border/70 bg-background/95 px-2 pb-[var(--mobile-nav-bottom-padding)] pt-1.5 shadow-[0_-8px_24px_rgba(0,0,0,0.16)] backdrop-blur-xl">
                <div className="grid grid-cols-5 gap-1">
                    {primaryItems.map((item) => {
                        const Icon = item.icon
                        const isMore = item.id === 'more'
                        const isActive = isMore ? moreOpen || activeInMore : activePanel === item.id
                        return (
                            <button
                                key={item.id}
                                aria-current={isActive ? "page" : undefined}
                                onClick={() => {
                                    if (isMore) {
                                        setMoreOpen(open => !open)
                                        return
                                    }
                                    selectPanel(item.id as ActivePanel)
                                }}
                                className={cn(
                                    'flex min-h-12 flex-col items-center justify-center gap-0.5 rounded-lg text-[10px] font-medium transition-colors',
                                    isActive
                                        ? 'bg-primary text-primary-foreground'
                                        : 'text-muted-foreground hover:bg-muted hover:text-foreground'
                                )}
                            >
                                <Icon className="h-[18px] w-[18px]" />
                                <span>{item.label}</span>
                            </button>
                        )
                    })}
                </div>
            </nav>
        </div>
    )
}
