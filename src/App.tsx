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
import { confirm, message } from '@tauri-apps/plugin-dialog'
import { exit } from '@tauri-apps/plugin-process'
import { listen } from '@tauri-apps/api/event'
import { openUrl } from '@tauri-apps/plugin-opener'
import { checkAppUpdate } from './lib/api'
import { showToast } from './components/ui/ToastContainer'
import type { LlmDebugLog } from './store'

const EXPIRATION_DATE = new Date('2026-10-31T23:00:00Z').getTime()

const uiText = {
  updateTitle: '\u53d1\u73b0\u65b0\u7248\u672c',
  recommendedPackage: '\u63a8\u8350\u5b89\u88c5\u5305\uff1a',
  openDownload: '\u662f\u5426\u73b0\u5728\u6253\u5f00\u4e0b\u8f7d\u9875\u9762\uff1f',
  dismissedPrefix: '\u5df2\u6682\u65f6\u5ffd\u7565',
  dismissedSuffix: '\u66f4\u65b0\u63d0\u9192',
  expiredTitle: '\u6388\u6743\u8fc7\u671f',
  expiredMessage: '\u5f53\u524d\u6d4b\u8bd5\u7248\u5df2\u8d85\u8fc7\u4f7f\u7528\u671f\u9650 (2026\u5e7410\u670831\u65e5 23:00)\u3002\n\u7a0b\u5e8f\u5c06\u9000\u51fa\uff0c\u8bf7\u83b7\u53d6\u6700\u65b0\u7248\u672c\u3002',
}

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

  useEffect(() => {
    let cancelled = false

    const runStartupUpdateCheck = async () => {
      const update = await checkAppUpdate()
      if (cancelled || !update?.update_available) return

      const dismissedKey = `zhimeng-update-dismissed:${update.latest_tag}`
      if (localStorage.getItem(dismissedKey) === '1') return

      const artifact = update.selected_artifact
      const packageLine = artifact ? `\n${uiText.recommendedPackage}${artifact.filename}` : ''
      const accepted = await confirm(
        `${uiText.updateTitle} ${update.latest_tag}\uff0c\u5f53\u524d\u7248\u672c ${update.current_version}\u3002${packageLine}\n\n${update.summary || uiText.openDownload}`,
        { title: uiText.updateTitle, kind: 'info' },
      )

      if (accepted) {
        const targetUrl = artifact?.url || update.manifest_url
        if (targetUrl) {
          await openUrl(targetUrl)
        }
      } else {
        localStorage.setItem(dismissedKey, '1')
        showToast(`${uiText.dismissedPrefix} ${update.latest_tag} ${uiText.dismissedSuffix}`, 'info')
      }
    }

    runStartupUpdateCheck().catch((error) => {
      console.warn('Startup update check failed:', error)
    })

    return () => {
      cancelled = true
    }
  }, [])

  useEffect(() => {
    const checkExpiration = async () => {
      if (Date.now() > EXPIRATION_DATE) {
        await message(uiText.expiredMessage, {
          title: uiText.expiredTitle,
          kind: 'error',
        })
        await exit(0)
      }
    }

    checkExpiration()

    const root = document.documentElement
    if (isDarkMode) {
      root.classList.add('dark')
    } else {
      root.classList.remove('dark')
    }

    root.className = root.className.replace(/\btheme-[a-z]+\b/g, '').trim()
    if (themeColor !== 'blue') {
      root.classList.add(`theme-${themeColor}`)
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
