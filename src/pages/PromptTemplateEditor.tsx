import React, { useState } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { Save, RotateCcw, FileCode2, Sparkles, BookOpenText, Palette, Zap } from 'lucide-react';
import { cn } from '../lib/utils';

/**
 * 提示词模板类型定义
 */
interface PromptTemplate {
    id: string;
    label: string;
    icon: React.ElementType;
    description: string;
    content: string;
    defaultContent: string;
}

/**
 * 默认系统提示词 (从 Python templates.py 迁移)
 */
const DEFAULT_SYSTEM = `你是一位专业的小说作家AI助手，正在创作《{novel_title}》。

## 写作风格要求
{style_profile}

## 当前进度
你正在写作第{current_volume}卷第{current_chapter}章，全书共计划{total_chapters}章。
当前完成度：{completion_percent:.1f}%
当前阶段：{phase}

## 节奏指导
{rhythm_guidance}

## 写作原则
1. 严格遵循风格配置，保持文笔统一
2. 直接输出自然的故事内容。
3. 参考前文摘要和知识库，确保剧情连贯
4. 根据当前进度调整节奏，合理安排伏笔
5. 人物性格、说话方式必须与前文一致
6. 世界观设定、能力体系必须保持一致`;

const DEFAULT_WRITING = `## 本章大纲
标题：{chapter_title}
剧情概要：{chapter_summary}
关键事件：{key_events}
涉及人物：{characters}
本章目标：{goals}

## 前文摘要
{compressed_history}

## 近期章节回顾
{recent_chapters_summary}

## 相关知识库条目
{relevant_knowledge}

## 上一章结尾
{previous_chapter_ending}

## 后续章节走向
{next_chapters_outline}

请根据以上信息，创作本章内容。

## 写作要求
1. 自然衔接上一章结尾，开头要有过渡
2. 完成本章大纲中的所有关键事件
3. 保持与前文一致的写作风格和语气
4. 本章结尾要为下一章的剧情做好铺垫
5. 字数目标：{target_words}字左右`;

const DEFAULT_STYLE = `叙事视角：{narrative_perspective}
语言风格：{language_style}
描写密度：{description_density}
对话比例：{dialogue_ratio}
整体语气：{tone}
叙事节奏：{pacing}
词汇水平：{vocabulary_level}

### 风格描述
{source_description}

### 特殊写作指导
{special_instructions}`;

const DEFAULT_RHYTHM = `【开篇阶段 0-10%】
重点：世界观介绍、主要人物登场、核心矛盾引入
节奏：舒缓，给读者适应时间
注意：不要急于推进剧情，先建立代入感

---
【发展阶段 10-40%】
重点：矛盾铺垫、人物成长、支线展开
节奏：稳步推进，张弛有度
注意：埋设伏笔，为高潮做准备

---
【高潮阶段 40-80%】
重点：冲突爆发、剧情反转、情感高峰
节奏：紧凑，保持张力
注意：回收部分伏笔，制造惊喜

---
【结局阶段 80-100%】
重点：伏笔回收、矛盾解决、情感收束
节奏：先紧后缓，给读者释放空间
注意：确保所有重要伏笔都有交代`;

/**
 * 提示词模板编辑页面
 * 完整迁移了 Python 项目中的 system / writing / style / rhythm 四大模板
 */
export function PromptTemplateEditor() {
    const [templates, setTemplates] = useState<PromptTemplate[]>([
        {
            id: 'system',
            label: '系统提示词',
            icon: Sparkles,
            description: '定义 AI 角色、写作原则和全局上下文信息',
            content: DEFAULT_SYSTEM,
            defaultContent: DEFAULT_SYSTEM,
        },
        {
            id: 'writing',
            label: '写作指令模板',
            icon: BookOpenText,
            description: '每章写作时注入的章节大纲、前文摘要和约束规则',
            content: DEFAULT_WRITING,
            defaultContent: DEFAULT_WRITING,
        },
        {
            id: 'style',
            label: '风格配置模板',
            icon: Palette,
            description: '控制叙事视角、语言风格、描写密度和对话比例等',
            content: DEFAULT_STYLE,
            defaultContent: DEFAULT_STYLE,
        },
        {
            id: 'rhythm',
            label: '节奏指导模板',
            icon: Zap,
            description: '根据故事进度自动调整写作节奏（开篇/发展/高潮/结尾）',
            content: DEFAULT_RHYTHM,
            defaultContent: DEFAULT_RHYTHM,
        },
    ]);

    const [activeId, setActiveId] = useState('system');
    const [saved, setSaved] = useState(false);

    const activeTemplate = templates.find(t => t.id === activeId)!;
    const isModified = activeTemplate.content !== activeTemplate.defaultContent;

    const handleContentChange = (newContent: string) => {
        setTemplates(prev => prev.map(t =>
            t.id === activeId ? { ...t, content: newContent } : t
        ));
    };

    const handleReset = () => {
        setTemplates(prev => prev.map(t =>
            t.id === activeId ? { ...t, content: t.defaultContent } : t
        ));
    };

    const handleSave = () => {
        // 未来通过 Tauri command 持久化到 config/prompts.yaml
        setSaved(true);
        setTimeout(() => setSaved(false), 2000);
    };

    return (
        <div className="h-full flex space-x-6">
            {/* 左侧模板类型切换列表 */}
            <div className="w-72 h-full flex flex-col glass-panel rounded-2xl overflow-hidden border border-border/50 shadow-lg">
                <div className="p-4 border-b border-border/50 bg-muted/20">
                    <h3 className="font-semibold text-foreground flex items-center text-sm">
                        <FileCode2 className="w-4 h-4 mr-2 text-primary" />
                        提示词模板系统
                    </h3>
                    <p className="text-xs text-muted-foreground mt-1">从 Python 项目迁移并可视化管理</p>
                </div>
                <div className="flex-1 overflow-y-auto p-3 space-y-2 no-scrollbar">
                    {templates.map(t => {
                        const Icon = t.icon;
                        const isActive = t.id === activeId;
                        const tModified = t.content !== t.defaultContent;

                        return (
                            <button
                                key={t.id}
                                onClick={() => setActiveId(t.id)}
                                className={cn(
                                    "w-full text-left p-3 rounded-xl transition-all duration-200 relative group",
                                    isActive
                                        ? "bg-primary/10 border border-primary/20 shadow-sm"
                                        : "hover:bg-muted border border-transparent"
                                )}
                            >
                                <div className="flex items-center">
                                    <Icon className={cn("w-4 h-4 mr-2 flex-shrink-0", isActive ? "text-primary" : "text-muted-foreground")} />
                                    <span className={cn("font-medium text-sm", isActive ? "text-primary" : "text-foreground")}>{t.label}</span>
                                    {tModified && (
                                        <span className="ml-auto w-2 h-2 rounded-full bg-amber-500 flex-shrink-0" title="已修改" />
                                    )}
                                </div>
                                <p className="text-xs text-muted-foreground mt-1 leading-relaxed pl-6">{t.description}</p>
                            </button>
                        );
                    })}
                </div>
            </div>

            {/* 右侧编辑器 */}
            <div className="flex-1 h-full glass-panel rounded-2xl overflow-hidden border border-border/50 shadow-lg flex flex-col">
                {/* 工具栏 */}
                <div className="p-4 border-b border-border/50 bg-muted/20 flex items-center justify-between shrink-0">
                    <div className="flex items-center space-x-3">
                        <span className="px-2.5 py-1 bg-primary/10 text-primary text-xs font-bold rounded-md uppercase tracking-wider">
                            {activeTemplate.label}
                        </span>
                        {isModified && (
                            <span className="text-xs text-amber-500 font-medium">● 已修改</span>
                        )}
                    </div>

                    <div className="flex items-center space-x-2">
                        <button
                            onClick={handleReset}
                            disabled={!isModified}
                            className="flex items-center px-3 py-1.5 text-xs font-medium bg-secondary text-secondary-foreground rounded-lg hover:bg-secondary/80 transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
                        >
                            <RotateCcw className="w-3 h-3 mr-1.5" />
                            恢复默认
                        </button>
                        <button
                            onClick={handleSave}
                            className="flex items-center px-4 py-1.5 text-xs font-medium bg-primary text-primary-foreground rounded-lg hover:bg-primary/90 transition-colors shadow-md shadow-primary/20"
                        >
                            <Save className="w-3 h-3 mr-1.5" />
                            {saved ? '✓ 已保存' : '保存模板'}
                        </button>
                    </div>
                </div>

                {/* 编辑区域 */}
                <AnimatePresence mode="wait">
                    <motion.div
                        key={activeId}
                        initial={{ opacity: 0, y: 5 }}
                        animate={{ opacity: 1, y: 0 }}
                        exit={{ opacity: 0, y: -5 }}
                        transition={{ duration: 0.2 }}
                        className="flex-1 p-6 overflow-y-auto no-scrollbar"
                    >
                        <div className="mb-4">
                            <p className="text-sm text-muted-foreground">
                                使用 <code className="px-1.5 py-0.5 bg-muted rounded text-xs font-mono">{'{变量名}'}</code> 语法插入动态内容。编辑完成后点击"保存模板"以持久化。
                            </p>
                        </div>
                        <textarea
                            value={activeTemplate.content}
                            onChange={(e) => handleContentChange(e.target.value)}
                            spellCheck={false}
                            className="w-full min-h-[500px] bg-background/50 border border-border/60 rounded-xl p-5 font-mono text-sm leading-relaxed focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/10 resize-none transition-all"
                        />
                    </motion.div>
                </AnimatePresence>
            </div>
        </div>
    );
}
