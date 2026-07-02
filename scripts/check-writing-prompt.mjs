import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const root = process.cwd();
const promptTemplate = readFileSync(resolve(root, 'src/lib/writingPrompt.ts'), 'utf8');
const writePage = readFileSync(resolve(root, 'src/pages/Write.tsx'), 'utf8');

const requiredSnippets = [
  'novel_ai_writer.write.v2',
  '上下文包是最高事实源',
  'required_beats',
  'opening_bridge',
  'forbidden_moves',
  'context_gaps',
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

console.log('writing prompt contract check passed');
