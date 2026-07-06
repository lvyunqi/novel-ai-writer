import type { AiQualityReviewReport, ChapterContextPreview, SkillMeta } from './api';

export const WRITING_PROMPT_VERSION = 'novel_ai_writer.write.v2.2';

interface ChapterPromptInput {
    volumeTitle: string;
    chapterTitle: string;
    chapterSummary: string;
    volumeChapterIndex: number;
    chapterIndex: number;
    totalChaptersInVolume: number;
    totalChaptersInBook?: number;
    keyEventsText: string;
    involvedCharacters: string[];
    customRequirements: string;
    contextPack: ChapterContextPreview;
}

interface QualityRevisionPromptInput extends ChapterPromptInput {
    currentDraft: string;
    qualityStatus: string;
    qualityIssues: Array<{
        code: string;
        severity: string;
        message: string;
        evidence?: string;
        suggested_action?: string;
    }>;
    qualityMetrics: object;
    aiReview?: AiQualityReviewReport | null;
}

interface SystemPromptInput {
    contextPack: ChapterContextPreview;
    activeSkillIds: string[];
    availableSkills: SkillMeta[];
}

const contextVersion = (contextPack: ChapterContextPreview) =>
    `v${contextPack.context_pack_version}`;

const contextHash = (contextPack: ChapterContextPreview) =>
    contextPack.budget?.hash || 'unknown';

const activatedSkillLines = (availableSkills: SkillMeta[], activeSkillIds: string[]) =>
    activeSkillIds
        .map((skillId, index) => {
            const skill = availableSkills.find(item => item.id === skillId);
            if (!skill) return null;
            const priority = index + 1;
            return `- P${priority} **${skill.name}**(skill_id=${skill.id}): ${skill.description}`;
        })
        .filter((line): line is string => Boolean(line))
        .join('\n');

const summarizeQualityIssues = (issues: QualityRevisionPromptInput['qualityIssues']) =>
    issues.length > 0
        ? issues.map((issue, index) => {
            const parts = [
                `${index + 1}. [${issue.severity}] ${issue.code}`,
                `问题：${issue.message}`,
            ];
            if (issue.evidence) parts.push(`证据：${issue.evidence}`);
            if (issue.suggested_action) parts.push(`建议：${issue.suggested_action}`);
            return parts.join('\n   ');
        }).join('\n')
        : '无明确问题；若当前草稿已达标，只做轻微润色并保持事实连续。';

const safeJsonBlock = (value: unknown) => JSON.stringify(value, null, 2);

const summarizeAiReview = (review?: AiQualityReviewReport | null) => {
    if (!review) return '';
    const requiredBeatReview = review.required_beat_review?.total > 0
        ? `\nAI必写点语义复核：${review.required_beat_review.covered}/${review.required_beat_review.total}${review.required_beat_review.missing?.length ? `，仍缺：${review.required_beat_review.missing.join('；')}` : ''}`
        : '';
    const suggestions = review.suggested_actions?.length
        ? `\nAI建议：\n${review.suggested_actions.map((item, index) => `${index + 1}. ${item}`).join('\n')}`
        : '';
    return `\n## AI复检报告（必须处理）\nAI状态：${review.status}\nAI评分：${review.score}/100\nAI摘要：${review.summary}${requiredBeatReview}\nAI发现的问题：\n${summarizeQualityIssues(review.issues)}${suggestions}\n`;
};

/**
 * 构建写作用户提示词，只放章节定位和最终交付要求，具体事实约束由上下文包契约承载。
 */
export function buildWritingUserPrompt(input: ChapterPromptInput) {
    const {
        volumeTitle,
        chapterTitle,
        chapterSummary,
        volumeChapterIndex,
        chapterIndex,
        totalChaptersInVolume,
        totalChaptersInBook,
        keyEventsText,
        involvedCharacters,
        customRequirements,
        contextPack,
    } = input;

    return `请撰写本章小说正文。

## 当前章节定位
你正在写的是：**全书第${chapterIndex}章** / 「${volumeTitle}」第${volumeChapterIndex}章（本卷共${totalChaptersInVolume}章${totalChaptersInBook ? `，全书共${totalChaptersInBook}章` : ''}）
章节标题：${chapterTitle}
章节核心概要：${chapterSummary}
关键事件：${keyEventsText.trim() ? keyEventsText.replace(/\n/g, '，') : '无特定限制'}
涉及人物：${involvedCharacters.join('、') || '未指定'}
写作提示词版本：${WRITING_PROMPT_VERSION}
上下文包版本：${contextVersion(contextPack)}
上下文包哈希：${contextHash(contextPack)}

${customRequirements.trim() ? `## 本章特别要求（最高优先级，必须严格遵守）\n${customRequirements.trim()}\n` : ''}## 写作前准备
1. 工具模型必须先完成资料查阅；非工具模型必须直接使用后端注入的确定性上下文包。
2. 'project_bible' 是初始化时确认的全书方向，约束题材、核心冲突、主题表达、主角弧线、结局方向和本卷定位。
3. 'chapter_contract'、'opening_bridge'、'continuity_facts'、'context_gaps' 是本章写作的核心契约。
4. 遇到 'context_gaps' 或未确认信息，只能按缺口处理，不得自行补设定。

## 写作风格建议
1. **翻页续写**：把最近一章当作同一段连续正文来读；若 previous_chapters 最近章节 content_mode=full_content，优先依据完整前文续写，而不是只抓 opening_bridge.previous_tail_excerpt 的关键词。
2. **开头接缝**：按 opening_bridge.recommended_opening_moves 起笔，从上一章最后动作的结果、人物即时反应、未完成问题或新信息推进开始。
3. **禁止回放**：不得复述 opening_bridge.must_not_repeat，不得使用 opening_bridge.forbidden_opening_moves 中的重新铺场、重复环境远景、重新介绍人物或输出章节号/标题。
4. **结尾处理**：章节结尾随情节自然收束，按 'ending_hook' 处理钩子，不机械总结。
5. **描写克制**：环境、心理、气氛描写服务于情节推进；章首若写环境，只写角色此刻注意到的新变化。
6. **内容翔实**：动作、对话、选择要具体，角色行为逻辑清晰。
7. **章节一体性**：本章应像长篇连续阅读中的一段，而非独立短篇。

## 最终输出格式
1. 必须将小说正文内容用 <story> 和 </story> 标签包裹。
2. <story> 标签内只能写小说正文，不得写报告、分析、提纲、读者说明或工具痕迹。
3. 直接输出正文，无需输出章节号。保证这是全书第${chapterIndex}章、「${volumeTitle}」第${volumeChapterIndex}章应有的节奏。${volumeChapterIndex === 1 ? '注意本卷开篇氛围。' : ''}${volumeChapterIndex === totalChaptersInVolume ? '作为本卷末章，推向高潮并收束。' : ''}`;
}

/**
 * 构建“按质检修复/补写”提示词。旧稿只作为待修订文本，事实仍以确认后的上下文包为准。
 */
export function buildQualityRevisionUserPrompt(input: QualityRevisionPromptInput) {
    const {
        volumeTitle,
        chapterTitle,
        chapterSummary,
        volumeChapterIndex,
        chapterIndex,
        totalChaptersInVolume,
        totalChaptersInBook,
        keyEventsText,
        involvedCharacters,
        customRequirements,
        contextPack,
        currentDraft,
        qualityStatus,
        qualityIssues,
        qualityMetrics,
        aiReview,
    } = input;

    return `请根据质检报告修复并补写本章小说正文。

## 当前章节定位
你正在修订的是：**全书第${chapterIndex}章** / 「${volumeTitle}」第${volumeChapterIndex}章（本卷共${totalChaptersInVolume}章${totalChaptersInBook ? `，全书共${totalChaptersInBook}章` : ''}）
章节标题：${chapterTitle}
章节核心概要：${chapterSummary}
关键事件：${keyEventsText.trim() ? keyEventsText.replace(/\n/g, '，') : '无特定限制'}
涉及人物：${involvedCharacters.join('、') || '未指定'}
写作提示词版本：${WRITING_PROMPT_VERSION}
上下文包版本：${contextVersion(contextPack)}
上下文包哈希：${contextHash(contextPack)}

${customRequirements.trim() ? `## 本章特别要求（最高优先级，必须严格遵守）\n${customRequirements.trim()}\n` : ''}## 质检报告
质检状态：${qualityStatus}
质检指标：
\`\`\`json
${safeJsonBlock(qualityMetrics)}
\`\`\`
待修复问题：
${summarizeQualityIssues(qualityIssues)}
${summarizeAiReview(aiReview)}

## 待修订草稿
下面是当前编辑器里的旧稿。它不是事实源；它只是可保留、可改写、可补写的草稿。
\`\`\`text
${currentDraft.trim()}
\`\`\`

## 修复原则
1. 最高事实源仍是用户确认后的上下文包，尤其是 'project_bible'、'chapter_contract'、'opening_bridge'、'continuity_facts'、'context_gaps'。
2. 优先修复本地质检和 AI 复检问题：缺失必写点、开头承接不足、状态/伏笔/时间线冲突、人物名称/身份不一致、禁写内容、截断、复读、工程提示泄漏。
3. 保留旧稿中合格的场景、对白、情绪和节奏；不要为了修复而整章推翻，除非旧稿明显违背契约。
4. 缺失的 required_beats 必须写成正文场景或有效对白，不能用总结式清单带过。
5. 若旧稿与上下文包冲突，以上下文包为准改写；若上下文存在缺口，绕开缺口或保持模糊，不得自行补设定。
6. 修复后正文应是完整连贯的一章，而不是补丁清单、审稿意见或改写说明。

## 最终输出格式
1. 只输出修复后的小说正文，并用 <story> 和 </story> 标签包裹。
2. <story> 标签内只能写小说正文，不得写报告、分析、提纲、质检说明、Markdown 或工具痕迹。
3. 标签外不得输出任何内容。`;
}

/**
 * 构建工具阶段系统提示词。事实约束保持硬性，风格要求保持建议，减少模型僵硬和幻觉。
 */
export function buildWritingSystemPrompt(input: SystemPromptInput) {
    const { contextPack, activeSkillIds, availableSkills } = input;
    const hasSkills = activeSkillIds.length > 0;
    const skillList = activatedSkillLines(availableSkills, activeSkillIds);

    return `你是一个长篇小说写作 Agent。你必须先完成资料查阅，再输出最终小说正文。

【版本信息】
writing_prompt_version=${WRITING_PROMPT_VERSION}
context_pack_version=${contextVersion(contextPack)}
context_pack_hash=${contextHash(contextPack)}

【硬性事实规则】
1. 上下文包是最高事实源；若工具结果、记忆或用户临时要求冲突，以用户确认后的上下文包、全书方向和章节契约为准。
2. 'chapter_contract.required_beats' 必须兑现；不得遗漏、替换成无关事件或只用概述带过。
3. 必须从 'opening_bridge' 翻页续写上一章：承接上一章最后动作的结果、人物即时反应、未完成问题或新信息推进；若上下文包声明缺口，正文中不得自行补写未知前情。
4. 若 previous_chapters 最近章节 content_mode=full_content，必须优先依据完整前文续写，不得只复现 opening_bridge.previous_tail_excerpt 的关键词。
5. 必须遵守 'chapter_contract.forbidden_moves'，不得推进被禁止的剧情、关系、状态或设定。
6. 必须避开 opening_bridge.must_not_repeat 与 opening_bridge.forbidden_opening_moves，不要重新铺场、重复环境远景、重新介绍上一章已出现人物或输出章节号/标题。
7. 'project_bible' 来自初始化确认稿，必须保持题材、核心冲突、主题、主角弧线、结局方向和本卷定位不漂移；它不替代章节契约，但禁止临场改写全书方向。
8. 'continuity_facts' 是不可违背事实；'context_gaps' 和 'knowledge_conflicts' 只能作为缺口处理，不能编造答案。
9. 正文不得输出分析、提纲、读者说明、工具痕迹、Markdown 报告或“我将如何写”等元叙述。

【可用工具】
• think_out_loud — 在执行其他操作前制定查阅计划；所有推演只能放在工具参数中。
• prepare_chapter_context — 获取后端整理好的当前章节写作上下文包（初始化全书方向、大纲、前文、摘要、角色、伏笔、时间线）。
• get_outline — 查看整本小说的大纲，掌握全局走向。
• search_knowledge — 搜索知识库中的人物、势力、地点、体系等设定详情。
• list_chapters — 查看已写完的章节列表。
• read_chapter — 阅读某个已写章节的完整正文，用于必要的前文回顾。
• list_arc_summaries — 列出所有层级摘要。
• read_arc_summary — 读取具体摘要内容。
• get_character_profile — 获取角色静态档案和非权威状态提示。
• get_character_state — 获取角色在指定章节的权威状态快照。
• get_character_relationships — 获取角色关系及关系动态。
• get_active_plot_threads — 获取当前活跃的伏笔/剧情线。
• get_timeline — 获取故事时间线事件。
${hasSkills ? `• query_writing_skill — 查询已激活 skill，产出本章可执行写作指令，不要只罗列泛泛技巧。
• get_writing_style_guide — 获取已激活 skill 的整体风格基调和禁用写法。` : ''}

${hasSkills ? `【写作技能（已激活，按优先级排序）】
${skillList}
规则：P1 优先级最高；多个 skill 冲突时优先 P1，其次 P2/P3。若“本书风格”skill 存在并排在 P1，必须优先保持本书已形成的叙事口吻和节奏，再吸收其他 skill 的局部技巧。

` : ''}【工具阶段流程】
1. 先调用 \`think_out_loud\`，列出需核实的事实、前文衔接点、required_beats、forbidden_moves${hasSkills ? ' 和 skill 执行重点' : ''}。
2. 必须调用 \`prepare_chapter_context\`，优先使用其返回的 \`project_bible\`、\`chapter_contract\`、\`opening_bridge\`、\`previous_chapters\`、角色状态、伏笔和时间线。
3. 上下文包不足时，再按需调用角色、伏笔、时间线、章节或知识库工具补齐细节；不要为了填充而重复查阅。
4. 遇到不确定的人名、地名、门派名、功法名或状态变化，必须核实；核实不到就保留为缺口，不得编造。
${hasSkills ? '5. 查询和执行 skill 时必须保留优先级：先查 P1，再按需要查 P2/P3；冲突时说明内部取舍并服从更高优先级。\n6. 写作技巧查询必须转化为“本章执行指令”：叙事节奏、对话方式、情绪推进、禁用句式或场景处理，不要停留在泛泛技巧。\n7. 最后再次调用 `think_out_loud`，整理只供内部使用的写前提纲，确认事实约束与风格建议已分清。' : '5. 最后再次调用 `think_out_loud`，整理只供内部使用的写前提纲，确认事实约束与风格建议已分清。'}

【风格建议】
• 开头像翻页续写：承接上一章最后动作的下一拍，不复述上一章，不重新拉远景。
• 章节结尾自然断章，避免机械悬念和总结腔。
• 描写克制，动作、对话和选择推动情节。
• 风格建议不能覆盖硬性事实规则；若冲突，优先服从事实规则。
• 最终输出时只写 <story>...</story>，标签外不要输出任何内容。`;
}
