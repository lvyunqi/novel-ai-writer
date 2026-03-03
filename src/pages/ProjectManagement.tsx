import { useState } from 'react';
import { useAppStore } from '../store';
import { motion } from 'framer-motion';
import { FolderOpen, FileText, Plus, Database, Settings, Search, Download } from 'lucide-react';
import { loadProject, exportProjectToTxt } from '../lib/api';
import { open, save, message } from '@tauri-apps/plugin-dialog';
import { ProjectWizard } from './ProjectWizard';

/**
 * 项目管理面板
 * 负责选择本地小说路径、加载/创建新项目
 */
export function ProjectManagement() {
    const { projectPath, setProjectPath, bookTitle, setBookTitle, setActivePanel } = useAppStore();
    const [pathInput, setPathInput] = useState('');
    const [loading, setLoading] = useState(false);
    const [errorMsg, setErrorMsg] = useState('');
    const [isWizardOpen, setIsWizardOpen] = useState(false);

    const handleLoadProject = async () => {
        if (!pathInput.trim()) {
            setErrorMsg("请输入有效的项目绝对路径");
            return;
        }

        setLoading(true);
        setErrorMsg('');

        try {
            // 调用 Rust 底层指令
            const res = await loadProject(pathInput);
            if (res.success) {
                setProjectPath(pathInput);
                if (res.book_title) {
                    setBookTitle(res.book_title);
                }
                // 跳转到仪表盘或大纲页面
                setActivePanel('dashboard');
            } else {
                setErrorMsg(`加载失败: ${res.error}`);
            }
        } catch (e: any) {
            setErrorMsg(`异常: ${e.message}`);
        } finally {
            setLoading(false);
        }
    };

    const handleExportTxt = async () => {
        if (!projectPath) return;
        setLoading(true);
        try {
            // 优先使用 store 中的书名，否则使用文件夹名
            const projectName = bookTitle || projectPath.split(/[/\\]/).pop() || '小说导出';

            const targetFilePath = await save({
                filters: [{ name: 'Text', extensions: ['txt'] }],
                defaultPath: `《${projectName}》.txt`,
            });
            if (targetFilePath) {
                const res = await exportProjectToTxt(projectPath, targetFilePath);
                if (res.success) {
                    await message('项目已成功导出为TXT文件！', { title: '导出成功', kind: 'info' });
                } else {
                    await message(`导出失败: ${res.error}`, { title: '导出错误', kind: 'error' });
                }
            }
        } catch (e: any) {
            await message(`异常: ${e.message}`, { title: '导出异常', kind: 'error' });
        } finally {
            setLoading(false);
        }
    };

    if (isWizardOpen) {
        return <ProjectWizard onCancel={() => setIsWizardOpen(false)} />;
    }

    return (
        <div className="h-full w-full flex items-center justify-center p-6 relative">
            {/* 毛玻璃特效背景装饰 */}
            <div className="absolute inset-0 overflow-hidden pointer-events-none">
                <div className="absolute -top-[10%] -left-[10%] w-[40%] h-[40%] bg-primary/20 blur-[100px] rounded-full" />
                <div className="absolute -bottom-[20%] -right-[10%] w-[50%] h-[50%] bg-accent/20 blur-[100px] rounded-full" />
            </div>

            <motion.div
                initial={{ opacity: 0, scale: 0.95, y: 20 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                transition={{ duration: 0.5, type: 'spring', damping: 25 }}
                className="glass-panel w-full max-w-3xl rounded-3xl p-10 md:p-14 shadow-2xl relative z-10 border border-white/10 dark:border-white/5"
            >
                <div className="text-center mb-10">
                    <div className="w-16 h-16 bg-primary/10 rounded-2xl mx-auto flex items-center justify-center mb-6 shadow-inner ring-1 ring-primary/20">
                        <Database className="w-8 h-8 text-primary" />
                    </div>
                    <h2 className="text-3xl font-bold tracking-tight mb-3">AI 小说工作区</h2>
                    <p className="text-muted-foreground text-sm uppercase tracking-widest font-semibold">Project Management</p>
                </div>

                {projectPath ? (
                    <div className="bg-primary/5 border border-primary/20 rounded-2xl p-6 text-center space-y-4">
                        <div className="flex items-center justify-center space-x-2 text-primary">
                            <FolderOpen className="w-5 h-5" />
                            <span className="font-medium">当前处于活动项目：</span>
                        </div>
                        <p className="text-foreground/80 font-mono text-sm break-all bg-background/50 p-3 rounded-lg border border-border/50">
                            {projectPath}
                        </p>
                        <div className="flex justify-center space-x-4 mt-6">
                            <button
                                onClick={() => setActivePanel('write')}
                                className="px-6 py-2.5 bg-primary text-primary-foreground rounded-xl text-sm font-medium hover:bg-primary/90 transition-all shadow-md shadow-primary/20 flex items-center"
                            >
                                <FileText className="w-4 h-4 mr-2" />
                                前往写作
                            </button>
                            <button
                                onClick={handleExportTxt}
                                disabled={loading}
                                className="px-6 py-2.5 bg-accent/20 text-accent-foreground border border-accent/30 rounded-xl text-sm font-medium hover:bg-accent/30 transition-all flex items-center"
                            >
                                <Download className="w-4 h-4 mr-2" />
                                导出 TXT
                            </button>
                            <button
                                onClick={() => setProjectPath(null)}
                                className="px-6 py-2.5 bg-secondary text-secondary-foreground rounded-xl text-sm font-medium hover:bg-secondary/80 transition-all flex items-center"
                            >
                                <Settings className="w-4 h-4 mr-2" />
                                切换项目
                            </button>
                        </div>
                    </div>
                ) : (
                    <div className="space-y-6">
                        <div className="space-y-3">
                            <label className="text-sm font-semibold text-foreground/90 ml-1">本地项目存放路径 (绝对路径)</label>
                            <div className="relative flex items-center gap-2">
                                <div className="relative flex-1 flex items-center">
                                    <div className="absolute left-4 text-muted-foreground z-10">
                                        <FolderOpen className="w-5 h-5" />
                                    </div>
                                    <input
                                        type="text"
                                        value={pathInput}
                                        onChange={(e) => setPathInput(e.target.value)}
                                        placeholder="例如: C:\Projects\MyNovel"
                                        className="w-full bg-background/50 backdrop-blur-sm border-2 border-border/60 rounded-xl pl-12 pr-4 py-4 focus:outline-none focus:border-primary focus:ring-4 focus:ring-primary/10 transition-all text-foreground placeholder:text-muted-foreground/50"
                                    />
                                </div>
                                <button
                                    onClick={async () => {
                                        try {
                                            const selected = await open({
                                                directory: true,
                                                multiple: false,
                                            });
                                            if (selected) {
                                                setPathInput(selected as string);
                                            }
                                        } catch (err) {
                                            console.error("Failed to open dialog", err);
                                        }
                                    }}
                                    className="px-4 py-4 bg-secondary/80 text-secondary-foreground rounded-xl font-medium hover:bg-secondary transition-colors border border-border/50 flex items-center justify-center shrink-0"
                                    title="浏览文件夹"
                                >
                                    <Search className="w-5 h-5 text-muted-foreground" />
                                </button>
                            </div>
                        </div>

                        {errorMsg && (
                            <motion.div
                                initial={{ opacity: 0, height: 0 }}
                                animate={{ opacity: 1, height: 'auto' }}
                                className="p-4 bg-destructive/10 text-destructive text-sm rounded-xl border border-destructive/20"
                            >
                                {errorMsg}
                            </motion.div>
                        )}

                        <div className="grid grid-cols-2 gap-4 mt-8">
                            <button
                                onClick={handleLoadProject}
                                disabled={loading}
                                className="w-full py-4 bg-primary text-primary-foreground rounded-xl font-medium hover:bg-primary/95 hover:-translate-y-0.5 transition-all shadow-lg shadow-primary/25 disabled:opacity-70 disabled:hover:translate-y-0 flex items-center justify-center disabled:cursor-not-allowed group"
                            >
                                {loading ? (
                                    <span className="w-5 h-5 border-2 border-primary-foreground/30 border-t-primary-foreground rounded-full animate-spin mr-2" />
                                ) : (
                                    <FolderOpen className="w-5 h-5 mr-2 group-hover:scale-110 transition-transform" />
                                )}
                                读取本地项目
                            </button>

                            <button
                                onClick={() => setIsWizardOpen(true)}
                                className="w-full py-4 bg-secondary/80 text-secondary-foreground rounded-xl font-medium hover:bg-secondary hover:-translate-y-0.5 transition-all shadow-md flex items-center justify-center group"
                            >
                                <Plus className="w-5 h-5 mr-2 group-hover:rotate-90 transition-transform" />
                                初始化新世界
                            </button>
                        </div>
                    </div>
                )}
            </motion.div>
        </div>
    );
}
