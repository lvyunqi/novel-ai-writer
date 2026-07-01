import { useEffect } from 'react'
import { AppLayout } from './components/layout/AppLayout'
import { useAppStore } from './store'
import { motion, AnimatePresence } from 'framer-motion'
import { Settings } from './pages/Settings'
import { Terminal } from './pages/Terminal'
import { KnowledgeBase } from './pages/KnowledgeBase'
import { Write } from './pages/Write'
import { OutlineEditor } from './pages/OutlineEditor'
import { ProjectManagement } from './pages/ProjectManagement'
import { PromptTemplateEditor } from './pages/PromptTemplateEditor'
import { WritingProgress } from './pages/WritingProgress'
import Summaries from './pages/Summaries'
import { Inspiration } from './pages/Inspiration'
import { About } from './pages/About'
import { Skills } from './pages/Skills'
import { message } from '@tauri-apps/plugin-dialog'
import { exit } from '@tauri-apps/plugin-process'
import { listen } from '@tauri-apps/api/event'
import type { LlmDebugLog } from './store'

// 设置过期时间：2026年10月31日23时
const EXPIRATION_DATE = new Date('2026-10-31T23:00:00Z').getTime();

/**
 * 主应用组件
 * 控制基于 activePanel 的页面切换
 */
function App() {
  const { activePanel, isDarkMode, themeColor, addLlmDebugLog } = useAppStore()

  useEffect(() => {
    let disposed = false
    let unlisten: (() => void) | undefined
    listen<LlmDebugLog>('llm-debug-log', (event) => {
      addLlmDebugLog(event.payload)
    }).then((dispose) => {
      if (disposed) {
        dispose()
      } else {
        unlisten = dispose
      }
    })

    return () => {
      disposed = true
      if (unlisten) unlisten()
    }
  }, [addLlmDebugLog])

  // 监听主题颜色和暗色模式变化并同步到 DOM Root
  useEffect(() => {
    // 检查是否超过使用期限
    const checkExpiration = async () => {
      const now = new Date().getTime();
      if (now > EXPIRATION_DATE) {
        await message('当前测试版已超过使用期限 (2026年10月31日23:00)。\n程序将退出，请获取最新版本。', {
          title: '授权过期',
          kind: 'error',
        });
        await exit(0);
      }
    };

    checkExpiration();

    const root = document.documentElement;
    // 处理暗色模式
    if (isDarkMode) {
      root.classList.add('dark');
    } else {
      root.classList.remove('dark');
    }

    // 清除旧的主题色类名
    root.className = root.className.replace(/\btheme-[a-z]+\b/g, '').trim();

    // 添加新的主题色类名 (如果不是默认的 blue 则添加)
    if (themeColor !== 'blue') {
      root.classList.add(`theme-${themeColor}`);
    }
  }, [isDarkMode, themeColor])

  return (
    <AppLayout>
      <AnimatePresence mode="wait">
        <motion.div
          key={activePanel}
          initial={{ opacity: 0, y: 10 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: -10 }}
          transition={{ duration: 0.3, ease: 'easeInOut' }}
          className="h-full w-full"
        >
          {/* 按面板渲染对应内容 */}
          {activePanel === 'dashboard' && <ProjectManagement />}
          {activePanel === 'write' && <Write />}
          {activePanel === 'outline' && <OutlineEditor />}
          {activePanel === 'progress' && <WritingProgress />}
          {activePanel === 'knowledge' && <KnowledgeBase />}
          {activePanel === 'terminal' && <Terminal />}
          {activePanel === 'prompts' && <PromptTemplateEditor />}
          {activePanel === 'summaries' && <Summaries />}
          {activePanel === 'inspiration' && <Inspiration />}
          {activePanel === 'settings' && <Settings />}
          {activePanel === 'skills' && <Skills />}
          {activePanel === 'about' && <About />}
        </motion.div>
      </AnimatePresence>
    </AppLayout>
  )
}

export default App
