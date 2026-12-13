import type { AiQualityReviewReport, ChapterContextPreview, GenericResult, SkillMeta } from './api';

export const WRITING_PROMPT_VERSION = 'novel_ai_writer.write.v3.0';

// Streamed text is a preview. Commit exactly one complete final story only
// after the command succeeds, even if some or all token events were dropped.
export function completedAgentStory(result: GenericResult, stopped: boolean): string | null {
    if (stopped || !result.success || typeof result.data !== 'string') return null;
    const story = /^\s*<story>([\s\S]*?)<\/story>\s*$/i.exec(result.data)?.[1].trim();
    return story && !/<\/?story>/i.test(story) ? story : null;
}

// The runtime rebuilds the reading scope and evidence from the current book.
// Only pass the confirmed edits and chapter identity back across the bridge.
export function buildChapterConfirmation(preview: ChapterContextPreview) {
    const chapter = preview.current_chapter;
    const contract = preview.chapter_contract;
    return {
        context_pack_version: preview.context_pack_version,
        schema: preview.schema,
        current_chapter: {
            volume_title: chapter?.volume_title,
            volume_folder: chapter?.volume_folder,
            chapter_title: chapter?.chapter_title,
            chapter_id: chapter?.chapter_id,
            chapter_filename: chapter?.chapter_filename,
            chapter_index: chapter?.chapter_index,
        },
        chapter_contract: {
            volume_title: contract?.volume_title,
            chapter_title: contract?.chapter_title,
            chapter_index: contract?.chapter_index,
            target_words: contract?.target_words,
            scene_function: contract?.scene_function,
            emotional_target: contract?.emotional_target,
            required_beats: contract?.required_beats,
            forbidden_moves: contract?.forbidden_moves,
            ending_hook: contract?.ending_hook,
        },
        source_refs: {
            writing_prompt_version: WRITING_PROMPT_VERSION,
            contract_confirmed_at: preview.source_refs?.contract_confirmed_at,
        },
        budget: { hash: preview.budget?.hash },
    };
}

export interface AiQualityReviewHistoryItem {
    id: string;
    checkedAt: string;
    contentHash: string;
    contentChars: number;
    localStatus: string;
    status: string;
    score: number;
    summary: string;
    issues: Array<{
        code: string;
        severity: string;
        message: string;
        evidence?: string;
        suggested_action?: string;
    }>;
    suggested_actions: string[];
    missing_required_beats: string[];
}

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
    aiReviewHistory?: AiQualityReviewHistoryItem[];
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

const evidenceRules = `只用当前章之前可见的原文核实前情。大纲、章节契约和全书方向只约束写作计划，不能证明某事已经发生或角色已经知情。
角色能说出或据以行动的秘密，须有 character_knowledge 中该角色的明确记录、本人快照 secrets_known 或前文披露证据。角色在场、同名、别名相似、读者知情都不能单独证明角色知情。
closed_plot_threads 中已回收或失效的线索不得写回未解状态。若本章要揭露新信息，写清谁通过什么途径得知。
没有命中、工具出错、来源冲突或片段不足，都应保留为未知。可以描写角色的猜测或核实过程，不能把猜测当成已确认前情。`;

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

const truncatePromptText = (value: string | undefined, maxChars: number) => {
    const text = (value || '').trim();
    if (text.length <= maxChars) return text;
    return `${text.slice(0, maxChars)}...`;
};

const summarizeAiReviewHistory = (history?: AiQualityReviewHistoryItem[]) => {
    const effectiveHistory = (history || [])
        .filter(item => (
            item.status !== 'pass'
            || item.issues.length > 0
            || item.missing_required_beats.length > 0
            || item.suggested_actions.length > 0
        ))
        .slice(-5);

    if (effectiveHistory.length === 0) return '';

    const blocks = effectiveHistory.map((item, index) => {
        const issueLines = item.issues.slice(0, 4).map((issue, issueIndex) => {
            const parts = [
                `${issueIndex + 1}. [${issue.severity}] ${issue.code}`,
                `问题：${truncatePromptText(issue.message, 220)}`,
            ];
            if (issue.evidence) parts.push(`证据：${truncatePromptText(issue.evidence, 220)}`);
            if (issue.suggested_action) parts.push(`建议：${truncatePromptText(issue.suggested_action, 180)}`);
            return parts.join('\n      ');
        });
        const missingBeats = item.missing_required_beats.length > 0
            ? `\n   历史缺失必写点：${item.missing_required_beats.slice(0, 6).map(beat => truncatePromptText(beat, 120)).join('；')}`
            : '';
        const suggestions = item.suggested_actions.length > 0
            ? `\n   历史建议：${item.suggested_actions.slice(0, 4).map(action => truncatePromptText(action, 140)).join('；')}`
            : '';
        return [
            `${index + 1}. ${item.checkedAt} · AI状态 ${item.status} · ${item.score}/100 · 草稿hash=${item.contentHash}`,
            `   摘要：${truncatePromptText(item.summary, 260)}`,
            missingBeats,
            issueLines.length > 0 ? `\n   历史问题：\n      ${issueLines.join('\n      ')}` : '',
            suggestions,
        ].join('');
    }).join('\n');

    return `\n## 历史 AI 质检防回归（必须同时处理）\n以下是本章早前 AI 复检留下的问题，可能来自旧稿或上一轮修订。它们不是新的事实源，但都是防回归约束：本次修复不得重新引入这些问题；若当前草稿已经修好，也要保持已修好的状态。\n${blocks}\n`;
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
1. 上下文已载入。查证阶段按需调用本轮提供的工具。收到正文写作指令后，直接依据已有资料撰写。
2. 'project_bible' 是初始化时确认的全书方向，约束题材、核心冲突、主题表达、主角弧线、结局方向和本卷定位。
3. 'chapter_contract'、'opening_bridge'、'continuity_facts'、'context_gaps' 是本章写作的核心契约。
4. 遇到 'context_gaps' 或未确认信息，只能按缺口处理，不得自行补设定。

${evidenceRules}

## 写作风格建议
1. **翻页续写**：把最近一章当作同一段连续正文来读；若 previous_chapters 最近章节 content_mode=full_content，优先依据完整前文续写，而不是只抓 opening_bridge.previous_tail_excerpt 的关键词。
2. **开头接缝**：按 opening_bridge.recommended_opening_moves 起笔，从上一章最后动作的结果、人物即时反应、未完成问题或新信息推进开始。
3. **禁止回放**：不得复述 opening_bridge.must_not_repeat，不得使用 opening_bridge.forbidden_opening_moves 中的重新铺场、重复环境远景、重新介绍人物或输出章节号/标题。
4. **结尾处理**：章节结尾随情节自然收束，按 'ending_hook' 落成正在发生的戏剧变化：新证据显露、外部压力逼近、人物做出不可逆选择并承担即时后果，或关系/状态发生可感知变化。
5. **禁止备忘录式章尾**：最后一两段不得只写“明天/下午/今晚去某地、调查某事、见某人”的行程安排；计划可以出现，但最后落点必须有现场动作、感官细节、冲突压力或新信息，不要停在“他去废宅”这种任务句。
6. **描写克制**：环境、心理、气氛描写服务于情节推进；章首若写环境，只写角色此刻注意到的新变化。
7. **内容翔实**：动作、对话、选择要具体，角色行为逻辑清晰。
8. **章节一体性**：本章应像长篇连续阅读中的一段，而非独立短篇。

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
        aiReviewHistory,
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
${summarizeAiReviewHistory(aiReviewHistory)}

## 待修订草稿
下面是当前编辑器里的旧稿。它不是事实源；它只是可保留、可改写、可补写的草稿。
\`\`\`text
${currentDraft.trim()}
\`\`\`

## 修复原则
1. 最高事实源仍是用户确认后的上下文包，尤其是 'project_bible'、'chapter_contract'、'opening_bridge'、'continuity_facts'、'context_gaps'。
2. 优先修复本地质检和 AI 复检问题：缺失必写点、开头承接不足、章尾备忘录化、状态/伏笔/时间线冲突、人物名称/身份不一致、禁写内容、截断、复读、工程提示泄漏。
3. 历史 AI 质检中出现过的问题视为防回归约束；即使当前报告没有再次列出，也不得重新制造同类错误。
4. 保留旧稿中合格的场景、对白、情绪和节奏；不要为了修复而整章推翻，除非旧稿明显违背契约。
5. 缺失的 required_beats 必须写成正文场景或有效对白，不能用总结式清单带过。
6. 若旧稿与上下文包冲突，以上下文包为准改写；若上下文存在缺口，绕开缺口或保持模糊，不得自行补设定。
7. 修复后正文应是完整连贯的一章，而不是补丁清单、审稿意见或改写说明。

${evidenceRules}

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

    return `你是一个长篇小说写作 Agent。后端已提供本章上下文包。查证时只调用工具，进入写作或修订阶段后只输出完整正文。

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
9. 'chapter_contract.ending_hook' 必须写成现场里的动作、信息变化、压力逼近或关系转折；不得把章尾收成“明天/下午去某地、调查某事”的任务备忘录。
10. 正文不得输出分析、提纲、读者说明、工具痕迹、Markdown 报告或“我将如何写”等元叙述。

【查证工具，以本轮实际提供的名单为准】
• search_novel_text — 按人物名和事件词检索前文。核对返回的卷、文件、行号及原文片段，必要时换用别名或关键词缩短查询。
• get_outline — 查看本章范围内的大纲，区分创作计划和已发生的事实。
• search_knowledge — 搜索知识库中的人物、势力、地点、体系等设定详情。
• list_chapters — 查看可用的前文章节列表。
• read_chapter — 使用检索命中的卷和文件核对前后文，避免反复读取同一章。
• list_arc_summaries — 查看可用的历史摘要。
• read_arc_summary — 读取具体摘要内容。
• get_character_profile — 获取角色静态档案和非权威状态提示。
• get_character_state — 获取角色在指定章节的权威状态快照。
• get_character_knowledge — 按准确角色名核实已知事实和披露来源，不能用角色档案代替知情记录。
• get_story_state — 读取本章之前已确认且原文版本仍有效的动态状态与变化记录，可按 category、name、query、last_n 筛选，按返回的 source_ref、行号和 evidence 回查来源。
• get_character_relationships — 获取角色关系及关系动态。
• get_active_plot_threads — 获取当前活跃的伏笔/剧情线。
• get_timeline — 获取故事时间线事件。
${hasSkills ? `• query_writing_skill — 查询已激活 skill，产出本章可执行写作指令，不要只罗列泛泛技巧。
• get_writing_style_guide — 获取已激活 skill 的整体风格基调和禁用写法。` : ''}

${hasSkills ? `【写作技能（已激活，按优先级排序）】
${skillList}
规则：P1 优先级最高；多个 skill 冲突时优先 P1，其次 P2/P3。若“本书风格”skill 存在并排在 P1，必须优先保持本书已形成的叙事口吻和节奏，再吸收其他 skill 的局部技巧。

` : ''}【自主查证】
先从章节契约和上下文中找出影响情节的疑点，再选择最能核实它的工具。若有前文，使用 search_novel_text 查具体的人物和事件。需要更多上下文时可从命中行附近回读，涉及秘密时核实角色知情范围。沿用已有的查证结果，避免反复查询。
${hasSkills ? '把适用的写作技巧转化为本章执行指令，落实到节奏、对白和场景。' : ''}
查证充分或已无更多依据时，调用 finish_research 结束查证。summary 用 600 字以内概括已核实的事实和仍不确定之处。sources 是字符串数组，逐条照录检索结果中的“卷目录/文件名.md”或“卷目录/文件名.md:起行-止行”。有命中时至少引用一条。无可用前文时传空数组，保留未知，禁止虚构来源。
收到正文写作或修订指令时停止查证。没有提供工具时直接使用已有证据。

【风格建议】
• 开头像翻页续写：承接上一章最后动作的下一拍，不复述上一章，不重新拉远景。
• 章节结尾自然断章，落在正在发生的戏剧变化上；避免机械悬念、总结腔和“明天去某地”的备忘录式章尾。
• 描写克制，动作、对话和选择推动情节。
• 风格建议不能覆盖硬性事实规则；若冲突，优先服从事实规则。
• 最终输出时只写 <story>...</story>，标签外不要输出任何内容。`;
}
