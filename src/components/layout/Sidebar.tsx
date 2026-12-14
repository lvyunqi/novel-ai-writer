import { useEffect } from 'react'
import { useAppStore, ActivePanel } from '../../store'
import { motion } from 'framer-motion'
import {
    BookOpen,
    MessagesSquare,
    ListTree,
    Settings,
    LibraryBig,
    ChevronLeft,
    ChevronRight,
    Moon, Sun, BookMarked,
    FolderOpen,
    BarChart3,
    ScrollText,
    Lightbulb,
    Info,
    Brain
} from 'lucide-react'
import { BookMark } from '../ui/Ink'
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
            { id: 'studio', label: '对话创作', icon: MessagesSquare },
            { id: 'outline', label: '结构大纲', icon: ListTree },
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
    const { activePanel, setActivePanel, isSidebarCollapsed, toggleSidebar, bookTitle, projectPath, isDarkMode, setDarkMode } = useAppStore()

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
            className="desk-nav flex flex-col shrink-0 relative z-10"
            initial={false}
            animate={{ width: isSidebarCollapsed ? 72 : 224 }}
            transition={{ type: "spring", stiffness: 300, damping: 30 }}
        >
            {/* 展开/收起切换按钮 */}
            <button
                aria-label={isSidebarCollapsed ? '展开导航' : '收起导航'}
                onClick={toggleSidebar}
                className="nav-fold absolute -right-3 top-24 w-6 h-6 rounded-full flex items-center justify-center z-20"
            >
                {isSidebarCollapsed ? <ChevronRight size={14} /> : <ChevronLeft size={14} />}
            </button>
            <div className={cn("nav-brand", isSidebarCollapsed && "justify-center")}>
                <BookMark size={34} />
                {!isSidebarCollapsed && <h1>ACME 织梦</h1>}
            </div>

            {/* 当前项目书名 */}
            {projectPath && bookTitle && !isSidebarCollapsed && (
                <motion.div
                    initial={{ opacity: 0 }}
                    animate={{ opacity: 1 }}
                    className="px-4 pb-2"
                >
                    <button className="nav-book" onClick={() => setActivePanel('dashboard')} title={bookTitle}>
                        <BookMarked size={15} /><span className="truncate">{bookTitle}</span>
                    </button>
                </motion.div>
            )}

            {/* 导航菜单 - 分组 */}
            <nav className="flex-1 px-3 py-3 overflow-y-auto no-scrollbar">
                {menuGroups.map((group, groupIdx) => (
                    <div key={group.label} className={cn(groupIdx > 0 && "mt-4")}>
                        {!isSidebarCollapsed && (
                            <div className="px-3 mb-2 text-xs font-medium text-muted-foreground">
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
                                        aria-current={isActive ? "page" : undefined}
                                        onClick={() => setActivePanel(item.id)}
                                        title={isSidebarCollapsed ? item.label : (shortcutIdx >= 0 && shortcutIdx < 9 ? `${item.label} (Ctrl+${shortcutIdx + 1})` : item.label)}
                                        className={cn(
                                            "nav-item w-full flex items-center py-2 rounded-lg relative group",
                                            isSidebarCollapsed ? "justify-center px-0" : "px-3",
                                            isActive
                                                ? "text-primary font-semibold"
                                                : "text-muted-foreground hover:text-foreground hover:bg-muted/50"
                                        )}
                                    >
                                        {isActive && (
                                            <motion.div
                                                layoutId="sidebar-active-pill"
                                                className="nav-track absolute inset-0 rounded-lg"
                                                initial={false}
                                                transition={{ type: "spring", stiffness: 300, damping: 30 }}
                                            />
                                        )}

                                        <Icon className={cn(
                                            "w-[18px] h-[18px] relative z-10 transition-transform duration-300 flex-shrink-0",
                                            !isSidebarCollapsed && "mr-3",
                                            isActive ? "scale-110" : "group-hover:scale-110"
                                        )} />
                                        {!isSidebarCollapsed && (
                                            <>
                                                <span className="relative z-10 whitespace-nowrap overflow-hidden text-ellipsis flex-1 text-left">{item.label}</span>
                                                {shortcutIdx >= 0 && shortcutIdx < 9 && (
                                                    <span className="relative z-10 text-[11px] text-muted-foreground tabular-nums ml-auto">
                                                        Ctrl {shortcutIdx + 1}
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

            <button className="nav-theme" aria-label="深色模式" aria-pressed={isDarkMode}
                onClick={() => setDarkMode(!isDarkMode)}>
                {isDarkMode ? <Moon size={17} /> : <Sun size={17} />}
                {!isSidebarCollapsed && <><span>深色模式</span><span className="theme-rail" /></>}
            </button>
        </motion.aside>
    )
}
