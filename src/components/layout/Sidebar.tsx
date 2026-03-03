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
    Info
} from 'lucide-react'
import { cn } from '../../lib/utils'

const menuItems: { id: ActivePanel; label: string; icon: React.ElementType }[] = [
    { id: 'dashboard', label: '项目管理', icon: FolderOpen },
    { id: 'outline', label: '结构大纲', icon: Search },
    { id: 'write', label: '沉浸写作', icon: BookOpen },
    { id: 'progress', label: '写作进度', icon: BarChart3 },
    { id: 'summaries', label: '剧情简报', icon: ScrollText },
    { id: 'knowledge', label: '知识图谱', icon: LibraryBig },
    { id: 'inspiration', label: '灵感辅助', icon: Lightbulb },
    { id: 'settings', label: '偏好设置', icon: Settings },
    { id: 'about', label: '关于', icon: Info },
]

export function Sidebar() {
    const { activePanel, setActivePanel, isSidebarCollapsed, toggleSidebar } = useAppStore()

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

            {/* 导航菜单 */}
            <nav className="flex-1 px-4 py-6 space-y-2 overflow-y-auto no-scrollbar">
                {menuItems.map((item) => {
                    const isActive = activePanel === item.id;
                    const Icon = item.icon;

                    return (
                        <button
                            key={item.id}
                            onClick={() => setActivePanel(item.id)}
                            title={isSidebarCollapsed ? item.label : undefined}
                            className={cn(
                                "w-full flex items-center py-3 rounded-xl transition-all duration-300 relative group",
                                isSidebarCollapsed ? "justify-center px-0" : "px-4",
                                isActive
                                    ? "text-primary dark:text-primary-foreground font-medium"
                                    : "text-muted-foreground hover:text-foreground hover:bg-muted/50"
                            )}
                        >
                            {/* 活动状态高亮背景块 */}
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
                                <span className="relative z-10 whitespace-nowrap overflow-hidden text-ellipsis">{item.label}</span>
                            )}
                        </button>
                    )
                })}
            </nav>

            {/* 底部信息区 */}
            <div className={cn("p-6 text-xs text-muted-foreground/60 transition-all", isSidebarCollapsed ? "text-center px-2" : "text-center")}>
                {isSidebarCollapsed ? "v0.1" : "v0.1.0"}
            </div>
        </motion.aside>
    )
}
