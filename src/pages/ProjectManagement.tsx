import { useState, useEffect } from 'react';
import { useAppStore } from '../store';
import { motion } from 'framer-motion';
import { FolderOpen, FileText, Plus, ArrowUpRight, Settings, Search, Download, Clock, Upload, Pencil, Check, X, Loader2 } from 'lucide-react';
import { loadProject, updateProjectBookTitle, buildProjectTxt, exportProjectToTxt, listMobileProjects, exportMobileProjectBackup, importMobileProjectBackup, type MobileProjectEntry } from '../lib/api';
import { open, save } from '@tauri-apps/plugin-dialog';
import { writeTextFile } from '@tauri-apps/plugin-fs';
import { invoke } from '@tauri-apps/api/core';
import { ProjectWizard } from './ProjectWizard';
import { InkBook } from '../components/ui/Ink';
import './ProjectManagement.css';
import { MessagesSquare } from 'lucide-react';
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
        <div className="library">
            <div className="library-body">
                <header className="library-cover">
                    <div className="library-intro">
                        <h2 title={bookTitle || undefined}>{projectPath ? bookTitle || '当前作品' : '今天，想写点什么？'}</h2>
                        <p>{projectPath
                            ? projectMeta ? `共 ${projectMeta.volumeCount} 卷 · ${projectMeta.chapterCount} 章` : '当前作品'
                            : '从一句灵感开始，和织梦一起构思、写作、改稿。'}</p>
                        <div className="library-actions">
                            <button className="bg-primary text-primary-foreground" onClick={() => setActivePanel('studio')}>
                                <MessagesSquare size={18} />{projectPath ? '继续对话创作' : '一句话开始创作'}
                            </button>
                            {!projectPath && <button onClick={() => setIsWizardOpen(true)}>
                                <Plus size={18} />新建向导
                            </button>}
                        </div>
                    </div>
                    <InkBook />
                </header>
                {projectPath ? (
                    <div className="library-current">
                        <div>
                            <h3>项目管理</h3>
                            <p className="library-path">
                                {isMobile ? '项目已保存在应用内部空间' : projectPath}
                            </p>
                            <div className="library-title">
                                <div className="flex items-center justify-between gap-3">
                                    <div className="min-w-0">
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

                            <div className="library-actions mt-6">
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
                    <div className="library-open">
                        {!isMobile && (
                            <div className="space-y-3">
                                <h3><label htmlFor="project-directory">打开本地项目</label></h3>
                                <div className="library-location">
                                    <div className="relative flex-1 flex items-center min-w-0">
                                        <FolderOpen className="absolute left-4 text-muted-foreground" size={18} />
                                        <input
                                            type="text" id="project-directory"
                                            value={pathInput}
                                            onChange={(e) => setPathInput(e.target.value)}
                                            onKeyDown={(e) => { if (e.key === 'Enter') handleLoadProject(); }}
                                            placeholder="输入项目的绝对路径，或浏览文件夹"
                                            className="w-full pl-11 pr-3"
                                        />
                                    </div>
                                    <button className="browse-library" title="浏览文件夹" aria-label="浏览文件夹"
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
                                    >
                                        <Search size={17} /><span>浏览</span>
                                    </button>
                                    <button className="load-library" onClick={() => handleLoadProject()} disabled={loading}>
                                        {loading && <Loader2 size={16} className="animate-spin" />}打开项目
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
                                        className="min-h-11 rounded-lg bg-secondary px-3 py-2 text-sm font-medium text-secondary-foreground"
                                    >
                                        刷新
                                    </button>
                                </div>
                                {mobileProjects.length === 0 ? (
                                    <div className="rounded-2xl border border-dashed border-border/70 bg-muted/20 p-5 text-center text-sm text-muted-foreground">
                                        还没有作品，试试对话创作或导入备份。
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

                        {isMobile && (
                                <button
                                    onClick={handleImportMobileBackup}
                                    disabled={mobileBackupBusy}
                                    className="library-import w-full bg-card text-foreground border border-border rounded-xl font-medium hover:bg-secondary flex items-center justify-center group disabled:opacity-60"
                                >
                                    <Upload className="w-5 h-5 mr-2 group-hover:-translate-y-0.5 transition-transform" />
                                    {mobileBackupBusy ? '处理中...' : '导入备份'}
                                </button>
                        )}

                        {/* 最近打开的项目 */}
                        {!isMobile && recentProjects.length > 0 && (
                            <div className="library-recent">
                                <h3><Clock size={17} />最近打开</h3>
                                <div>
                                    {recentProjects.map((path) => (
                                        <button
                                            key={path}
                                            onClick={() => handleLoadProject(path)}
                                            disabled={loading}
                                            className="library-row"
                                        >
                                            <span className="book-spine" aria-hidden="true" />
                                            <span className="min-w-0">
                                                <strong className="block truncate">{path.split(/[\\/]/).filter(Boolean).pop() || path}</strong>
                                                <span className="block truncate text-xs text-muted-foreground">{path}</span>
                                            </span>
                                            <ArrowUpRight size={17} />
                                        </button>
                                    ))}
                                </div>
                            </div>
                        )}
                    </div>
                )}
            </div>
        </div>
    );
}
