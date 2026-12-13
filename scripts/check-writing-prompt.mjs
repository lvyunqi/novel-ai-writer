import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import assert from 'node:assert/strict';
import ts from 'typescript';

const root = process.cwd();
const promptTemplate = readFileSync(resolve(root, 'src/lib/writingPrompt.ts'), 'utf8');
const writePage = readFileSync(resolve(root, 'src/pages/Write.tsx'), 'utf8');

const requiredSnippets = [
  'novel_ai_writer.write.v3.0',
  '上下文包是最高事实源',
  'required_beats',
  'opening_bridge',
  'forbidden_moves',
  'context_gaps',
  'closed_plot_threads',
  'get_character_knowledge',
  'search_novel_text',
  '正文不得输出分析、提纲、读者说明、工具痕迹',
  '本章执行指令',
  '<story> 标签内只能写小说正文',
  '风格建议不能覆盖硬性事实规则',
];

const missing = requiredSnippets.filter((snippet) => !promptTemplate.includes(snippet));
if (missing.length > 0) {
  console.error(`writingPrompt.ts 缺少关键约束: ${missing.join(', ')}`);
  process.exit(1);
}

if (!writePage.includes("from '../lib/writingPrompt'")) {
  console.error('Write.tsx 未使用版本化 writingPrompt 模板。');
  process.exit(1);
}

const inlinePromptMarkers = [
  'const prompt = `请撰写本章小说正文。',
  'systemPrompt: `你是一个顶级网文作家',
];
const inlineMarkers = inlinePromptMarkers.filter((snippet) => writePage.includes(snippet));
if (inlineMarkers.length > 0) {
  console.error(`Write.tsx 仍保留旧的大段内联 prompt: ${inlineMarkers.join(', ')}`);
  process.exit(1);
}

// Execute the same pure prompt functions used by the editor on Node 20.
const { outputText } = ts.transpileModule(promptTemplate, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const prompt = await import('data:text/javascript;base64,' + Buffer.from(outputText).toString('base64'));
const hidden = 'FUTURE_CHAPTER_SENTINEL';
const preview = {
  context_pack_version: 2,
  current_chapter: { chapter_id: 'c12', chapter_index: 2, outline: hidden },
  chapter_contract: {
    required_beats: ['核实账本'],
    target_words: 2300,
    outline_status: { next_chapter: hidden },
  },
  budget: { hash: 'preview-hash', unexpected: hidden },
  legacy: { previous_chapters: [hidden] },
  source_refs: { chapters: [hidden] },
  outline_focus: { future: hidden },
  character_knowledge: { 沈清: [{ fact: hidden }] },
};
const confirmation = prompt.buildChapterConfirmation(preview);
assert.equal(confirmation.current_chapter.chapter_index, 2);
assert.equal(confirmation.chapter_contract.target_words, 2300);
assert.deepEqual(confirmation.chapter_contract.required_beats, ['核实账本']);
assert.equal(confirmation.budget.hash, 'preview-hash');
assert.ok(!JSON.stringify(confirmation).includes(hidden));
const input = {
  contextPack: preview, volumeTitle: '第二卷', chapterTitle: '暗流',
  volumeChapterIndex: 2, chapterIndex: 12, totalChaptersInVolume: 8,
  chapterSummary: '核实账本', keyEventsText: '', involvedCharacters: ['沈清'],
  customRequirements: '', currentDraft: '旧稿', qualityIssues: [], qualityMetrics: {},
  qualityStatus: 'warning', activeSkillIds: [], availableSkills: [],
};
const system = prompt.buildWritingSystemPrompt(input);
assert.ok(!system.includes(hidden));
assert.match(system, /get_character_knowledge/);
assert.match(system, /get_story_state/);
assert.match(system, /finish_research/);
assert.match(system, /sources 是字符串数组/);
assert.doesNotMatch(system, /think_out_loud|prepare_chapter_context/);
assert.match(writePage, /semanticReview,\s*resumeResearch/);
assert.match(writePage, /summarizeAgentReview\(metrics, semanticReview\)/);
assert.match(writePage, /setAgentReviewReminder\(reviewReminder\)/);
assert.match(writePage, /agentReviewReminder && combinedQualityStatus === 'pass' \? 'warning'/);

// Exercise the editor's pure formatter without importing React or the Tauri bridge.
const page = ts.createSourceFile('Write.tsx', writePage, ts.ScriptTarget.ES2020, true, ts.ScriptKind.TSX);
const formatter = page.statements.find(node =>
  ts.isFunctionDeclaration(node) && node.name?.text === 'summarizeAgentReview');
assert.ok(formatter);
const js = ts.transpileModule('export ' + formatter.getText(page), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
}).outputText;
const { summarizeAgentReview: summarize } = await import(
  'data:text/javascript;base64,' + Buffer.from(js).toString('base64'));
const passed = {
  semantic_review_enabled: true, semantic_review_status: 'pass', semantic_review_score: 100,
  semantic_beats_total: 3, semantic_beats_covered: 3, missing_literal_count: 0,
  blocked_rule_codes: [], semantic_issue_codes: [], uncovered_beat_numbers: [],
};
const clean = summarize(passed, true);
assert.match(clean.summary, /语义审稿通过.*100\/100.*3\/3/);
assert.equal(clean.reminder, '');
for (const [change, expected] of [
  [{ missing_literal_count: 2 }, /缺少 2 个指定原词/],
  [{ blocked_rule_codes: ['repeated_paragraph', 'repeated_paragraph'] }, /^本地阻断（段落重复）$/],
  [{ uncovered_beat_numbers: [1, 0, -3, 3, 3, 1.2, hidden] }, /必写点第 1、3 项未覆盖/],
  [{ semantic_issue_codes: ['motivation_gap', 'causal_gap'] }, /人物动机、因果衔接/],
]) {
  const report = summarize({ ...passed, ...change }, true);
  assert.doesNotMatch(report.summary, /通过/);
  assert.match(report.reminder, expected);
}
const unknown = summarize({
  ...passed, blocked_rule_codes: [hidden], semantic_issue_codes: [hidden], excerpt: hidden, apiKey: hidden,
}, true);
assert.ok(!JSON.stringify(unknown).includes(hidden));
assert.match(unknown.reminder, /其他问题/);
assert.match(summarize({}, true).reminder, /语义审稿未完成/);
const disabled = summarize({ semantic_review_enabled: false, missing_literal_count: 1 }, true);
assert.match(disabled.summary, /未启用/);
assert.match(disabled.reminder, /缺少 1 个指定原词/);
const blocked = summarize({ semantic_review_status: 'blocked', semantic_review_score: 0 }, true);
assert.match(blocked.summary, /严重问题.*0\/100/);
assert.match(blocked.reminder, /严重问题/);
assert.match(summarize({ semantic_review_status: 'warning' }, true).reminder, /待改进/);
const withSkills = prompt.buildWritingSystemPrompt({
  ...input, activeSkillIds: ['mystery'], availableSkills: [{id:'mystery', name:'悬疑', description:'伏笔'}],
});
assert.match(withSkills, /本章执行指令/);
assert.doesNotMatch(withSkills, /think_out_loud|prepare_chapter_context/);

// Both writing and repair must retain the original editor on cancellation,
// command failure, empty text or a partial/ambiguous story.
const response = {success: true, data: ' <story>\n门外传来雨声。\n沈青停步。\n</story>\n'};
assert.equal(prompt.completedAgentStory(response, false), '门外传来雨声。\n沈青停步。');
assert.equal(prompt.completedAgentStory(response, true), null);
assert.equal(prompt.completedAgentStory({...response, success:false}, false), null);
for (const data of [null, '', '<story> </story>', '<story>未完', '模型拒绝', '<story>一</story><story>二</story>']) {
  assert.equal(prompt.completedAgentStory({success:true, data}, false), null);
}
for (const build of [prompt.buildWritingUserPrompt, prompt.buildQualityRevisionUserPrompt]) {
  const text = build(input);
  assert.ok(!text.includes(hidden));
  assert.match(text, /character_knowledge/);
  assert.match(text, /closed_plot_threads/);
  assert.match(text, /全书第12章.*第二卷.*第2章/);
}
console.log('writing prompt contract check passed');
