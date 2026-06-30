import { useEffect } from 'react'
import { useAppStore, ActivePanel } from '../../store'
import { motion } from 'framer-motion'
import {
    BookOpen,
    Search,
    Settings,
    LibraryBig,
    ChevronLeft,
    ChevronRight,
    PenTool,
    FolderOpen,
    BarChart3,
    ScrollText,
    Lightbulb,
    Info,
    Brain
} from 'lucide-react'
import { cn } from '../../lib/utils'

interface MenuGroup {
    label: string
    items: { id: ActivePanel; label: string; icon: React.ElementType }[]
}

const menuGroups: MenuGroup[] = [
    {
        label: '创作工具',
        items: [
            { id: 'dashboard', label: '项目管理', icon: FolderOpen },
            { id: 'outline', label: '结构大纲', icon: Search },
            { id: 'write', label: '沉浸写作', icon: BookOpen },
            { id: 'progress', label: '写作进度', icon: BarChart3 },
            { id: 'summaries', label: '剧情简报', icon: ScrollText },
        ]
    },
    {
        label: '知识与灵感',
        items: [
            { id: 'knowledge', label: '知识图谱', icon: LibraryBig },
            { id: 'inspiration', label: '灵感辅助', icon: Lightbulb },
            { id: 'skills', label: '写作技能', icon: Brain },
        ]
    },
    {
        label: '系统',
        items: [
            { id: 'settings', label: '偏好设置', icon: Settings },
            { id: 'about', label: '关于', icon: Info },
        ]
    },
]

// 快捷键对应的面板顺序 (Ctrl+1~9)
const shortcutPanels: ActivePanel[] = [
    'dashboard', 'outline', 'write', 'progress', 'summaries',
    'knowledge', 'inspiration', 'skills', 'settings', 'about'
]

export function Sidebar() {
    const { activePanel, setActivePanel, isSidebarCollapsed, toggleSidebar, bookTitle, projectPath } = useAppStore()

    // 键盘快捷键 Ctrl+1~9
    useEffect(() => {
        const handleKeyDown = (e: KeyboardEvent) => {
            if (e.ctrlKey && !e.shiftKey && !e.altKey) {
                const num = parseInt(e.key)
                if (num >= 1 && num <= 9 && num <= shortcutPanels.length) {
                    e.preventDefault()
                    setActivePanel(shortcutPanels[num - 1])
                }
            }
        }
        window.addEventListener('keydown', handleKeyDown)
        return () => window.removeEventListener('keydown', handleKeyDown)
    }, [setActivePanel])

    return (
        <motion.aside
            className="flex flex-col glass-panel border-r border-t-0 border-b-0 border-l-0 relative z-10 transition-colors duration-300"
            animate={{ width: isSidebarCollapsed ? 80 : 256 }}
            transition={{ type: "spring", stiffness: 300, damping: 30 }}
        >
            {/* 展开/收起切换按钮 */}
            <button
                onClick={toggleSidebar}
                className="absolute -right-3 top-24 w-6 h-6 bg-background glass-panel border border-border/50 rounded-full flex items-center justify-center text-muted-foreground hover:text-foreground hover:border-primary/50 transition-colors z-20 shadow-md"
            >
                {isSidebarCollapsed ? <ChevronRight className="w-4 h-4" /> : <ChevronLeft className="w-4 h-4" />}
            </button>

            {/* 顶部 Logo 区域 */}
            <div className={cn("h-20 flex items-center transition-all", isSidebarCollapsed ? "px-0 justify-center" : "px-6")}>
                <div className="w-8 h-8 flex-shrink-0 rounded-lg bg-primary flex items-center justify-center shadow-md shadow-primary/20">
                    <PenTool className="w-5 h-5 text-primary-foreground" />
                </div>
                {!isSidebarCollapsed && (
                    <motion.h1
                        initial={{ opacity: 0, x: -10 }}
                        animate={{ opacity: 1, x: 0 }}
                        exit={{ opacity: 0, x: -10 }}
                        className="font-bold text-lg tracking-tight ml-3"
                    >
                        ACME 织梦
                    </motion.h1>
                )}
            </div>

            {/* 当前项目书名 */}
            {projectPath && bookTitle && !isSidebarCollapsed && (
                <motion.div
                    initial={{ opacity: 0 }}
                    animate={{ opacity: 1 }}
                    className="px-6 pb-3 -mt-2"
                >
                    <div className="px-3 py-1.5 bg-primary/5 border border-primary/10 rounded-lg text-xs text-primary font-medium truncate" title={bookTitle}>
                        {bookTitle}
                    </div>
                </motion.div>
            )}

            {/* 导航菜单 - 分组 */}
            <nav className="flex-1 px-4 py-4 overflow-y-auto no-scrollbar">
                {menuGroups.map((group, groupIdx) => (
                    <div key={group.label} className={cn(groupIdx > 0 && "mt-4")}>
                        {!isSidebarCollapsed && (
                            <div className="px-4 mb-2 text-[10px] font-bold text-muted-foreground/50 uppercase tracking-widest">
                                {group.label}
                            </div>
                        )}
                        {isSidebarCollapsed && groupIdx > 0 && (
                            <div className="mx-4 mb-2 border-t border-border/30" />
                        )}
                        <div className="space-y-1">
                            {group.items.map((item) => {
                                const isActive = activePanel === item.id;
                                const Icon = item.icon;
                                const shortcutIdx = shortcutPanels.indexOf(item.id);

                                return (
                                    <button
                                        key={item.id}
                                        onClick={() => setActivePanel(item.id)}
                                        title={isSidebarCollapsed ? item.label : (shortcutIdx >= 0 ? `${item.label} (Ctrl+${shortcutIdx + 1})` : item.label)}
                                        className={cn(
                                            "w-full flex items-center py-2.5 rounded-xl transition-all duration-300 relative group",
                                            isSidebarCollapsed ? "justify-center px-0" : "px-4",
                                            isActive
                                                ? "text-primary dark:text-primary-foreground font-medium"
                                                : "text-muted-foreground hover:text-foreground hover:bg-muted/50"
                                        )}
                                    >
                                        {isActive && (
                                            <motion.div
                                                layoutId="sidebar-active-pill"
                                                className="absolute inset-0 bg-primary/10 dark:bg-primary/20 rounded-xl"
                                                initial={false}
                                                transition={{ type: "spring", stiffness: 300, damping: 30 }}
                                            />
                                        )}

                                        <Icon className={cn(
                                            "w-5 h-5 relative z-10 transition-transform duration-300 flex-shrink-0",
                                            !isSidebarCollapsed && "mr-3",
                                            isActive ? "scale-110" : "group-hover:scale-110"
                                        )} />
                                        {!isSidebarCollapsed && (
                                            <>
                                                <span className="relative z-10 whitespace-nowrap overflow-hidden text-ellipsis flex-1 text-left">{item.label}</span>
                                                {shortcutIdx >= 0 && (
                                                    <span className="relative z-10 text-[10px] text-muted-foreground/40 font-mono ml-auto">
                                                        ^{shortcutIdx + 1}
                                                    </span>
                                                )}
                                            </>
                                        )}
                                    </button>
                                )
                            })}
                        </div>
                    </div>
                ))}
            </nav>

            {/* 底部信息区 */}
            <div className={cn("p-6 text-xs text-muted-foreground/60 transition-all", isSidebarCollapsed ? "text-center px-2" : "text-center")}>
                {isSidebarCollapsed ? "v0.1" : "v0.1.0"}
            </div>
        </motion.aside>
    )
}
