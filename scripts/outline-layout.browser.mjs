import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { createElement } from 'react';
import { createRoot } from 'react-dom/client';
import '../src/index.css';

const check = (ok, message) => {
  if (!ok) throw new Error(message);
};
async function waitFor(predicate, message) {
  for (let i = 0; i < 150; i++) {
    if (predicate()) return;
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  throw new Error(message + '\n' + document.body.innerText);
}
const button = label => [...document.querySelectorAll('main button')].find(el => el.textContent.trim().startsWith(label));
const title = () => document.querySelector('main input[type="text"]')?.value;
const progress = () => document.querySelector('main progress');
function click(label) {
  const el = button(label);
  check(el && !el.disabled, label + '不可操作');
  el.scrollIntoView({ block: 'nearest' });
  const rect = el.getBoundingClientRect();
  const nav = document.querySelector('.mobile-nav').getBoundingClientRect();
  check(rect.height >= 44 && rect.width >= 44, label + '触控区域过小 ' + rect.width + '×' + rect.height);
  check(rect.left >= 0 && rect.right <= innerWidth && rect.top >= 0 && rect.bottom <= nav.top + 1, label + '超出可用视口');
  el.click();
}

async function run() {
  // In the second volume, chapter 3 already has a manuscript. A file of the
  // same name as chapter 2 in another volume must not exclude chapter 2.
  const chapter = (id, title) => ({
    id, title, summary: title + '的摘要', level: 2, status: 'not_started', key_events: [], characters_involved: [],
  });
  const chapters = [chapter('a', '雾港'), chapter('b', '海/图'), chapter('c', '归航')];
  const volumes = [
    { id: 'v1', level: 1, title: '序卷', summary: '出发', children: [chapter('intro', '雾港')] },
    { id: 'v2', level: 1, title: '风:潮', summary: '追寻', children: chapters },
  ];
  const proposals = [
    { chapter_id: 'c', chapter_index: 4, title: '夜航归途' },
    { chapter_id: 'a', chapter_index: 2, title: '雾中来信' },
  ];
  const requests = [];
  const commits = [];
  let failSave;
  let pendingRequest;
  let cancelled;
  mockWindows('main');
  mockIPC((command, args) => {
    if (command === 'plugin:store|load') return 1;
    if (command === 'plugin:store|get') return [undefined, false];
    if (command === 'plugin:store|set' || command === 'plugin:store|save') return;
    if (command === 'load_outline') return {
      success: true, data: JSON.stringify({ title: '试读', total_target_chapters: 4, volumes }),
    };
    if (command === 'load_project_theme') return { success: true, data: 'null' };
    if (command === 'list_chapters') return [
      { volume: '序卷', filename: '雾港.md', title: '雾港' },
      { volume: '风_潮', filename: '海_图.md', title: '海_图' },
    ];
    if (command === 'cancel_agent_run') {
      cancelled = args.generationId;
      pendingRequest?.({ success: false, error: '已停止' });
      return true;
    }
    if (command === 'chat_stream') {
      requests.push(args);
      if (requests.length === 3) return new Promise(resolve => { pendingRequest = resolve; });
      return { success: true, data: JSON.stringify(proposals) };
    }
    if (command === 'batch_update_chapter_titles') {
      commits.push(args.updates);
      if (commits.length === 1) return new Promise(resolve => {
        failSave = () => resolve({ success: false, error: '模拟写入冲突' });
      });
      for (const update of args.updates) chapters.find(item => item.id === update.chapter_id).title = update.title;
      return { success: true };
    }
    throw new Error('Unexpected IPC ' + command);
  }, { shouldMockEvents: true });

  const { useAppStore } = await import('../src/store');
  const { AppLayout } = await import('../src/components/layout/AppLayout');
  const { OutlineEditor } = await import('../src/pages/OutlineEditor');
  useAppStore.setState({ projectPath: '虚构项目', activePanel: 'outline', llmApiKey: 'mock', llmMaxTokens: 4096 });
  const root = createRoot(document.getElementById('root'));
  root.render(createElement(AppLayout, null, createElement(OutlineEditor)));
  await waitFor(() => title() === '序卷', '大纲加载失败');
  check(innerWidth === 360 && !button('第3章') && button('大纲目录')?.ariaExpanded === 'false', '窄屏目录未收起');
  for (const width of [320, 360, 390, 430]) {
    window.frameElement.width = String(width);
    await waitFor(() => innerWidth === width, '大纲窗口没有完成缩放');
    const add = button('添加章节');
    const range = document.createRange();
    range.selectNodeContents(add.lastChild);
    check(range.getClientRects().length === 1 && add.scrollWidth <= add.clientWidth + 1, width + ' 像素的添加章节按钮出现挤压');
  }
  window.frameElement.width = '360';
  await waitFor(() => innerWidth === 360, '未恢复大纲窗口宽度');
  click('大纲目录');
  await waitFor(() => button('第3章 海/图') && button('收起目录')?.ariaExpanded === 'true', '目录展开失败');
  click('第3章 海/图');
  await waitFor(() => title() === '海/图' && !button('第3章'), '选章后目录未收起或编辑器标题有误');
  click('大纲目录');
  await waitFor(() => button('风:潮'), '无法重新打开目录');
  click('风:潮');
  await waitFor(() => title() === '风:潮' && button('批量命名'), '未切换到第二卷');
  click('批量命名');
  await waitFor(() => failSave && progress()?.max === 2, '未按已有正文筛选命名目标');
  check(progress().value === 0 && button('保存').disabled, '写入未返回就更新了进度或解锁了编辑');
  failSave();
  await waitFor(() => button('重试并继续'), '命令返回失败后没有重试入口');
  check(progress().value === 0 && document.querySelector('main [role="status"]').textContent.includes('模拟写入冲突'),
    '保存失败仍记为成功或未显示具体原因');
  root.render(null);
  await waitFor(() => !progress(), '卸载大纲页失败');
  root.render(createElement(AppLayout, null, createElement(OutlineEditor)));
  await waitFor(() => title() === '风:潮' && button('重试并继续'), '没有恢复暂停的任务和目标卷');
  click('重试并继续');
  await waitFor(() => commits.length === 2 && !progress() && button('批量命名'), '重新命名未完成');
  check(requests.length === 2 && requests.every(request => request.requestId) &&
    requests[0].requestId !== requests[1].requestId, '重试未重新发起独立请求');
  for (const request of requests) {
    const prompt = request.messages.at(-1).content;
    const targets = [...prompt.matchAll(/^chapter_id="([^"]+)" 第(\d+)章/gm)].map(match => match.slice(1).join('/'));
    check(request.emitContent === false && targets.join() === 'a/2,c/4', '命名请求的目标 ID、全书章号或流式预览参数有误');
  }
  for (const updates of commits) {
    check(updates.length === 2 && proposals.every(proposal => updates.some(update =>
      update.chapter_id === proposal.chapter_id && update.chapter_index === proposal.chapter_index && update.title === proposal.title)),
    '乱序返回后章名写错章节或覆盖已有正文');
  }
  click('大纲目录');
  await waitFor(() => button('第2章 雾中来信') && button('第3章 海/图') && button('第4章 夜航归途'), '目录未刷新正确章名');
  click('收起目录');
  await waitFor(() => !button('第2章'), '目录未按操作收起');
  click('批量命名');
  await waitFor(() => pendingRequest && button('暂停'), '没有暂停入口');
  // A narrow fallback font on Linux can make two characters too small to tap.
  button('暂停').style.fontSize = '8px';
  click('暂停');
  await waitFor(() => button('继续生成') && cancelled, '暂停后未保留目标');
  check(cancelled === requests[2].requestId && commits.length === 2, '错误取消了其他任务或写入取消结果');
  root.render(null);
  await waitFor(() => !progress(), '无法离开暂停中的大纲');
  root.render(createElement(AppLayout, null, createElement(OutlineEditor)));
  await waitFor(() => title() === '风:潮' && button('继续生成'), '暂停后无法恢复本卷');
  click('继续生成');
  await waitFor(() => commits.length === 3 && !progress(), '恢复后未提交');
  check(!localStorage.getItem('outline:paused:虚构项目'), '生成完成后未清理暂停记录');
  window.frameElement.width = '1366';
  await waitFor(() => button('第2章 雾中来信') && !button('大纲目录') && title() === '风:潮', '切回桌面后目录或选卷丢失');
  root.unmount();
}

const report = body => fetch('/outline-result', { method: 'POST', body });
run().then(() => report('ok'), error => report(error.stack || String(error)));
