import { useState, useEffect } from 'react';
import { useAppStore } from '../store';
import { motion } from 'framer-motion';
import { FolderOpen, FileText, Plus, Database, Settings, Search, Download, Clock, BookOpen, Layers, Hash, Upload, Pencil, Check, X, Loader2 } from 'lucide-react';
import { loadProject, updateProjectBookTitle, buildProjectTxt, exportProjectToTxt, listMobileProjects, exportMobileProjectBackup, importMobileProjectBackup, type MobileProjectEntry } from '../lib/api';
import { open, save } from '@tauri-apps/plugin-dialog';
import { writeTextFile } from '@tauri-apps/plugin-fs';
import { invoke } from '@tauri-apps/api/core';
import { ProjectWizard } from './ProjectWizard';
import { isMobilePlatform } from '../lib/platform';
import { appAlert, appConfirm } from '../components/ui/AppDialog';

interface ProjectMeta {
    volumeCount: number;
    chapterCount: number;
    totalWords: number;
}

function sanitizeTxtFileName(name: string): string {
    return name.replace(/[\\/:*?"<>|]+/g, '_').trim() || '小说导出';
}

function formatExportError(error: unknown, isMobile: boolean): string {
    const raw = error instanceof Error ? error.message : String(error || '未知错误');
    if (!isMobile) return `异常: ${raw}`;

    const mayBePermissionError = /permission|denied|not allowed|eacces|operation not permitted|forbidden|scope|uri/i.test(raw);
    const hint = mayBePermissionError
        ? '请重新导出，在系统保存面板中选择“下载”或“文档”等可写位置，并在系统确认页点击允许/保存。'
        : '请重新导出，并确认系统保存面板里已经选择文件名和保存位置。';
    return `异常: ${raw}\n\n${hint}`;
}

/**
 * 项目管理面板
 * 负责选择本地小说路径、加载/创建新项目
 */
export function ProjectManagement() {
    const { projectPath, setProjectPath, bookTitle, setBookTitle, setActivePanel, recentProjects, addRecentProject } = useAppStore();
    const isMobile = isMobilePlatform();
    const [pathInput, setPathInput] = useState('');
    const [loading, setLoading] = useState(false);
    const [errorMsg, setErrorMsg] = useState('');
    const [isWizardOpen, setIsWizardOpen] = useState(false);
    const [projectMeta, setProjectMeta] = useState<ProjectMeta | null>(null);
    const [mobileProjects, setMobileProjects] = useState<MobileProjectEntry[]>([]);
    const [mobileBackupBusy, setMobileBackupBusy] = useState(false);
    const [mobileTxtBusy, setMobileTxtBusy] = useState(false);
    const [isEditingTitle, setIsEditingTitle] = useState(false);
    const [titleDraft, setTitleDraft] = useState('');
    const [titleSaving, setTitleSaving] = useState(false);

    // 加载项目元信息
    useEffect(() => {
        const loadMeta = async () => {
            if (!projectPath) { setProjectMeta(null); return; }
            try {
                const outlineRes = await invoke<any>('load_outline', { projectPath });
                if (outlineRes.success && outlineRes.data && outlineRes.data !== 'null') {
                    const data = JSON.parse(outlineRes.data);
                    if (typeof data.title === 'string' && data.title.trim()) {
                        setBookTitle(data.title.trim());
                    }
                    const volumes = data.volumes || [];
                    let chapCount = 0;
                    volumes.forEach((v: any) => {
                        chapCount += (v.children || []).filter((c: any) => c.level === 2).length;
                    });
                    setProjectMeta({ volumeCount: volumes.length, chapterCount: chapCount, totalWords: 0 });
                }
            } catch { /* ignore */ }
        };
        loadMeta();
    }, [projectPath, setBookTitle]);

    useEffect(() => {
        if (!isMobile || projectPath) return;
        let cancelled = false;
        listMobileProjects().then(projects => {
            if (!cancelled) setMobileProjects(projects);
        });
        return () => {
            cancelled = true;
        };
    }, [isMobile, projectPath]);

    useEffect(() => {
        setTitleDraft(bookTitle || '');
        setIsEditingTitle(false);
    }, [bookTitle, projectPath]);

    const handleLoadProject = async (path?: string) => {
        const targetPath = path || pathInput.trim();
        if (!targetPath) {
            setErrorMsg("请输入有效的项目绝对路径");
            return;
        }

        setLoading(true);
        setErrorMsg('');

        try {
            const res = await loadProject(targetPath);
            if (res.success) {
                setProjectPath(targetPath);
                addRecentProject(targetPath);
                setBookTitle(res.book_title || targetPath.split(/[/\\]/).pop() || null);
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
        if (isMobile) setMobileTxtBusy(true);
        else setLoading(true);
        try {
            const projectName = sanitizeTxtFileName(bookTitle || projectPath.split(/[/\\]/).pop() || '小说导出');
            if (isMobile) {
                const shouldContinue = await appConfirm({
                    title: '选择保存位置',
                    message: '接下来会打开系统保存面板。请选择保存位置并确认，Android/iOS 会对你选中的这个 TXT 文件授权写入；如果系统弹出确认，请点击允许或保存。',
                    variant: 'info',
                    confirmText: '继续导出',
                    cancelText: '取消',
                });
                if (!shouldContinue) return;
            }

            const targetFilePath = await save({
                filters: [{ name: 'Text', extensions: ['txt'] }],
                defaultPath: `《${projectName}》.txt`,
            });
            if (targetFilePath) {
                const res = isMobile
                    ? await buildProjectTxt(projectPath)
                    : await exportProjectToTxt(projectPath, targetFilePath);
                if (res.success) {
                    if (isMobile) {
                        await writeTextFile(targetFilePath, res.data || '');
                    }
                    await appAlert({ title: '导出成功', message: '项目已成功导出为 TXT 文件。', variant: 'success' });
                } else {
                    await appAlert({ title: '导出错误', message: `导出失败：${res.error}`, variant: 'error' });
                }
            }
        } catch (e: any) {
            await appAlert({ title: '导出异常', message: formatExportError(e, isMobile), variant: 'error' });
        } finally {
            if (isMobile) setMobileTxtBusy(false);
            else setLoading(false);
        }
    };

    const beginEditTitle = () => {
        setTitleDraft(bookTitle || '');
        setIsEditingTitle(true);
    };

    const cancelEditTitle = () => {
        setTitleDraft(bookTitle || '');
        setIsEditingTitle(false);
    };

    const handleSaveTitle = async () => {
        if (!projectPath) return;
        const nextTitle = titleDraft.trim();
        if (!nextTitle) {
            await appAlert({ title: '书名不能为空', message: '请输入新的书名后再保存。', variant: 'warning' });
            return;
        }
        if (nextTitle === (bookTitle || '').trim()) {
            setIsEditingTitle(false);
            return;
        }

        setTitleSaving(true);
        try {
            const res = await updateProjectBookTitle(projectPath, nextTitle);
            if (!res.success) {
                await appAlert({ title: '修改失败', message: res.error || '后端未返回具体错误。', variant: 'error' });
                return;
            }
            const savedTitle = (res.data || nextTitle).trim();
            setBookTitle(savedTitle);
            setTitleDraft(savedTitle);
            setIsEditingTitle(false);
            if (isMobile) {
                void refreshMobileProjects();
            }
            await appAlert({ title: '书名已更新', message: `当前项目书名已改为《${savedTitle}》。`, variant: 'success' });
        } catch (e: any) {
            await appAlert({ title: '修改异常', message: String(e?.message || e), variant: 'error' });
        } finally {
            setTitleSaving(false);
        }
    };

    const refreshMobileProjects = async () => {
        setMobileProjects(await listMobileProjects());
    };

    const handleExportMobileBackup = async () => {
        if (!projectPath) return;
        setMobileBackupBusy(true);
        try {
            const result = await exportMobileProjectBackup(projectPath);
            if (result?.path) {
                await appAlert({ title: '备份成功', message: `备份已生成：${result.path}`, variant: 'success' });
            }
        } catch (e: any) {
            await appAlert({ title: '备份错误', message: `备份失败：${e.message || e}`, variant: 'error' });
        } finally {
            setMobileBackupBusy(false);
        }
    };

    const handleImportMobileBackup = async () => {
        setMobileBackupBusy(true);
        try {
            const selected = await open({
                multiple: false,
                filters: [{ name: 'Project Backup', extensions: ['zip'] }],
            });
            if (!selected || typeof selected !== 'string') return;

            const result = await importMobileProjectBackup(selected);
            if (result?.path) {
                await refreshMobileProjects();
                await handleLoadProject(result.path);
                await appAlert({ title: '导入成功', message: `已导入：${result.title || result.name}`, variant: 'success' });
            }
        } catch (e: any) {
            await appAlert({ title: '导入错误', message: `导入失败：${e.message || e}`, variant: 'error' });
        } finally {
            setMobileBackupBusy(false);
        }
    };

    if (isWizardOpen) {
        return <ProjectWizard onCancel={() => setIsWizardOpen(false)} />;
    }

    return (
        <div className="h-full w-full flex items-center justify-center p-2 sm:p-6 relative">
            {/* 毛玻璃特效背景装饰 */}
            <div className="absolute inset-0 overflow-hidden pointer-events-none">
                <div className="absolute -top-[10%] -left-[10%] w-[40%] h-[40%] bg-primary/20 blur-[100px] rounded-full" />
                <div className="absolute -bottom-[20%] -right-[10%] w-[50%] h-[50%] bg-accent/20 blur-[100px] rounded-full" />
            </div>

            <motion.div
                initial={{ opacity: 0, scale: 0.95, y: 20 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                transition={{ duration: 0.5, type: 'spring', damping: 25 }}
                className="glass-panel w-full max-w-3xl rounded-2xl sm:rounded-3xl p-5 sm:p-10 md:p-14 shadow-2xl relative z-10 border border-white/10 dark:border-white/5 max-h-full overflow-y-auto"
            >
                <div className="text-center mb-8 sm:mb-10">
                    <div className="w-14 h-14 sm:w-16 sm:h-16 bg-primary/10 rounded-2xl mx-auto flex items-center justify-center mb-5 sm:mb-6 shadow-inner ring-1 ring-primary/20">
                        <Database className="w-8 h-8 text-primary" />
                    </div>
                    <h2 className="text-2xl sm:text-3xl font-bold tracking-tight mb-3">AI 小说工作区</h2>
                    <p className="text-muted-foreground text-sm tracking-widest font-semibold">项目管理中心</p>
                </div>

                {projectPath ? (
                    <div className="space-y-6">
                        <div className="bg-primary/5 border border-primary/20 rounded-2xl p-6 text-center space-y-4">
                            <div className="flex items-center justify-center space-x-2 text-primary">
                                <FolderOpen className="w-5 h-5" />
                                <span className="font-medium">当前处于活动项目：</span>
                            </div>
                            {!isMobile && (
                                <p className="text-foreground/80 font-mono text-sm break-all bg-background/50 p-3 rounded-lg border border-border/50">
                                    {projectPath}
                                </p>
                            )}
                            {isMobile && (
                                <p className="text-sm text-muted-foreground">
                                    项目已保存在应用内部空间
                                </p>
                            )}

                            {/* 项目元信息卡片 */}
                            {projectMeta && (
                                <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 mt-4">
                                    <div className="bg-background/60 rounded-xl p-3 border border-border/30">
                                        <Layers className="w-4 h-4 text-primary mx-auto mb-1" />
                                        <div className="text-lg font-bold text-foreground">{projectMeta.volumeCount}</div>
                                        <div className="text-[10px] text-muted-foreground">卷数</div>
                                    </div>
                                    <div className="bg-background/60 rounded-xl p-3 border border-border/30">
                                        <Hash className="w-4 h-4 text-primary mx-auto mb-1" />
                                        <div className="text-lg font-bold text-foreground">{projectMeta.chapterCount}</div>
                                        <div className="text-[10px] text-muted-foreground">总章数</div>
                                    </div>
                                    <div className="bg-background/60 rounded-xl p-3 border border-border/30">
                                        <BookOpen className="w-4 h-4 text-primary mx-auto mb-1" />
                                        <div className="text-sm sm:text-lg font-bold text-foreground truncate" title={bookTitle || '-'}>
                                            {bookTitle || '-'}
                                        </div>
                                        <div className="text-[10px] text-muted-foreground">书名</div>
                                    </div>
                                </div>
                            )}

                            <div className="rounded-2xl border border-border/40 bg-background/50 p-4 text-left">
                                <div className="mb-2 flex items-center justify-between gap-3">
                                    <div>
                                        <div className="text-xs font-semibold text-muted-foreground">书名</div>
                                        <div className="text-sm font-bold text-foreground truncate" title={bookTitle || '-'}>
                                            {bookTitle || '-'}
                                        </div>
                                    </div>
                                    {!isEditingTitle && (
                                        <button
                                            onClick={beginEditTitle}
                                            className="inline-flex h-9 items-center gap-1.5 rounded-lg bg-secondary px-3 text-xs font-medium text-secondary-foreground transition-colors hover:bg-secondary/80"
                                        >
                                            <Pencil className="h-3.5 w-3.5" />
                                            修改
                                        </button>
                                    )}
                                </div>
                                {isEditingTitle && (
                                    <div className="flex flex-col gap-2 sm:flex-row">
                                        <input
                                            value={titleDraft}
                                            onChange={(e) => setTitleDraft(e.target.value)}
                                            onKeyDown={(e) => {
                                                if (e.key === 'Enter') void handleSaveTitle();
                                                if (e.key === 'Escape') cancelEditTitle();
                                            }}
                                            disabled={titleSaving}
                                            maxLength={80}
                                            className="min-w-0 flex-1 rounded-xl border border-border/60 bg-background px-3 py-2 text-sm font-medium text-foreground outline-none focus:border-primary focus:ring-2 focus:ring-primary/15 disabled:opacity-60"
                                            autoFocus
                                        />
                                        <div className="flex gap-2">
                                            <button
                                                onClick={handleSaveTitle}
                                                disabled={titleSaving}
                                                className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-xl bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:opacity-60 sm:flex-none"
                                            >
                                                {titleSaving ? <Loader2 className="h-4 w-4 animate-spin" /> : <Check className="h-4 w-4" />}
                                                保存
                                            </button>
                                            <button
                                                onClick={cancelEditTitle}
                                                disabled={titleSaving}
                                                className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-xl bg-secondary px-4 py-2 text-sm font-medium text-secondary-foreground transition-colors hover:bg-secondary/80 disabled:opacity-60 sm:flex-none"
                                            >
                                                <X className="h-4 w-4" />
                                                取消
                                            </button>
                                        </div>
                                    </div>
                                )}
                            </div>

                            <div className="flex flex-col justify-center gap-3 sm:flex-row sm:space-x-0 mt-6">
                                <button
                                    onClick={() => setActivePanel('write')}
                                    className="px-6 py-2.5 bg-primary text-primary-foreground rounded-xl text-sm font-medium hover:bg-primary/90 transition-all shadow-md shadow-primary/20 flex items-center"
                                >
                                    <FileText className="w-4 h-4 mr-2" />
                                    前往写作
                                </button>
                                <button
                                        onClick={handleExportTxt}
                                        disabled={isMobile ? mobileTxtBusy : loading}
                                        className="px-6 py-2.5 bg-accent/20 text-accent-foreground border border-accent/30 rounded-xl text-sm font-medium hover:bg-accent/30 transition-all flex items-center justify-center disabled:opacity-60"
                                    >
                                        <Download className="w-4 h-4 mr-2" />
                                        {isMobile && mobileTxtBusy ? '处理中...' : '导出 TXT'}
                                </button>
                                {isMobile && (
                                    <button
                                        onClick={handleExportMobileBackup}
                                        disabled={mobileBackupBusy}
                                        className="px-6 py-2.5 bg-accent/20 text-accent-foreground border border-accent/30 rounded-xl text-sm font-medium hover:bg-accent/30 transition-all flex items-center justify-center disabled:opacity-60"
                                    >
                                        <Download className="w-4 h-4 mr-2" />
                                        {mobileBackupBusy ? '处理中...' : '导出备份'}
                                    </button>
                                )}
                                <button
                                    onClick={() => setProjectPath(null)}
                                    className="px-6 py-2.5 bg-secondary text-secondary-foreground rounded-xl text-sm font-medium hover:bg-secondary/80 transition-all flex items-center justify-center"
                                >
                                    <Settings className="w-4 h-4 mr-2" />
                                    切换项目
                                </button>
                            </div>
                        </div>
                    </div>
                ) : (
                    <div className="space-y-6">
                        {!isMobile && (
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
                                            onKeyDown={(e) => { if (e.key === 'Enter') handleLoadProject(); }}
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
                        )}

                        {isMobile && (
                            <div className="space-y-3">
                                <div className="flex items-center justify-between">
                                    <div className="text-sm font-semibold text-foreground/90">应用内部项目</div>
                                    <button
                                        onClick={refreshMobileProjects}
                                        className="rounded-lg bg-secondary px-3 py-2 text-xs font-medium text-secondary-foreground"
                                    >
                                        刷新
                                    </button>
                                </div>
                                {mobileProjects.length === 0 ? (
                                    <div className="rounded-2xl border border-dashed border-border/70 bg-muted/20 p-5 text-center text-sm text-muted-foreground">
                                        暂无内部项目，先初始化一个新世界。
                                    </div>
                                ) : (
                                    <div className="space-y-2">
                                        {mobileProjects.map((project) => (
                                            <button
                                                key={project.path}
                                                onClick={() => handleLoadProject(project.path)}
                                                disabled={loading}
                                                className="w-full rounded-2xl border border-border/50 bg-background/60 p-4 text-left transition-colors hover:border-primary/40 hover:bg-primary/5"
                                            >
                                                <div className="flex items-start justify-between gap-3">
                                                    <div className="min-w-0">
                                                        <div className="truncate font-semibold text-foreground">{project.title || project.name}</div>
                                                        <div className="mt-1 text-xs text-muted-foreground">
                                                            {project.volume_count} 卷 / {project.chapter_count} 章
                                                        </div>
                                                    </div>
                                                    <FolderOpen className="h-5 w-5 shrink-0 text-primary" />
                                                </div>
                                            </button>
                                        ))}
                                    </div>
                                )}
                            </div>
                        )}

                        {errorMsg && (
                            <motion.div
                                initial={{ opacity: 0, height: 0 }}
                                animate={{ opacity: 1, height: 'auto' }}
                                className="p-4 bg-destructive/10 text-destructive text-sm rounded-xl border border-destructive/20"
                            >
                                {errorMsg}
                            </motion.div>
                        )}

                        <div className={`grid gap-4 mt-8 ${isMobile ? 'grid-cols-1' : 'grid-cols-2'}`}>
                            {!isMobile && (
                                <button
                                    onClick={() => handleLoadProject()}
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
                            )}

                            <button
                                onClick={() => setIsWizardOpen(true)}
                                className="w-full py-4 bg-secondary/80 text-secondary-foreground rounded-xl font-medium hover:bg-secondary hover:-translate-y-0.5 transition-all shadow-md flex items-center justify-center group"
                            >
                                <Plus className="w-5 h-5 mr-2 group-hover:rotate-90 transition-transform" />
                                初始化新世界
                            </button>
                            {isMobile && (
                                <button
                                    onClick={handleImportMobileBackup}
                                    disabled={mobileBackupBusy}
                                    className="w-full py-4 bg-accent/20 text-accent-foreground border border-accent/30 rounded-xl font-medium hover:bg-accent/30 hover:-translate-y-0.5 transition-all shadow-md flex items-center justify-center group disabled:opacity-60"
                                >
                                    <Upload className="w-5 h-5 mr-2 group-hover:-translate-y-0.5 transition-transform" />
                                    {mobileBackupBusy ? '处理中...' : '导入备份'}
                                </button>
                            )}
                        </div>

                        {/* 最近打开的项目 */}
                        {!isMobile && recentProjects.length > 0 && (
                            <div className="mt-8 pt-6 border-t border-border/30">
                                <div className="flex items-center gap-2 mb-4 text-muted-foreground">
                                    <Clock className="w-4 h-4" />
                                    <span className="text-sm font-semibold">最近打开的项目</span>
                                </div>
                                <div className="space-y-2">
                                    {recentProjects.map((path) => (
                                        <button
                                            key={path}
                                            onClick={() => handleLoadProject(path)}
                                            disabled={loading}
                                            className="w-full text-left px-4 py-3 bg-muted/30 hover:bg-muted/60 border border-border/30 hover:border-primary/30 rounded-xl transition-all group flex items-center"
                                        >
                                            <FolderOpen className="w-4 h-4 text-muted-foreground group-hover:text-primary mr-3 shrink-0 transition-colors" />
                                            <span className="text-sm text-foreground/80 group-hover:text-foreground font-mono truncate transition-colors">
                                                {path}
                                            </span>
                                        </button>
                                    ))}
                                </div>
                            </div>
                        )}
                    </div>
                )}
            </motion.div>
        </div>
    );
}
