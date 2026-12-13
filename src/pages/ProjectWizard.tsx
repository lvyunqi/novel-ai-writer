import { useEffect, useState, useRef } from 'react';
import { motion } from 'framer-motion';
import { Sparkles, Bot, FolderOpen, Check, X, Search, RefreshCw, PenTool, AlertTriangle } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { open } from '@tauri-apps/plugin-dialog';
import { useAppStore } from '../store';
import { getFallbackEndpoint, getFallbackModel, normalizeMaxTokens } from '../lib/llmProviders';
import { createAiProjectInDefaultDir, getDefaultProjectsDir } from '../lib/api';
import { isMobilePlatform } from '../lib/platform';
import { appAlert } from '../components/ui/AppDialog';

type ThemeEntity = Record<string, any> & {
    name: string;
    description: string;
};

type ThemeChapter = {
    title: string;
    summary: string;
    key_events: string[];
    characters_involved: string[];
    scene_function?: string;
    ending_hook?: string;
    continuity_note?: string;
    forbidden_moves?: string[];
};

type ThemeVolume = {
    title: string;
    summary: string;
    chapter_count: number;
    chapters: ThemeChapter[];
    role?: string;
    opening_state?: string;
    turning_point?: string;
    climax?: string;
    ending_handoff?: string;
    character_arc?: string;
    forbidden_moves?: string[];
};

type ProjectThemeData = {
    title: string;
    folder_name: string;
    genre: string;
    core_conflict: string;
    plot_outline: string;
    themes: string[];
    ending_direction: string;
    protagonist_arc: string;
    forbidden_moves: string[];
    target_chapters: number;
    volumes: ThemeVolume[];
    main_characters: ThemeEntity[];
    main_relationships: ThemeEntity[];
    main_factions: ThemeEntity[];
    system_rules: ThemeEntity[];
    key_locations: ThemeEntity[];
    important_items: ThemeEntity[];
    historical_events: ThemeEntity[];
    worldview_elements: ThemeEntity[];
};

type ThemeEntityArrayKey =
    | 'main_characters'
    | 'main_factions'
    | 'system_rules'
    | 'key_locations';

type ProjectThemeParseResult = {
    data: ProjectThemeData;
    source: 'json' | 'markdown';
};

const THEME_GENERATION_PROMPT = `你是一位专业的小说策划师。请根据用户的想法，生成一个可直接用于小说项目初始化的结构化方案。

用户想法：
"{user_idea}"

你必须只输出一个 JSON 数据块。JSON 是系统初始化项目的唯一数据来源，不能省略，也不能被长篇正文挤到末尾。

⚠️ JSON 输出的严格规范（违反任何一条都会导致系统解析失败）：
1. JSON 必须被 \`\`\`json 和 \`\`\` 独占一行包裹
2. \`\`\`json 代码块前后禁止输出任何解释、标题、Markdown 正文或寒暄
3. JSON 中禁止出现任何注释（// 或 /* */）
4. JSON 中所有字符串值内的双引号必须用 \\" 转义，换行必须用 \\n 转义
5. 确保 JSON 是完整闭合的，所有括号和花括号必须正确配对
6. \`\`\`json 代码块在整个回复中只允许出现一次
7. 所有数组字段即使为空也必须输出 []，所有字符串字段即使未知也必须输出 ""
8. volumes 输出 3 到 5 卷；每卷 chapters 输出 3 到 5 个代表性章节即可，chapter_count 写该卷预计总章数
9. 必须给出全书主线、主题、结局方向、主角弧线、禁写事项、分卷职责和卷尾交接，后续卷纲/章纲会依赖这些字段保持连续
10. 字段内容要凝练但可执行，避免超长铺陈导致 JSON 被截断

JSON 结构如下（请严格遵循此结构，不要增减顶层字段）：
\`\`\`json
{
  "title": "小说标题",
  "folder_name": "novel-short-name",
  "genre": "小说类型",
  "core_conflict": "核心冲突描述",
  "plot_outline": "剧情大纲概述",
  "themes": ["主题1", "主题2"],
  "ending_direction": "全书结局方向与最终矛盾解决方式",
  "protagonist_arc": "主角从开局到结局的核心成长/堕落/觉醒弧线",
  "forbidden_moves": ["不能突然改写已确认设定", "不能让关键冲突无代价解决"],
  "target_chapters": 100,
  "volumes": [
    {
      "title": "第一卷标题",
      "summary": "本卷概述",
      "role": "本卷在全书主线中的叙事职责",
      "opening_state": "本卷开局状态",
      "turning_point": "本卷中段核心转折",
      "climax": "本卷高潮事件",
      "ending_handoff": "本卷结尾交给下一卷的悬念/压力/新目标",
      "character_arc": "本卷主要人物弧线",
      "forbidden_moves": ["本卷不能违反的剧情约束"],
      "chapter_count": 20,
      "chapters": [
        {
          "title": "第一章标题",
          "summary": "本章事件概要",
          "key_events": ["事件1", "事件2"],
          "characters_involved": ["人物1", "人物2"],
          "scene_function": "本章在本卷中的功能，如开端/推进线索/情绪反转/高潮前压迫",
          "ending_hook": "本章结尾必须承接到下一章的钩子",
          "continuity_note": "与前后章节的因果衔接说明",
          "forbidden_moves": ["本章不能写偏的事项"]
        }
      ]
    }
  ],
  "main_characters": [{"name": "角色名", "role": "主角", "description": "简要描述", "motivation": "动机"}],
  "main_relationships": [{"name": "关系名", "description": "关系描述"}],
  "main_factions": [{"name": "势力名", "description": "势力描述"}],
  "system_rules": [{"name": "体系名", "description": "体系描述"}],
  "key_locations": [{"name": "地点名", "description": "地点描述"}],
  "important_items": [{"name": "物品名", "description": "物品描述"}],
  "historical_events": [{"name": "事件名", "description": "事件描述"}],
  "worldview_elements": [{"name": "设定名", "description": "设定描述"}]
}
\`\`\``;

const REQUIRED_ARRAY_KEYS = [
    'volumes',
    'main_characters',
    'main_relationships',
    'main_factions',
    'system_rules',
    'key_locations',
    'important_items',
    'historical_events',
    'worldview_elements',
] as const;

const ENTITY_KEY_ALIASES: Record<string, string[]> = {
    main_characters: ['main_characters', 'mainCharacters', 'characters', '主要角色', '核心角色'],
    main_relationships: ['main_relationships', 'mainRelationships', 'relationships', '人物关系', '主要关系'],
    main_factions: ['main_factions', 'mainFactions', 'factions', '势力组织', '主要势力'],
    system_rules: ['system_rules', 'systemRules', 'power_systems', 'powerSystem', '力量体系', '体系规则'],
    key_locations: ['key_locations', 'keyLocations', 'locations', '主要地点', '关键地点'],
    important_items: ['important_items', 'importantItems', 'items', '重要物品', '关键物品'],
    historical_events: ['historical_events', 'historicalEvents', 'history', 'events', '历史事件'],
    worldview_elements: ['worldview_elements', 'worldviewElements', 'worldview', 'world_building', '世界观设定'],
};

function firstValue(source: any, keys: string[], fallback: any = '') {
    for (const key of keys) {
        const value = source?.[key];
        if (value !== undefined && value !== null && value !== '') return value;
    }
    return fallback;
}

function asString(value: any, fallback = ''): string {
    if (typeof value === 'string') return value.trim();
    if (typeof value === 'number' || typeof value === 'boolean') return String(value);
    return fallback;
}

function asStringArray(value: any): string[] {
    if (Array.isArray(value)) {
        return value
            .map(item => typeof item === 'string' ? item : asString(item?.name || item?.title || item?.description))
            .map(item => item.trim())
            .filter(Boolean);
    }
    if (typeof value === 'string') {
        return value
            .split(/[，,、\n]/)
            .map(item => item.trim())
            .filter(Boolean);
    }
    return [];
}

function makeSlug(input: string): string {
    const ascii = input
        .toLowerCase()
        .replace(/['"]/g, '')
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-+|-+$/g, '');
    if (ascii) return ascii.slice(0, 48);
    return `novel-${Date.now().toString(36)}`;
}

function normalizeEntity(item: any): ThemeEntity {
    if (typeof item === 'string') {
        return { name: item.trim() || '未命名', description: '' };
    }
    const name = asString(firstValue(item, ['name', 'title', '角色名', '名称']), '未命名');
    const description = asString(firstValue(item, ['description', 'summary', 'desc', '简介', '描述']));
    return { ...item, name: name || '未命名', description };
}

function normalizeChapter(item: any, index: number): ThemeChapter {
    if (typeof item === 'string') {
        return {
            title: item.trim() || `第${index + 1}章`,
            summary: '',
            key_events: [],
            characters_involved: [],
            forbidden_moves: [],
        };
    }
    return {
        title: asString(firstValue(item, ['title', 'name', '章节标题']), `第${index + 1}章`),
        summary: asString(firstValue(item, ['summary', 'description', '事件概要', '本章概要'])),
        key_events: asStringArray(firstValue(item, ['key_events', 'keyEvents', 'events', '关键事件'], [])),
        characters_involved: asStringArray(firstValue(item, ['characters_involved', 'charactersInvolved', 'characters', '出场人物'], [])),
        scene_function: asString(firstValue(item, ['scene_function', 'sceneFunction', 'chapter_role', 'chapterRole', '章节功能', '场景功能'])),
        ending_hook: asString(firstValue(item, ['ending_hook', 'endingHook', 'hook', '章尾钩子', '结尾钩子'])),
        continuity_note: asString(firstValue(item, ['continuity_note', 'continuityNote', 'continuity', '衔接说明', '连续性说明'])),
        forbidden_moves: asStringArray(firstValue(item, ['forbidden_moves', 'forbiddenMoves', 'constraints', '禁写事项', '约束'], [])),
    };
}

function normalizeVolume(item: any, index: number): ThemeVolume {
    const chaptersRaw = firstValue(item, ['chapters', 'children', '章节'], []);
    const chapters = Array.isArray(chaptersRaw)
        ? chaptersRaw.map((chapter, chapterIndex) => normalizeChapter(chapter, chapterIndex))
        : [];
    const chapterCount = Number(firstValue(item, ['chapter_count', 'chapterCount', 'chapters_count', '预计章节数'], chapters.length || 10));

    return {
        title: asString(firstValue(item, ['title', 'name', '卷名']), `第${index + 1}卷`),
        summary: asString(firstValue(item, ['summary', 'description', '卷概述'])),
        chapter_count: Number.isFinite(chapterCount) && chapterCount > 0 ? Math.max(chapterCount, chapters.length) : Math.max(chapters.length, 10),
        chapters,
        role: asString(firstValue(item, ['role', 'volume_role', 'volumeRole', '叙事职责', '本卷职责'])),
        opening_state: asString(firstValue(item, ['opening_state', 'openingState', '开局状态'])),
        turning_point: asString(firstValue(item, ['turning_point', 'turningPoint', '中段转折', '核心转折'])),
        climax: asString(firstValue(item, ['climax', '高潮事件'])),
        ending_handoff: asString(firstValue(item, ['ending_handoff', 'endingHandoff', 'handoff', '卷尾交接', '结尾交接'])),
        character_arc: asString(firstValue(item, ['character_arc', 'characterArc', '角色弧线', '人物弧线'])),
        forbidden_moves: asStringArray(firstValue(item, ['forbidden_moves', 'forbiddenMoves', 'constraints', '禁写事项', '约束'], [])),
    };
}

function stripJsonComments(input: string): string {
    return input
        .replace(/^\s*\/\/.*$/gm, '')
        .replace(/\/\*[\s\S]*?\*\//g, '');
}

function repairJsonCandidate(input: string, normalizeSmartQuotes = false): string {
    const cleaned = stripJsonComments(input)
        .replace(/^\uFEFF/, '')
        .replace(/```(?:json|JSON)?/g, '')
        .replace(/```/g, '')
        .replace(/,\s*([}\]])/g, '$1')
        .trim();

    // 中文弯引号在 JSON 字符串值内是合法内容，不能默认替换成英文双引号；
    // 只有在模型真的把 JSON 语法引号写成中文引号时，才作为第二轮修复策略尝试。
    if (!normalizeSmartQuotes) return cleaned;

    return cleaned
        .replace(/[“”]/g, '"')
        .replace(/[‘’]/g, "'")
        .trim();
}

function extractFencedJsonBlocks(text: string): string[] {
    const blocks: string[] = [];
    const regex = /```(?:json|JSON)?\s*\n?([\s\S]*?)\n?\s*```/g;
    let match;
    while ((match = regex.exec(text)) !== null) {
        blocks.push(match[1].trim());
    }
    return blocks;
}

function extractBalancedJsonCandidates(text: string): string[] {
    const candidates: string[] = [];
    const stack: { char: string; index: number }[] = [];
    let inString = false;
    let escape = false;

    for (let i = 0; i < text.length; i++) {
        const char = text[i];
        if (inString) {
            if (escape) {
                escape = false;
            } else if (char === '\\') {
                escape = true;
            } else if (char === '"') {
                inString = false;
            }
            continue;
        }

        if (char === '"') {
            inString = true;
            continue;
        }
        if (char === '{' || char === '[') {
            stack.push({ char, index: i });
            continue;
        }
        if ((char === '}' || char === ']') && stack.length > 0) {
            const opener = stack[stack.length - 1];
            const matched = (opener.char === '{' && char === '}') || (opener.char === '[' && char === ']');
            if (!matched) {
                stack.length = 0;
                continue;
            }
            stack.pop();
            if (stack.length === 0) {
                candidates.push(text.slice(opener.index, i + 1));
            }
        }
    }

    return candidates;
}

function parseJsonCandidate(candidate: string): any | null {
    for (const normalizeSmartQuotes of [false, true]) {
        const repaired = repairJsonCandidate(candidate, normalizeSmartQuotes);
        if (!repaired) continue;
        try {
            return JSON.parse(repaired);
        } catch {
            // 继续尝试下一种修复策略
        }
    }
    return null;
}

function cleanMarkdownInline(value: string): string {
    return value
        .replace(/^[#>\-\s*]+/, '')
        .replace(/\*\*/g, '')
        .replace(/`([^`]+)`/g, '$1')
        .replace(/[《》]/g, '')
        .trim();
}

function compactText(value: string, maxLength = 500): string {
    const cleaned = value
        .replace(/\r/g, '')
        .replace(/```[\s\S]*?```/g, '')
        .replace(/^#{1,6}\s*/gm, '')
        .replace(/\*\*/g, '')
        .replace(/`([^`]+)`/g, '$1')
        .replace(/^---+$/gm, '')
        .replace(/\n{3,}/g, '\n\n')
        .trim();
    if (cleaned.length <= maxLength) return cleaned;
    return `${cleaned.slice(0, maxLength).trim()}...`;
}

function firstMatch(text: string, patterns: RegExp[]): string {
    for (const pattern of patterns) {
        const match = text.match(pattern);
        if (match?.[1]) return cleanMarkdownInline(match[1]);
    }
    return '';
}

function splitMarkdownSection(text: string, headingPatterns: RegExp[]): string {
    const lines = text.split(/\r?\n/);
    const startIndex = lines.findIndex(line => headingPatterns.some(pattern => pattern.test(line)));
    if (startIndex < 0) return '';

    const sectionLines: string[] = [];
    for (let i = startIndex + 1; i < lines.length; i++) {
        const line = lines[i];
        const trimmed = line.trim();
        if (/^#{1,3}\s+/.test(trimmed) && sectionLines.some(Boolean)) break;
        sectionLines.push(line);
    }
    return sectionLines.join('\n').trim();
}

function extractMarkdownSection(text: string, headingPatterns: RegExp[], maxLength = 900): string {
    const lines = text.split(/\r?\n/);
    const startIndex = lines.findIndex(line => headingPatterns.some(pattern => pattern.test(line)));
    if (startIndex < 0) return '';

    const sectionLines: string[] = [];
    for (let i = startIndex + 1; i < lines.length; i++) {
        const line = lines[i];
        const trimmed = line.trim();
        if (/^---+$/.test(trimmed) && sectionLines.some(Boolean)) break;
        if (/^#{2,4}\s+/.test(trimmed) && sectionLines.some(Boolean)) break;
        sectionLines.push(line);
    }
    return compactText(sectionLines.join('\n'), maxLength);
}

function estimateChapterCount(rangeText: string, fallback = 20): number {
    const range = rangeText.match(/(\d+)\s*(?:-|~|至|—)\s*(\d+)/);
    if (range) {
        const start = Number(range[1]);
        const end = Number(range[2]);
        if (Number.isFinite(start) && Number.isFinite(end) && end >= start) {
            return Math.max(1, end - start + 1);
        }
    }

    const explicit = rangeText.match(/(?:预计|共计|约)?\s*(\d+)\s*章/);
    if (explicit) {
        const count = Number(explicit[1]);
        if (Number.isFinite(count) && count > 0) return count;
    }
    return fallback;
}

function buildFallbackChapters(volumeTitle: string, summary: string): ThemeChapter[] {
    const shortTitle = volumeTitle.replace(/^第[一二三四五六七八九十百零〇0-9]+卷[：:]\s*/, '').trim() || volumeTitle;
    const baseSummary = compactText(summary, 180);
    return [
        {
            title: `${shortTitle}：开端`,
            summary: baseSummary || `${volumeTitle}的开端，建立主要目标、危机和行动方向。`,
            key_events: [],
            characters_involved: [],
            scene_function: '建立本卷目标、危机和行动方向',
            ending_hook: '留下下一章必须追踪的新线索或压力',
        },
        {
            title: `${shortTitle}：转折`,
            summary: `${volumeTitle}进入中段，矛盾升级，主角阵营付出代价并获得新的线索。`,
            key_events: [],
            characters_involved: [],
            scene_function: '升级矛盾并改变主角选择空间',
            ending_hook: '以代价、误判或新敌人推动下一章',
        },
        {
            title: `${shortTitle}：高潮`,
            summary: `${volumeTitle}的阶段性决战与结果，为下一卷留下新的压力或目标。`,
            key_events: [],
            characters_involved: [],
            scene_function: '完成本卷阶段性清算并交接下一卷压力',
            ending_hook: '明确下一卷的新目标或更大危机',
        },
    ];
}

function ensureVolumeChapters(volume: ThemeVolume): ThemeVolume {
    if (volume.chapters.length > 0) return volume;
    return {
        ...volume,
        chapters: buildFallbackChapters(volume.title, volume.summary),
    };
}

function extractMarkdownVolumes(text: string): ThemeVolume[] {
    const volumeRegex = /^#{2,4}\s*(?:[^\u4e00-\u9fa5A-Za-z0-9第]*)\s*(第[一二三四五六七八九十百零〇0-9]+卷[：:][^\n（(*]+)(?:[（(]([^）)]*)[）)])?.*$/gm;
    const matches = [...text.matchAll(volumeRegex)];

    return matches.map((match, index) => {
        const title = cleanMarkdownInline(match[1] || `第${index + 1}卷`);
        const rangeText = match[2] || '';
        const start = (match.index || 0) + match[0].length;
        const end = matches[index + 1]?.index ?? text.length;
        const body = text.slice(start, end);
        const summary = compactText(body, 800);
        const chapterCount = estimateChapterCount(`${rangeText}\n${body}`, 20);

        return ensureVolumeChapters({
            title,
            summary,
            chapter_count: chapterCount,
            chapters: [],
        });
    });
}

function describeTerm(text: string, term: string, fallback: string): string {
    const index = text.indexOf(term);
    if (index < 0) return fallback;
    const startCandidates = ['。', '！', '？', '\n'];
    const endCandidates = ['。', '！', '？', '\n'];
    const start = Math.max(...startCandidates.map(mark => text.lastIndexOf(mark, index)));
    const endPositions = endCandidates
        .map(mark => text.indexOf(mark, index + term.length))
        .filter(pos => pos >= 0);
    const end = endPositions.length > 0 ? Math.min(...endPositions) + 1 : index + 160;
    return compactText(text.slice(Math.max(0, start + 1), end), 180) || fallback;
}

function normalizeExtractedTerm(term: string): string {
    return cleanMarkdownInline(term)
        .replace(/^(?:重建|加入|名为|建立|进入|潜入|寻找|获得|发现|对抗|遭遇|来自|所谓|这座|一座|那方)/, '')
        .replace(/[，。；：:、\s]+$/g, '')
        .trim();
}

function collectTermsBySuffix(text: string, suffixes: string[], limit: number): string[] {
    const suffixPattern = suffixes.join('|');
    const regex = new RegExp(`([\\u4e00-\\u9fa5A-Za-z0-9·]{1,18}(?:${suffixPattern}))`, 'g');
    const terms: string[] = [];
    let match;
    while ((match = regex.exec(text)) !== null) {
        const term = normalizeExtractedTerm(match[1]);
        if (term.length < 2 || term.length > 24) continue;
        if (!terms.includes(term)) terms.push(term);
        if (terms.length >= limit) break;
    }
    return terms;
}

function collectQuotedTerms(text: string, suffixes: string[], limit: number): string[] {
    const quotedRegex = /[“《【]([^”》】]{2,24})[”》】]/g;
    const terms: string[] = [];
    let match;
    while ((match = quotedRegex.exec(text)) !== null) {
        const term = normalizeExtractedTerm(match[1]);
        if (!suffixes.some(suffix => term.endsWith(suffix))) continue;
        if (!terms.includes(term)) terms.push(term);
        if (terms.length >= limit) break;
    }
    return terms;
}

function termsToEntities(text: string, terms: string[], fallbackLabel: string): ThemeEntity[] {
    return terms.map(term => ({
        name: term,
        description: describeTerm(text, term, `从初始化正文中识别出的${fallbackLabel}，请在校对页补充细节。`),
    }));
}

function parseMarkdownTables(sectionText: string): ThemeEntity[] {
    const lines = sectionText.split(/\r?\n/);
    const entities: ThemeEntity[] = [];

    for (const line of lines) {
        const trimmed = line.trim();
        if (!trimmed.startsWith('|') || !trimmed.endsWith('|')) continue;
        if (/^\|\s*-+/.test(trimmed) || /角色|势力名|地点名|物品名|描述|作用|立场/.test(trimmed)) continue;

        const cells = trimmed
            .split('|')
            .slice(1, -1)
            .map(cell => cleanMarkdownInline(cell));
        const [name, ...rest] = cells;
        if (!name || name.length > 32) continue;
        const description = rest.filter(Boolean).join('；');
        entities.push({ name, description });
    }

    return dedupeEntities(entities);
}

function parseMarkdownNamedList(sectionText: string): ThemeEntity[] {
    const entities: ThemeEntity[] = [];
    const regex = /(?:^|\n)\s*(?:[-*]\s*)?(?:\*\*)?([《「“]?[\u4e00-\u9fa5A-Za-z0-9·]{2,24}[》」”]?)(?:\*\*)?\s*[：:]\s*([^\n]+)/g;
    let match;
    while ((match = regex.exec(sectionText)) !== null) {
        const name = cleanMarkdownInline(match[1]);
        const description = compactText(match[2], 220);
        if (!name || /^第[一二三四五六七八九十百零〇0-9]+卷/.test(name)) continue;
        entities.push({ name, description });
    }
    return dedupeEntities(entities);
}

function dedupeEntities(items: ThemeEntity[]): ThemeEntity[] {
    const seen = new Set<string>();
    return items.filter(item => {
        const key = item.name.trim();
        if (!key || seen.has(key)) return false;
        seen.add(key);
        return true;
    });
}

function extractMarkdownEntitiesFromSection(
    fullText: string,
    headingPatterns: RegExp[],
    fallbackTerms: ThemeEntity[] = []
): ThemeEntity[] {
    const sectionText = splitMarkdownSection(fullText, headingPatterns);
    const parsed = [
        ...parseMarkdownTables(sectionText),
        ...parseMarkdownNamedList(sectionText),
    ];
    return dedupeEntities(parsed.length > 0 ? parsed : fallbackTerms).slice(0, 24);
}

function extractMarkdownCharacters(text: string): ThemeEntity[] {
    const tableCharacters = parseMarkdownTables(splitMarkdownSection(text, [/主要出场人物/, /主要人物/, /角色/]))
        .map((entity, index) => ({
            ...entity,
            role: index === 0 ? '主角' : '重要角色',
        }));
    if (tableCharacters.length > 0) return tableCharacters;

    const terms: string[] = [];
    const patterns = [
        /主角\s*([\u4e00-\u9fa5]{2,5})/g,
        /([\u4e00-\u9fa5]{2,5})醒来/g,
        /女帝[——\-：:\s]*([\u4e00-\u9fa5]{2,5})/g,
        /老怪物[“"]([^”"]{2,8})[”"]/g,
    ];

    for (const pattern of patterns) {
        let match;
        while ((match = pattern.exec(text)) !== null) {
            const term = normalizeExtractedTerm(match[1]);
            if (term && !terms.includes(term)) terms.push(term);
            if (terms.length >= 8) break;
        }
    }

    return termsToEntities(text, terms, '角色').map((entity, index) => ({
        ...entity,
        role: index === 0 ? '主角' : '重要角色',
    }));
}

function buildMarkdownProjectTheme(fullText: string): ProjectThemeData | null {
    const title = firstMatch(fullText, [
        /\*\*中文标题[:：]\*\*\s*《?([^》\n]+)》?/,
        /中文标题[:：]\s*《?([^》\n]+)》?/,
        /^#\s+(.+)$/m,
    ]);
    const volumes = extractMarkdownVolumes(fullText);
    const cleanedText = compactText(fullText, 8000);

    if (!title && volumes.length === 0 && cleanedText.length < 120) {
        return null;
    }

    const genre = [
        firstMatch(fullText, [/\*\*主类型[:：]\*\*\s*([^\n]+)/, /主类型[:：]\s*([^\n]+)/]),
        firstMatch(fullText, [/\*\*子类型[:：]\*\*\s*([^\n]+)/, /子类型[:：]\s*([^\n]+)/]),
    ].filter(Boolean).join('；');

    const coreConflict = extractMarkdownSection(fullText, [/核心冲突/], 1200);
    const endingDirection = extractMarkdownSection(fullText, [/终局之战/, /结局方向/, /最终结局/], 700);
    const protagonistArc = extractMarkdownSection(fullText, [/主角弧线/, /成长线/, /情感线/], 700);
    const folderName = firstMatch(fullText, [
        /(?:简写英文名|项目英文名|英文简写)[^\n`]*`([a-z0-9][a-z0-9-]{1,63})`/i,
        /(?:folder_name|folderName|short_name|项目英文名|英文名)[:：\s]+([a-z0-9][a-z0-9-]{1,63})/i,
    ]);
    const totalChapters = estimateChapterCount(fullText, 0);
    const normalizedVolumes = volumes.length > 0
        ? volumes
        : [ensureVolumeChapters({
            title: '第一卷',
            summary: cleanedText,
            chapter_count: totalChapters || 20,
            chapters: [],
        })];
    const volumeChapterTotal = normalizedVolumes.reduce((sum, volume) => sum + volume.chapter_count, 0);

    const source = {
        title: title || '未命名小说',
        folder_name: folderName,
        genre,
        core_conflict: coreConflict || compactText(cleanedText, 700),
        plot_outline: normalizedVolumes.map(volume => `【${volume.title}】${volume.summary}`).join('\n\n'),
        themes: [
            ...collectQuotedTerms(fullText, ['道', '规则', '天道', '命运', '自由'], 8),
            ...collectTermsBySuffix(fullText, ['自由', '规则', '天道', '命运', '传承'], 8),
        ].filter((term, index, arr) => arr.indexOf(term) === index).slice(0, 8),
        ending_direction: endingDirection,
        protagonist_arc: protagonistArc,
        forbidden_moves: [],
        target_chapters: volumes.length > 0 ? volumeChapterTotal : totalChapters || volumeChapterTotal,
        volumes: normalizedVolumes,
        main_characters: extractMarkdownCharacters(fullText),
        main_relationships: extractMarkdownEntitiesFromSection(
            fullText,
            [/情感线/, /人物关系/, /主要关系/],
            collectQuotedTerms(fullText, ['契约', '同心结', '孽缘'], 6)
                .map(term => ({ name: term, description: describeTerm(fullText, term, '从初始化正文中识别出的关系设定，请在校对页补充细节。') }))
        ),
        main_factions: extractMarkdownEntitiesFromSection(
            fullText,
            [/主要势力组织/, /势力组织/, /主要势力/],
            termsToEntities(
                fullText,
                [
                    ...collectTermsBySuffix(fullText, ['学院', '宗', '门', '阁', '盟', '商会', '军', '天庭', '枢密院', '世家', '豪门', '部', '族'], 16),
                    ...collectQuotedTerms(fullText, ['学院', '宗', '门', '阁', '盟', '商会', '军', '天庭', '枢密院', '世家', '豪门', '部', '族'], 16),
                ].filter((term, index, arr) => arr.indexOf(term) === index).slice(0, 16),
                '势力组织'
            )
        ),
        system_rules: extractMarkdownEntitiesFromSection(
            fullText,
            [/力量体系/, /体系/, /核心规则/],
            termsToEntities(
                fullText,
                [
                    ...collectQuotedTerms(fullText, ['系统', '契约', '之瞳', '道', '令', '功', '术', '法门', '体系', '印记', '规则'], 16),
                    ...collectTermsBySuffix(fullText, ['系统', '契约', '之瞳', '道', '令', '功', '术', '法门', '体系', '印记', '规则'], 16),
                ].filter((term, index, arr) => arr.indexOf(term) === index).slice(0, 16),
                '力量体系'
            )
        ),
        key_locations: extractMarkdownEntitiesFromSection(
            fullText,
            [/关键地点/, /主要地点/, /地点/],
            termsToEntities(
                fullText,
                collectTermsBySuffix(fullText, ['村', '圣地', '塔', '领域', '阁', '山脉', '暗河', '古墟', '雪原', '寂灭海', '碑林', '玄境', '天外天', '大陆', '上界'], 16),
                '地点'
            )
        ),
        important_items: extractMarkdownEntitiesFromSection(
            fullText,
            [/重要物品/, /关键物品/, /物品/],
            termsToEntities(
                fullText,
                collectTermsBySuffix(fullText, ['石', '丹', '书', '印', '锅', '碑', '梭', '印记', '焰', '器', '道果'], 16),
                '重要物品'
            )
        ),
        historical_events: termsToEntities(fullText, normalizedVolumes.map(volume => volume.title), '阶段事件'),
        worldview_elements: termsToEntities(
            fullText,
            collectTermsBySuffix(fullText, ['纪元', '天命', '天道', '帝王体系', '轮回剧本', '众生令'], 10),
            '世界观设定'
        ),
    };

    return normalizeProjectThemeData(source);
}

function normalizeProjectThemeData(input: any): ProjectThemeData {
    const source = input?.project || input?.theme || input?.data || input;
    const title = asString(firstValue(source, ['title', 'book_title', 'bookTitle', 'name', '小说标题']), '未命名小说');
    const volumesRaw = firstValue(source, ['volumes', 'volume_structure', 'volumeStructure', '卷结构'], []);
    const volumes = Array.isArray(volumesRaw)
        ? volumesRaw.map((volume, index) => normalizeVolume(volume, index))
        : [];
    const normalizedVolumes = volumes.length > 0
        ? volumes.map(ensureVolumeChapters)
        : [{
            title: '第一卷',
            summary: asString(firstValue(source, ['plot_outline', 'outline', 'synopsis', '剧情大纲概述'])),
            chapter_count: 10,
            chapters: buildFallbackChapters('第一卷', asString(firstValue(source, ['plot_outline', 'outline', 'synopsis', '剧情大纲概述']))),
        }];
    const targetChapters = Number(firstValue(source, ['target_chapters', 'targetChapters', 'total_chapters', 'chapter_count', '预计总章节数'], 0));

    const normalized: ProjectThemeData = {
        title,
        folder_name: makeSlug(asString(firstValue(source, ['folder_name', 'folderName', 'project_slug', 'short_name', '项目英文名']), title)),
        genre: asString(firstValue(source, ['genre', 'type', 'category', '类型分类'])),
        core_conflict: asString(firstValue(source, ['core_conflict', 'coreConflict', 'conflict', '核心冲突'])),
        plot_outline: asString(firstValue(source, ['plot_outline', 'plotOutline', 'outline', 'synopsis', '剧情大纲概述'])),
        themes: asStringArray(firstValue(source, ['themes', 'theme_list', 'themeList', '主题', '核心主题'], [])),
        ending_direction: asString(firstValue(source, ['ending_direction', 'endingDirection', 'ending', '结局方向', '最终结局'])),
        protagonist_arc: asString(firstValue(source, ['protagonist_arc', 'protagonistArc', 'main_character_arc', '主角弧线', '主角成长线'])),
        forbidden_moves: asStringArray(firstValue(source, ['forbidden_moves', 'forbiddenMoves', 'constraints', '禁写事项', '不能写'], [])),
        target_chapters: Number.isFinite(targetChapters) && targetChapters > 0
            ? targetChapters
            : normalizedVolumes.reduce((sum, volume) => sum + (volume.chapter_count || volume.chapters.length || 0), 0),
        volumes: normalizedVolumes,
        main_characters: [],
        main_relationships: [],
        main_factions: [],
        system_rules: [],
        key_locations: [],
        important_items: [],
        historical_events: [],
        worldview_elements: [],
    };

    for (const key of REQUIRED_ARRAY_KEYS) {
        if (key === 'volumes') continue;
        const raw = firstValue(source, ENTITY_KEY_ALIASES[key] || [key], []);
        normalized[key] = Array.isArray(raw) ? raw.map(normalizeEntity) : [];
    }

    return normalized;
}

function parseProjectThemeFromText(fullText: string): ProjectThemeParseResult {
    const candidates = [
        ...extractFencedJsonBlocks(fullText).reverse(),
        ...extractBalancedJsonCandidates(fullText).reverse(),
        fullText,
    ];

    for (const candidate of candidates) {
        const parsed = parseJsonCandidate(candidate);
        if (parsed && typeof parsed === 'object') {
            return { data: normalizeProjectThemeData(parsed), source: 'json' };
        }
    }

    const markdownTheme = buildMarkdownProjectTheme(fullText);
    if (markdownTheme) {
        return { data: markdownTheme, source: 'markdown' };
    }

    throw new Error('无法从模型输出中解析项目初始化 JSON');
}

export function ProjectWizard({ onCancel }: { onCancel: () => void }) {
    const { llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl, llmDebugEnabled, llmLongContextEnabled, llmApiProtocol, llmMaxTokens, setProjectPath, setBookTitle, setActivePanel } = useAppStore();
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint);
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint);
    const isMobile = isMobilePlatform();

    // Step 1: 基础配置与灵感
    const [step, setStep] = useState<1 | 2 | 3>(1);
    const [pathInput, setPathInput] = useState('');
    const [defaultProjectsDir, setDefaultProjectsDir] = useState('');
    const [userIdea, setUserIdea] = useState('');

    // Step 2: 生成中
    const [rawStreamText, setRawStreamText] = useState('');
    const [isGenerating, setIsGenerating] = useState(false);

    // Step 3: 审查与编辑
    const [parsedData, setParsedData] = useState<ProjectThemeData | null>(null);
    const [parseSource, setParseSource] = useState<'json' | 'markdown' | null>(null);
    const [isSaving, setIsSaving] = useState(false);
    const unlistenRef = useRef<(() => void) | null>(null);
    const unlistenDoneRef = useRef<(() => void) | null>(null);
    const fullStreamTextRef = useRef('');

    useEffect(() => {
        if (!isMobile) return;
        getDefaultProjectsDir().then(dir => {
            if (dir) setDefaultProjectsDir(dir);
        });
    }, [isMobile]);

    // 弹窗选目录
    const handleSelectDir = async () => {
        if (isMobile) return;
        try {
            const selected = await open({ directory: true, multiple: false });
            if (selected) {
                // 如果用户选了一个已存在的文件夹，我们可以在它的子目录建一个新的，或者直接用它。
                setPathInput(selected as string);
            }
        } catch (err) {
            console.error("Failed to open dialog", err);
        }
    };

    // 执行生成
    const handleGenerate = async () => {
        if (!isMobile && !pathInput.trim()) {
            await appAlert({ title: '缺少保存路径', message: '请指定项目保存路径。', variant: 'warning' });
            return;
        }
        if (!userIdea.trim()) {
            await appAlert({ title: '缺少创作灵感', message: '请输入您的创作灵感。', variant: 'warning' });
            return;
        }
        if (!llmApiKey) {
            await appAlert({ title: '模型配置不完整', message: '您还未配置大模型 API Key，请先去设置页配置。', variant: 'warning' });
            return;
        }

        setStep(2);
        setIsGenerating(true);
        setRawStreamText('');
        setParseError('');
        setParsedData(null);
        setParseSource(null);
        fullStreamTextRef.current = '';

        const prompt = THEME_GENERATION_PROMPT.replace('{user_idea}', userIdea);

        try {
            unlistenRef.current = await listen<string>('chat-token', (event) => {
                if (typeof event.payload !== 'string') return;
                setRawStreamText(prev => prev + event.payload);
                fullStreamTextRef.current += event.payload;
            });

            unlistenDoneRef.current = await listen<string>('chat-done', (event) => {
                if (typeof event.payload !== 'string') return;
                setIsGenerating(false);
                if (unlistenRef.current) unlistenRef.current();
                if (unlistenDoneRef.current) unlistenDoneRef.current();
                if (event.payload !== 'ok') {
                    setParseError(`生成请求失败：${event.payload || '模型没有返回有效内容'}`);
                    return;
                }
                handleParseJSON(fullStreamTextRef.current);
            });

            // 不 await，让流式事件驱动 UI 更新
            invoke<any>('chat_stream', {
                projectPath: null,
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey,
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                llmDebugEnabled,
                llmLongContextEnabled,
                llmApiProtocol,
                messages: [{ role: 'user', content: prompt }],
                temperature: 0.7,
                maxTokens: normalizeMaxTokens(llmMaxTokens),
            }).catch(err => {
                console.error(err);
                setIsGenerating(false);
                void appAlert({ title: '生成请求失败', message: String(err), variant: 'error' });
            });
        } catch (err) {
            console.error(err);
            setIsGenerating(false);
            await appAlert({ title: '生成请求失败', message: String(err), variant: 'error' });
        }
    };

    // 解析失败状态
    const [parseError, setParseError] = useState<string>('');

    // 解析 LLM 的纯文本 JSON（多策略健壮版）
    const handleParseJSON = (fullText: string) => {
        setParseError('');
        try {
            const jsonObj = parseProjectThemeFromText(fullText);
            setParsedData(jsonObj.data);
            setParseSource(jsonObj.source);
            setStep(3);
        } catch (error) {
            console.error('所有 JSON 解析策略均失败，原文长度:', fullText.length, error);
            setParseError('AI 输出中没有可用的项目初始化 JSON。请查看原始文本，或返回调整提示后重试。');
        }
    };

    // 保存实体项目
    const handleConfirmCreation = async () => {
        if (!parsedData) return;
        setIsSaving(true);
        try {
            // 合成本地存储的绝对路径
            const folderName = parsedData.folder_name || 'MyNewNovel';
            let fullProjectPath = '';
            let res: any;

            if (isMobile) {
                const created = await createAiProjectInDefaultDir(folderName, JSON.stringify(parsedData));
                if (!created) {
                    await appAlert({
                        title: '创建失败',
                        message: '移动端默认项目库没有返回项目路径。',
                        variant: 'error',
                    });
                    return;
                }
                fullProjectPath = created.path;
                res = { success: true };
            } else {
                const separator = pathInput.includes('\\') ? '\\' : '/';
                // 安全处理末尾是否已有斜杠
                const cleanBasePath = pathInput.endsWith(separator) ? pathInput.slice(0, -1) : pathInput;
                fullProjectPath = `${cleanBasePath}${separator}${folderName}`;

                res = await invoke<any>('create_ai_project', {
                    projectPath: fullProjectPath,
                    themeJson: JSON.stringify(parsedData)
                });
            }
            if (res.success) {
                setProjectPath(fullProjectPath);
                setBookTitle(parsedData.title || folderName);
                setActivePanel('dashboard');
                onCancel(); // 清除向导内部状态，返回到正常面板
            } else {
                await appAlert({ title: '创建失败', message: res.error || '后端未返回具体错误。', variant: 'error' });
            }
        } catch (err) {
            console.error(err);
            await appAlert({ title: '遇到系统异常', message: String(err), variant: 'error' });
        } finally {
            setIsSaving(false);
        }
    };

    // 截取掉 ```json 之后的部分，不让枯燥的代码块显示在沉浸式的推演大屏上
    const displayStreamText = rawStreamText.split('```json')[0].trim();

    return (
        <div className="h-full w-full flex items-center justify-center p-2 sm:p-6 relative">
            <div className="absolute inset-0 bg-background/80 backdrop-blur-md" />

            <motion.div
                initial={{ opacity: 0, scale: 0.95, y: 20 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                className="glass-panel w-full max-w-4xl rounded-2xl sm:rounded-3xl p-4 sm:p-8 shadow-2xl relative z-10 flex flex-col max-h-[92vh]"
            >
                <div className="flex items-center justify-between mb-8 shrink-0 border-b border-border/50 pb-4">
                    <div className="flex items-center space-x-3">
                        <div className="p-2 bg-primary/10 rounded-xl">
                            <Bot className="w-6 h-6 text-primary" />
                        </div>
                        <h2 className="text-xl font-bold tracking-tight">AI 全自动世界构筑向导</h2>
                    </div>
                    {step === 1 && (
                        <button onClick={onCancel} className="p-2 hover:bg-muted rounded-full transition-colors"><X className="w-5 h-5 text-muted-foreground" /></button>
                    )}
                </div>

                <div className="flex-1 overflow-y-auto custom-scrollbar pr-1 sm:pr-2 pb-4">
                    {/* 第一步：输入灵感 */}
                    {step === 1 && (
                        <div className="space-y-6 animate-in fade-in zoom-in duration-300">
                            <div className="space-y-2">
                                <label className="text-sm font-semibold text-foreground/90 ml-1">
                                    {isMobile ? '项目保存位置' : '存放小说库的父级目录在哪？(AI 会在这个目录下自动生成文件夹)'}
                                </label>
                                {isMobile ? (
                                    <div className="flex items-start gap-3 rounded-xl border border-primary/20 bg-primary/5 p-3 text-sm">
                                        <FolderOpen className="mt-0.5 h-5 w-5 shrink-0 text-primary" />
                                        <div className="min-w-0">
                                            <div className="font-medium text-primary">保存到应用内部项目库</div>
                                            <div className="mt-1 break-all text-xs text-muted-foreground">
                                                {defaultProjectsDir || '正在读取默认项目库...'}
                                            </div>
                                        </div>
                                    </div>
                                ) : (
                                    <div className="flex items-center gap-2">
                                        <div className="relative flex-1">
                                            <FolderOpen className="w-4 h-4 absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground" />
                                            <input
                                                type="text"
                                                value={pathInput}
                                                onChange={e => setPathInput(e.target.value)}
                                                placeholder="例如 C:\Projects\novels"
                                                className="w-full bg-background border border-border rounded-xl pl-10 pr-3 py-3 text-sm focus:ring-2 focus:ring-primary/20"
                                            />
                                        </div>
                                        <button onClick={handleSelectDir} className="p-3 bg-secondary text-secondary-foreground rounded-xl hover:bg-secondary/80">
                                            <Search className="w-4 h-4" />
                                        </button>
                                    </div>
                                )}
                            </div>

                            <div className="space-y-2">
                                <label className="text-sm font-semibold text-foreground/90 ml-1">请简单描述这本小说的核心创意、主角设定或你想要的爽点组合：</label>
                                <textarea
                                    value={userIdea}
                                    onChange={e => setUserIdea(e.target.value)}
                                    placeholder="例如：写一个关于落魄贵族少年偶然获得上古魔法巨龙传承，在充满财阀控制的赛博朋克都市里，一步步建立地下帝国，最终推翻统治的逆袭爽文。要求有较多智斗元素..."
                                    className="w-full h-40 resize-none bg-background border border-border rounded-xl p-4 text-sm focus:ring-2 focus:ring-primary/20 leading-relaxed"
                                />
                            </div>

                            <button
                                onClick={handleGenerate}
                                className="w-full py-3.5 bg-primary text-primary-foreground rounded-xl font-medium hover:bg-primary/90 flex items-center justify-center shadow-lg shadow-primary/20 mt-4"
                            >
                                <Sparkles className="w-5 h-5 mr-2" />
                                脑力风暴，开始生成！
                            </button>
                        </div>
                    )}

                    {/* 第二步：生成流 */}
                    {step === 2 && (
                        <div className="flex flex-col h-full py-4 animate-in fade-in duration-300">
                            <div className={`flex items-center space-x-3 mb-6 p-4 rounded-xl border ${parseError ? 'bg-destructive/5 border-destructive/20' : 'bg-primary/5 border-primary/20'}`}>
                                {isGenerating ? (
                                    <RefreshCw className="w-6 h-6 text-primary animate-spin shrink-0" />
                                ) : parseError ? (
                                    <X className="w-6 h-6 text-destructive shrink-0" />
                                ) : (
                                    <Check className="w-6 h-6 text-green-500 shrink-0" />
                                )}
                                <div className="flex-1">
                                    <h3 className="font-bold">
                                        {isGenerating ? 'AI 正在疯狂燃烧算力，为您构筑全新世界...'
                                            : parseError ? '格式解析失败' : '逻辑推演完毕，正在封装最终档案...'}
                                    </h3>
                                    <p className="text-xs text-muted-foreground mt-0.5">
                                        {isGenerating ? '小说结构庞大，通常需要 20~60 秒，请倒杯茶耐心等待'
                                            : parseError ? parseError : '即将进入校对页面'}
                                    </p>
                                </div>
                                {parseError && (
                                    <div className="flex gap-2 shrink-0">
                                        <button
                                            onClick={() => handleParseJSON(fullStreamTextRef.current)}
                                            className="px-4 py-2 bg-primary/10 text-primary rounded-lg text-sm font-medium hover:bg-primary/20 transition-colors"
                                        >
                                            重新解析
                                        </button>
                                        <button
                                            onClick={() => { setParseError(''); setStep(1); }}
                                            className="px-4 py-2 bg-secondary text-secondary-foreground rounded-lg text-sm font-medium hover:bg-secondary/80 transition-colors"
                                        >
                                            返回重试
                                        </button>
                                    </div>
                                )}
                            </div>

                            {/* 中央：实时解析的可视化大屏 */}
                            <div className="bg-muted/30 border border-border/60 rounded-xl p-6 flex flex-col space-y-6 relative overflow-hidden flex-1">
                                <div className="absolute -right-10 -top-10 w-40 h-40 bg-primary/10 blur-3xl rounded-full" />
                                <h3 className="text-sm font-bold text-muted-foreground uppercase tracking-wider mb-4 flex items-center col-span-2">
                                    <Sparkles className="w-4 h-4 mr-2 text-primary" />
                                    {parseError ? '原始输出（可复制排查）' : '造物主思维推演台'}
                                </h3>

                                <div className="flex-1 overflow-y-auto custom-scrollbar text-sm leading-loose text-foreground/80 whitespace-pre-wrap px-2">
                                    {parseError ? rawStreamText : displayStreamText}
                                    {isGenerating && !rawStreamText.includes('```json') && (
                                        <span className="animate-pulse font-bold text-primary ml-1">|</span>
                                    )}
                                    {isGenerating && rawStreamText.includes('```json') && (
                                        <div className="mt-4 text-xs text-green-500 font-mono flex items-center">
                                            <Check className="w-3 h-3 mr-1" />
                                            正在生成底层数据结构...
                                        </div>
                                    )}
                                </div>
                            </div>
                        </div>
                    )}

                    {/* 第三步：二次校对 */}
                    {step === 3 && parsedData && (
                        <div className="space-y-6 animate-in slide-in-from-right duration-500">
                            {parseSource === 'markdown' && (
                                <div className="flex items-start gap-3 rounded-lg border border-amber-500/30 bg-amber-500/10 px-4 py-3 text-sm text-amber-700 dark:text-amber-300">
                                    <AlertTriangle className="w-4 h-4 mt-0.5 shrink-0" />
                                    <div>
                                        <div className="font-semibold">已从模型正文恢复项目草案</div>
                                        <div className="text-xs opacity-85 mt-0.5">模型没有返回标准 JSON，系统已根据标题、核心冲突和分卷正文自动整理结构。建议重点校对角色、势力和章节摘要。</div>
                                    </div>
                                </div>
                            )}
                            <div className="grid grid-cols-2 gap-4">
                                <div className="space-y-1">
                                    <label className="text-xs font-bold text-muted-foreground uppercase">书名 Title</label>
                                    <input
                                        type="text"
                                        value={parsedData.title}
                                        onChange={e => setParsedData({ ...parsedData, title: e.target.value })}
                                        className="w-full bg-background border border-border rounded-lg px-3 py-2 font-bold text-lg focus:ring-1 focus:ring-primary"
                                    />
                                </div>
                                <div className="space-y-1">
                                    <label className="text-xs font-bold text-muted-foreground uppercase">类型 Genre</label>
                                    <input
                                        type="text"
                                        value={parsedData.genre}
                                        onChange={e => setParsedData({ ...parsedData, genre: e.target.value })}
                                        className="w-full bg-background border border-border rounded-lg px-3 py-2 focus:ring-1 focus:ring-primary text-primary font-medium"
                                    />
                                </div>
                            </div>

                            <div className="space-y-1">
                                <label className="text-xs font-bold text-muted-foreground uppercase">生成的英文文件夹名 (Folder Name)</label>
                                <div className="flex items-center max-sm:flex-col max-sm:items-stretch">
                                    <span className="text-sm text-muted-foreground bg-muted border border-border/60 border-r-0 rounded-l-lg px-3 py-2 select-none truncate max-w-[200px] max-sm:max-w-none max-sm:rounded-b-none max-sm:rounded-t-lg max-sm:border-r max-sm:border-b-0" title={isMobile ? defaultProjectsDir : pathInput}>
                                        {isMobile
                                            ? '应用内部项目库/'
                                            : `${pathInput}${pathInput.endsWith('\\') || pathInput.endsWith('/') ? '' : '\\'}`}
                                    </span>
                                    <input
                                        type="text"
                                        value={parsedData.folder_name}
                                        onChange={e => setParsedData({ ...parsedData, folder_name: e.target.value })}
                                        className="flex-1 bg-background border border-border rounded-r-lg px-3 py-2 focus:ring-1 focus:ring-primary text-foreground font-mono text-sm max-sm:rounded-b-lg max-sm:rounded-t-none"
                                    />
                                </div>
                            </div>

                            <div className="space-y-1">
                                <label className="text-xs font-bold text-muted-foreground uppercase">核心冲突 Core Conflict</label>
                                <textarea
                                    value={parsedData.core_conflict}
                                    onChange={e => setParsedData({ ...parsedData, core_conflict: e.target.value })}
                                    className="w-full h-24 bg-background border border-border rounded-lg p-3 text-sm leading-relaxed"
                                />
                            </div>

                            <div className="space-y-1">
                                <label className="text-xs font-bold text-muted-foreground uppercase">核心剧情 Core Plot Outline</label>
                                <textarea
                                    value={parsedData.plot_outline}
                                    onChange={e => setParsedData({ ...parsedData, plot_outline: e.target.value })}
                                    className="w-full h-32 bg-background border border-border rounded-lg p-3 text-sm leading-relaxed"
                                />
                            </div>

                            <div className="space-y-2">
                                <label className="text-xs font-bold text-muted-foreground uppercase flex items-center"><Bot className="w-3 h-3 mr-1" /> 已生成的人设与体系矩阵：</label>
                                <div className="flex gap-2 overflow-x-auto pb-2 custom-scrollbar">
                                    {[
                                        { key: 'main_characters' as ThemeEntityArrayKey, label: '核心角色', color: 'text-blue-500', bg: 'bg-blue-500/10' },
                                        { key: 'main_factions' as ThemeEntityArrayKey, label: '势力组织', color: 'text-red-500', bg: 'bg-red-500/10' },
                                        { key: 'system_rules' as ThemeEntityArrayKey, label: '力量体系', color: 'text-yellow-500', bg: 'bg-yellow-500/10' },
                                        { key: 'key_locations' as ThemeEntityArrayKey, label: '主要地点', color: 'text-emerald-500', bg: 'bg-emerald-500/10' }
                                    ].map(kb => (
                                        <div key={kb.key} className="flex-none w-64 bg-muted/20 border border-border/50 rounded-lg p-3">
                                            <div className={`text-xs font-bold ${kb.color} ${kb.bg} px-2 py-1 rounded-md inline-block mb-3`}>{kb.label} ({parsedData[kb.key]?.length || 0})</div>
                                            <div className="space-y-2">
                                                {parsedData[kb.key]?.slice(0, 3).map((item: any, i: number) => (
                                                    <div key={i} className="text-xs border-l-2 border-border pl-2">
                                                        <span className="font-bold text-foreground block">{item.name}</span>
                                                        <span className="text-muted-foreground line-clamp-1">{item.description}</span>
                                                    </div>
                                                ))}
                                                {parsedData[kb.key]?.length > 3 && <div className="text-[10px] text-muted-foreground italic">...更多见初始化知识库</div>}
                                            </div>
                                        </div>
                                    ))}
                                </div>
                            </div>

                            <div className="space-y-2">
                                <label className="text-xs font-bold text-muted-foreground uppercase">大纲分卷概览：</label>
                                <div className="space-y-2">
                                    {parsedData.volumes?.map((vol: any, i: number) => (
                                        <div key={i} className="flex flex-col bg-background border border-border/50 rounded-lg p-3 space-y-1">
                                            <div className="font-bold flex items-center justify-between text-sm w-full">
                                                <div className="flex items-center">
                                                    <span className="w-5 h-5 bg-secondary text-secondary-foreground rounded-full flex items-center justify-center text-[10px] mr-2 shrink-0">{i + 1}</span>
                                                    {vol.title}
                                                </div>
                                                <span className="text-[10px] text-muted-foreground ml-2 font-mono bg-muted/50 px-2 py-0.5 rounded">
                                                    预计 {vol.chapter_count || 10} 章
                                                </span>
                                            </div>
                                            <p className="text-xs text-muted-foreground pl-7">{vol.summary}</p>
                                        </div>
                                    ))}
                                </div>
                            </div>

                            <div className="pt-4 border-t border-border/50 flex space-x-4">
                                <button onClick={() => setStep(1)} disabled={isSaving} className="px-6 py-3 bg-secondary text-secondary-foreground rounded-xl flex-1 hover:bg-secondary/80 font-medium">
                                    返回重做
                                </button>
                                <button onClick={handleConfirmCreation} disabled={isSaving} className="px-6 py-3 bg-primary text-primary-foreground rounded-xl flex-[2] hover:bg-primary/90 font-bold shadow-lg shadow-primary/20 flex items-center justify-center">
                                    {isSaving ? <RefreshCw className="w-5 h-5 animate-spin mr-2" /> : <PenTool className="w-5 h-5 mr-2" />}
                                    敲定方案，正式初始化世界
                                </button>
                            </div>
                        </div>
                    )}
                </div>
            </motion.div>
        </div>
    );
}
