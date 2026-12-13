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
import { exit } from '@tauri-apps/plugin-process'
import { listen } from '@tauri-apps/api/event'
import { openUrl } from '@tauri-apps/plugin-opener'
import { checkAppUpdate } from './lib/api'
import { showToast } from './components/ui/ToastContainer'
import { appAlert, appUpdateDialog } from './components/ui/AppDialog'
import type { LlmDebugLog } from './store'

const EXPIRATION_DATE = new Date('2027-05-31T23:00:00+08:00').getTime()

const uiText = {
  dismissedPrefix: '\u5df2\u6682\u65f6\u5ffd\u7565',
  dismissedSuffix: '\u66f4\u65b0\u63d0\u9192',
  expiredTitle: '\u6388\u6743\u8fc7\u671f',
  expiredMessage: '\u5f53\u524d\u6d4b\u8bd5\u7248\u5df2\u8d85\u8fc7\u4f7f\u7528\u671f\u9650 (2027\u5e745\u670831\u65e5 23:00 \u5317\u4eac\u65f6\u95f4)\u3002\n\u7a0b\u5e8f\u5c06\u9000\u51fa\uff0c\u8bf7\u83b7\u53d6\u6700\u65b0\u7248\u672c\u3002',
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

      const accepted = await appUpdateDialog(update)

      if (accepted) {
        const artifact = update.selected_artifact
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
        await appAlert({
          title: uiText.expiredTitle,
          message: uiText.expiredMessage,
          variant: 'error',
          confirmText: '退出程序',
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
