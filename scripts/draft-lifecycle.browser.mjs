import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { emit } from '@tauri-apps/api/event';
import { createElement } from 'react';
import { createRoot } from 'react-dom/client';
import '../src/index.css';
import { makeDraftKey, queueDraft, flushDraft, readDraft, clearDraft, useDrafts } from '../src/lib/drafts';

const check = (condition, label) => {
  if (!condition) throw new Error(label);
};
async function waitFor(predicate, label) {
  for (let n = 0; n < 150; n++) {
    if (predicate()) return;
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  throw new Error(label);
}
const project = '虚构项目 A';
const key = makeDraftKey(project, 'c1');
const other = makeDraftKey('虚构项目 B', 'c1');
const empty = makeDraftKey(project, 'c2');
const report = body => fetch('/result', { method: 'POST', body });

async function run() {
  // Reload the entire document rather than reading the in-memory draft cache.
  if (!sessionStorage.getItem('written')) {
    check(key !== other && key !== empty, '项目或章节键冲突');
    check(!await readDraft(key), '空章节不应含草稿');
    const first = queueDraft(key, '旧稿', 'v1');
    const writing = flushDraft(key);
    queueDraft(key, '新稿', 'v1');
    clearDraft(key, first.id);
    queueDraft(other, '雪'.repeat(1_500_001), 'missing');
    queueDraft(empty, '', 'v3');
    await Promise.all([writing, flushDraft(key), flushDraft(other), flushDraft(empty)]);
    check(useDrafts.getState()[key].status === 'saved', '写入未完成');
    sessionStorage.setItem('written', '1');
    location.reload();
    return;
  }

  check((await readDraft(key))?.content === '新稿', '迟到的清理覆盖了新稿');
  check((await readDraft(other))?.content.length === 1_500_001, '长稿被截断或串台');
  check((await readDraft(empty))?.content === '', '清空正文后无法恢复空稿');
  check((await readDraft(empty))?.baseRevision === 'v3', '草稿丢失来源版本');
  clearDraft(empty, (await readDraft(empty)).id);
  await flushDraft(empty);
  check(!await readDraft(empty), '确认版本后草稿未清理');

  // Another WebView committed its own edit after our initial read. The
  // IndexedDB compare-and-set must retain both that record and our local edit.
  const db = await new Promise((resolve, reject) => {
    const open = indexedDB.open('zhimeng-writing');
    open.onsuccess = () => resolve(open.result);
    open.onerror = () => reject(open.error);
  });
  const remote = { ...await readDraft(other), id: 'remote', content: '其他窗口' };
  const access = change => new Promise((resolve, reject) => {
    const tx = db.transaction('drafts', 'readwrite');
    const request = change(tx.objectStore('drafts'));
    tx.oncomplete = () => resolve(request.result);
    tx.onabort = () => reject(tx.error);
  });
  await access(store => store.put(remote, other));
  queueDraft(other, '本窗口', 'v1');
  await flushDraft(other);
  check(useDrafts.getState()[other].status === 'error', '跨窗口冲突误报保存成功');
  check((await readDraft(other))?.content === '本窗口', '跨窗口冲突丢失当前编辑');
  check((await access(store => store.get(other))).content === '其他窗口', '跨窗口冲突覆盖远端编辑');

  let resolveCommand;
  let nextResult;
  let savedArgs;
  let saveOutcome;
  let statusPatch;
  const chapter = {
    id: 'c4', level: 2, title: '雾港', summary: '调查', status: 'not_started',
    key_events: [], characters_involved: [],
  };
  const snapshots = new Map();
  const histories = new Map();
  mockWindows('main');
  mockIPC((command, args) => {
    if (command === 'plugin:store|load') return 1;
    if (command === 'plugin:store|get') return [undefined, false];
    if (command === 'plugin:store|set' || command === 'plugin:store|save') return;
    if (command === 'load_outline') return {
      success: true, data: JSON.stringify({
        title: '测试书', total_target_chapters: 1,
        volumes: [{ id: 'v1', level: 1, title: '卷一', children: [chapter] }],
      }),
    };
    if (command === 'list_skills') return [];
    if (command === 'check_state_delta_sync' || command === 'preview_chapter_context') return { success: false };
    if (command === 'update_outline_node') {
      statusPatch = args;
      return { success: true };
    }
    if (command === 'read_chapter_versioned') return { success: true, data: '', revision: 'missing' };
    if (command === 'save_chapter_versioned') {
      savedArgs = args;
      return saveOutcome ?? { success: false, revision: 'new', error: '版本冲突' };
    }
    if (command === 'agent_write') return nextResult;
    if (command === 'get_agent_run_snapshot') return snapshots.get(args.generationId) ?? null;
    if (command === 'get_agent_run_events')
      return histories.get(args.generationId).filter(e => e.sequence > args.afterSequence).slice(0, args.limit);
    throw new Error('Unexpected IPC ' + command);
  }, { shouldMockEvents: true });
  const { useAppStore } = await import('../src/store');
  const { readChapterVersioned, saveChapterVersioned } = await import('../src/lib/api');
  const { revision } = await readChapterVersioned(project, '卷一', '雨.md');
  const result = await saveChapterVersioned(project, '卷一', '雨.md', '作者稿', revision);
  check(!result.success && result.revision === 'new' && savedArgs.expectedRevision === 'missing', '版本冲突未透传');
  const { subscribeWritingRuns, runWritingCommand, eventPatch, chapterRun } = await import('../src/lib/writingRuns');
  const state = useAppStore.getState;
  const task = (id, chapterId, baseDraftId) => state().updateAgentRun(id, {
    projectPath: project, chapterId, baseRevision: 'v1', baseDraftId, status: 'running',
  });
  const event = (generation_id, sequence, event_type, payload) => ({ generation_id, sequence, event_type, payload });
  const dispose = subscribeWritingRuns();
  // A completed model response can still encounter a storage error. Ensure
  // retry saves the same response, even after two runs start in the same tick.
  const failKey = makeDraftKey(project, 'storage');
  await readDraft(failKey);
  await access(store => store.put(remote, failKey));
  task('older', 'storage');
  task('storage', 'storage');
  state().updateAgentRun('older', { status: 'cancelled', startedAt: state().agentRuns.storage.startedAt });
  check(chapterRun(state().agentRuns, project, 'storage').generationId === 'storage', '旧任务覆盖较新的任务');
  nextResult = { success: true, data: '<story>未保存终稿</story>' };
  await runWritingCommand('storage', { generationId: 'storage' });
  check(state().agentRuns.storage.status === 'unsaved', '草稿保存失败却提示任务成功');
  check((await readDraft(failKey))?.content === '未保存终稿', '存储失败未保留临时终稿');
  await access(store => store.delete(failKey));
  await flushDraft(failKey);
  check(state().agentRuns.storage.status === 'completed', '重试成功后状态没有恢复');
  check((await access(store => store.get(failKey))).content === '未保存终稿', '重试没有写入终稿');
  db.close();

  const oldId = (await readDraft(key)).id;
  task('run', 'c1', oldId);
  nextResult = new Promise(resolve => { resolveCommand = resolve; });
  const pending = runWritingCommand('run', { generationId: 'run' });
  const runState = () => state().agentRuns.run;
  check(!eventPatch(runState(), event('other', 1, 'action', '错误任务')), '任务串台');
  await emit('agent-run-event', event('run', 1, 'action', '查证'));
  await emit('agent-run-event', event('run', 1, 'action', '重复'));
  await emit('agent-run-event', event('run', 2, 'reasoning', 'PRIVATE_REASONING'));
  await emit('agent-run-event', event('run', 3, 'token', '<story>片段'));
  await emit('agent-run-event', event('run', 4, 'done', { status: 'completed' }));
  check(runState().actions.join() === '查证', '重复事件未过滤');
  check(!/PRIVATE_REASONING|片段/.test(JSON.stringify(runState())), '运行记录包含预览或推理原文');
  check(runState().status === 'running' && (await readDraft(key)).id === oldId, 'done 提前覆盖了草稿');
  resolveCommand({ success: true, data: '<story>终稿</story>' });
  await pending;
  check(runState().status === 'completed' && (await readDraft(key))?.content === '终稿', '命令返回后未采纳终稿');

  task('partial', 'c1', 'run');
  nextResult = { success: true, data: '<story>被截断' };
  await runWritingCommand('partial', { generationId: 'partial' });
  check(state().agentRuns.partial.status === 'failed' && (await readDraft(key)).id === 'run', '截断结果覆盖原稿');

  task('cancel', 'c1', 'run');
  nextResult = new Promise(resolve => { resolveCommand = resolve; });
  const stopping = runWritingCommand('cancel', { generationId: 'cancel' });
  await emit('agent-run-event', event('cancel', 1, 'done', { status: 'cancelled' }));
  resolveCommand({ success: true, data: '<story>取消稿</story>' });
  await stopping;
  check(state().agentRuns.cancel.status === 'cancelled' && (await readDraft(key)).id === 'run', '取消后原稿被替换');

  task('late', 'c1', 'run');
  nextResult = new Promise(resolve => { resolveCommand = resolve; });
  const stale = runWritingCommand('late', { generationId: 'late' });
  queueDraft(key, '作者后续编辑', 'v1');
  resolveCommand({ success: true, data: '<story>旧任务返回</story>' });
  await stale;
  check((await readDraft(key)).content === '作者后续编辑', '较晚返回的生成覆盖了新编辑');

  task('missed', 'c2');
  snapshots.set('missed', { generation_id: 'missed', status: 'completed', first_sequence: 1, last_sequence: 3 });
  histories.set('missed', [
    event('missed', 1, 'started', { status: 'running' }),
    event('missed', 2, 'token', '<story>恢复稿</story>'),
    event('missed', 3, 'done', { status: 'completed' }),
  ]);
  document.dispatchEvent(new Event('visibilitychange'));
  await waitFor(() => state().agentRuns.missed.status !== 'running', '回放超时');
  check(state().agentRuns.missed.status === 'completed' && (await readDraft(empty))?.content === '恢复稿', '回放未恢复完成稿');
  task('orphan', 'c3');
  document.dispatchEvent(new Event('visibilitychange'));
  await waitFor(() => state().agentRuns.orphan.status === 'interrupted', '进程回收后任务仍标记为运行中');

  // Use the actual React editor to exercise unmount and return during a run.
  const { Write } = await import('../src/pages/Write');
  const { AppLayout } = await import('../src/components/layout/AppLayout');
  const editorKey = makeDraftKey(project, chapter.id);
  const root = createRoot(document.getElementById('root'));
  const editor = () => document.querySelector('.writing-page textarea');
  const mount = () => root.render(createElement(AppLayout, null, createElement(Write)));
  const save = () => [...document.querySelectorAll('.writing-page button')].find(button => button.textContent.trim() === '保存');
  const canSave = () => save()?.disabled === false;
  const type = value => {
    const area = editor();
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(area, value);
    area.dispatchEvent(new Event('input', { bubbles: true }));
  };
  useAppStore.setState({ projectPath: project, pendingChapterId: chapter.id, activePanel: 'write' });
  mount();
  await waitFor(() => editor() && !editor().readOnly && canSave(), '未加载待写章节');
  const nav = () => document.querySelector('.mobile-nav');
  const editorFits = () => editor().clientHeight > 90 && editor().getBoundingClientRect().bottom <= nav().getBoundingClientRect().top + 2;
  check(innerWidth === 360 && editorFits(), '窄屏正文被导航遮挡');
  check(save().offsetHeight >= 44 && save().getBoundingClientRect().right <= innerWidth, '窄屏保存操作过小或越界');
  editor().focus();
  window.frameElement.height = '340';
  await waitFor(() => nav().offsetHeight === 0 && editor().getBoundingClientRect().bottom <= 340, '模拟键盘缩小视口后正文越界');
  window.frameElement.height = '760';
  await waitFor(() => nav().offsetHeight > 0 && editorFits(), '收起键盘后没有恢复导航');
  window.frameElement.width = '760';
  window.frameElement.height = '360';
  await waitFor(() => innerWidth === 760 && innerHeight === 360 && editorFits(), '横屏正文被导航遮挡');
  window.frameElement.width = '360';
  window.frameElement.height = '760';
  await waitFor(() => innerHeight === 760 && editorFits(), '旋转后正文尺寸异常');
  window.frameElement.width = '320';
  document.documentElement.style.fontSize = '200%';
  await waitFor(() => innerWidth === 320 && editorFits(), '文本放大后无法使用编辑器');
  check(save().getBoundingClientRect().right <= innerWidth && save().getBoundingClientRect().left >= 0, '文本放大后无法保存');
  document.documentElement.style.removeProperty('font-size');
  const directory = () => document.querySelector('.writing-page button[title="切换左边栏"]');
  const assistant = () => document.querySelector('.writing-page button[title="切换右侧 AI 助手面板"]');
  const panelState = (left, right) => directory()?.ariaExpanded === String(left) && assistant()?.ariaExpanded === String(right);
  const checkToolbar = () => {
    const box = save().getBoundingClientRect();
    return box.right <= editor().getBoundingClientRect().right + 1 && box.left > directory().getBoundingClientRect().right;
  };
  for (const width of [1100, 1280, 1366]) {
    window.frameElement.width = String(width);
    await waitFor(() => innerWidth === width && !nav() && panelState(true, false), '中等宽度未保留单侧栏');
    assistant().click();
    await waitFor(() => panelState(false, true) && document.body.innerText.includes('写作准备'), '打开助手未收起目录');
    // Wait for the outgoing drawer to unmount before measuring settled widths.
    await waitFor(() => !document.body.innerText.includes('章节目录') && editor().clientWidth >= 360 && checkToolbar(), '助手挤压正文或遮住保存');
    directory().click();
    await waitFor(() => panelState(true, false) && !document.body.innerText.includes('写作准备') && checkToolbar(), '打开目录未收起助手');
  }
  window.frameElement.width = '1440';
  await waitFor(() => !nav() && panelState(true, true) && editor()?.clientWidth >= 400 && checkToolbar(), '宽屏没有切回三栏布局');
  window.frameElement.width = '360';
  await waitFor(() => nav() && editorFits(), '窄屏分屏恢复失败');
  type('作者初稿');
  root.render(null);
  await waitFor(() => !editor() && useDrafts.getState()[editorKey]?.status === 'saved', '卸载未保存待写草稿');
  const base = await readDraft(editorKey);
  check(base?.content === '作者初稿', '作者初稿与编辑器内容不符');
  state().updateAgentRun('background', {
    projectPath: project, chapterId: chapter.id, baseRevision: 'missing', baseDraftId: base.id,
  });
  nextResult = new Promise(resolve => { resolveCommand = resolve; });
  const background = runWritingCommand('background', { generationId: 'background' });
  mount();
  await waitFor(() => editor()?.readOnly && editor().value === '作者初稿', '返回写作页未接回任务与原稿');
  await emit('agent-run-event', event('background', 1, 'action', '正在核对卷一中的人物关系'));
  await emit('agent-run-event', event('background', 2, 'reasoning', 'PRIVATE_REASONING'));
  await waitFor(() => document.body.innerText.includes('分析资料'), '写作阶段未显示');
  const activity = document.querySelector('[aria-label="写作任务"]');
  activity.querySelector('button[aria-expanded]').click();
  await waitFor(() => activity.innerText.includes('正在核对卷一中的人物关系'), '任务详情没有展示已经执行的动作');
  check(!document.body.innerText.includes('PRIVATE_REASONING'), '任务面板泄露原始推理');
  await emit('agent-run-event', event('background', 3, 'done', { status: 'completed', metrics: {
    research_rounds: 1, compacted: 0, tool_results: [true, false], total_tokens: 123,
    sources: [{ source: '卷一/前文.md', line_start: 2, line_end: 7 }],
  } }));
  resolveCommand({ success: true, data: '<story>后台新稿</story>' });
  await background;
  await waitFor(() => editor()?.value === '后台新稿' && !editor().readOnly && canSave(), '后台新稿未恢复到编辑器');
  await waitFor(() => activity.innerText.includes('卷一/前文.md') && activity.innerText.includes('2–7') &&
    activity.innerText.includes('工具成功 1/2'), '任务没有展示核实的行号及工具成败');
  activity.querySelector('button[aria-expanded]').click();
  save().click();
  await waitFor(() => savedArgs.content === '后台新稿' && canSave(), '没有发起新稿保存');
  check((await readDraft(editorKey))?.content === '后台新稿' && !statusPatch, '版本冲突丢稿或错误完成章节');

  let resolveSave;
  type('待保存版本');
  saveOutcome = new Promise(resolve => { resolveSave = resolve; });
  save().click();
  await waitFor(() => savedArgs.content === '待保存版本', '未提交作者修改');
  type('保存期间的新输入');
  resolveSave({ success: true, revision: 'newest' });
  await waitFor(() => useDrafts.getState()[editorKey]?.draft?.baseRevision === 'newest' && canSave(), '后续修改未沿用新版本');
  check((await readDraft(editorKey))?.content === '保存期间的新输入', '保存时丢失新输入');
  saveOutcome = { success: true, revision: 'latest' };
  save().click();
  await waitFor(() => statusPatch && !useDrafts.getState()[editorKey]?.draft, '新稿保存后未清理对应草稿');
  check(savedArgs.expectedRevision === 'newest', '重复提交沿用旧版本');
  check(!('title' in statusPatch || 'summary' in statusPatch), '状态修改覆盖了大纲编辑');
  check(savedArgs.chapterId === chapter.id, '保存时未校验稳定章节 ID');
  // Advance just the editor's 30 s timer and keep IndexedDB/React timing real.
  const timer = window.setTimeout;
  statusPatch = undefined;
  let autoSave;
  window.setTimeout = (fn, delay, ...args) => {
    if (delay === 30000) {
      autoSave = fn;
      return 0;
    }
    return timer(fn, delay, ...args);
  };
  type('尚未写完的章节');
  window.setTimeout = timer;
  check(autoSave, '自动保存计时器未启动');
  autoSave();
  await waitFor(() => savedArgs.content === '尚未写完的章节' && canSave() && !useDrafts.getState()[editorKey]?.draft,
    '自动保存未写入正文');
  check(!statusPatch, '自动保存将未完成章节标为已完成');
  root.unmount();
  dispose();
  await report('ok');
}

run().catch(error => report(error.stack || String(error)));
