import { motion } from 'framer-motion'
import {
  AlertCircle,
  CheckCircle2,
  Clock,
  Code,
  Download,
  Info,
  Mail,
  MessageCircle,
  RefreshCw,
  ShieldCheck,
} from 'lucide-react'
import { useEffect, useState } from 'react'
import { getVersion } from '@tauri-apps/api/app'
import { openUrl } from '@tauri-apps/plugin-opener'
import { checkAppUpdate, type AppUpdateInfo } from '../lib/api'
import { isMobilePlatform } from '../lib/platform'
import { cn } from '../lib/utils'
import { showToast } from '../components/ui/ToastContainer'
import { appUpdateDialog } from '../components/ui/AppDialog'

const text = {
  appName: 'ACME \u7ec7\u68a6',
  beta: 'Beta',
  updateTitle: '\u8f6f\u4ef6\u66f4\u65b0',
  updateDesc: '\u542f\u52a8\u65f6\u4f1a\u81ea\u52a8\u68c0\u67e5\u66f4\u65b0\uff0c\u4e5f\u53ef\u4ee5\u5728\u8fd9\u91cc\u624b\u52a8\u68c0\u67e5\u3002',
  check: '\u68c0\u67e5\u66f4\u65b0',
  checking: '\u68c0\u67e5\u4e2d',
  channelUnavailable: '\u66f4\u65b0\u901a\u9053\u6682\u65f6\u4e0d\u53ef\u7528\uff0c\u8bf7\u7a0d\u540e\u91cd\u8bd5\u3002',
  foundUpdate: '\u53d1\u73b0\u65b0\u7248\u672c',
  latestAlready: '\u5f53\u524d\u5df2\u7ecf\u662f\u6700\u65b0\u7248\u672c',
  checkFailed: '\u68c0\u67e5\u66f4\u65b0\u5931\u8d25\uff1a',
  noDownloadUrl: '\u6ca1\u6709\u53ef\u6253\u5f00\u7684\u66f4\u65b0\u4e0b\u8f7d\u5730\u5740',
  version: '\u7248\u672c',
  currentVersion: '\u5f53\u524d\u7248\u672c',
  latestVersion: '\u6700\u65b0\u7248\u672c',
  updateAvailable: '\u53d1\u73b0\u53ef\u7528\u66f4\u65b0\u3002',
  matchedPackage: '\u5f53\u524d\u7cfb\u7edf\u5b89\u88c5\u5305\uff1a',
  size: '\u5927\u5c0f\uff1a',
  download: '\u4e0b\u8f7d\u5b89\u88c5\u5305',
  copyright: '\u7248\u6743\u4fe1\u606f',
  company: '\u4e91\u4e0a\u6781\u81f4(\u6df1\u5733)\u4e92\u8054\u7f51\u6709\u9650\u516c\u53f8',
  reserved: '\u4fdd\u7559\u6240\u6709\u6743\u5229\u3002',
  developer: '\u5f00\u53d1\u8005\u4fe1\u606f',
  mainDeveloper: '\u4e3b\u8981\u5f00\u53d1\u8005',
  email: '\u90ae\u7bb1:',
  disclaimer1: '\u5f53\u524d\u4e3a Beta \u6d4b\u8bd5\u7248\u672c\uff0c\u529f\u80fd\u53ef\u80fd\u8fd8\u4e0d\u7a33\u5b9a\uff0c\u611f\u8c22\u4f60\u7684\u4f7f\u7528\u548c\u652f\u6301\u3002',
  disclaimer2: '\u4f7f\u7528\u4e2d\u9047\u5230\u95ee\u9898\uff0c\u8bf7\u901a\u8fc7\u4e0a\u65b9\u8054\u7cfb\u65b9\u5f0f\u53cd\u9988\u3002',
  expires: '\u6d4b\u8bd5\u7248\u6388\u6743\u5012\u8ba1\u65f6',
  expired: '\u5df2\u8fc7\u671f',
  day: '\u5929',
  hour: '\u5c0f\u65f6',
  minute: '\u5206\u949f',
  second: '\u79d2',
  expiresAt: '\u5230\u671f\u65f6\u95f4: 2027\u5e745\u670831\u65e5 23:00:00 (\u5317\u4eac\u65f6\u95f4)',
}

function formatBytes(size: number): string {
  if (!Number.isFinite(size) || size <= 0) return '-'
  const units = ['B', 'KB', 'MB', 'GB']
  let value = size
  let unitIndex = 0
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024
    unitIndex += 1
  }
  return `${value.toFixed(unitIndex === 0 ? 0 : 1)} ${units[unitIndex]}`
}

export function About() {
  const isMobile = isMobilePlatform()
  const [timeLeft, setTimeLeft] = useState<string>('')
  const [version, setVersion] = useState<string>('...')
  const [checking, setChecking] = useState(false)
  const [updateInfo, setUpdateInfo] = useState<AppUpdateInfo | null>(null)
  const [updateError, setUpdateError] = useState<string>('')

  useEffect(() => {
    getVersion().then(setVersion).catch(() => setVersion('unknown'))
  }, [])

  useEffect(() => {
    const expirationDate = new Date('2027-05-31T23:00:00+08:00').getTime()

    const calculateTimeLeft = () => {
      const difference = expirationDate - Date.now()

      if (difference <= 0) {
        setTimeLeft(text.expired)
        return
      }

      const days = Math.floor(difference / (1000 * 60 * 60 * 24))
      const hours = Math.floor((difference % (1000 * 60 * 60 * 24)) / (1000 * 60 * 60))
      const minutes = Math.floor((difference % (1000 * 60 * 60)) / (1000 * 60))
      const seconds = Math.floor((difference % (1000 * 60)) / 1000)

      setTimeLeft(`${days}${text.day} ${hours}${text.hour} ${minutes}${text.minute} ${seconds}${text.second}`)
    }

    calculateTimeLeft()
    const timer = setInterval(calculateTimeLeft, 1000)

    return () => clearInterval(timer)
  }, [])

  const handleCheckUpdate = async () => {
    setChecking(true)
    setUpdateError('')
    try {
      const result = await checkAppUpdate()
      setUpdateInfo(result)
      if (!result) {
        setUpdateError(text.channelUnavailable)
        showToast(text.channelUnavailable, 'warning')
      } else if (result.update_available) {
        showToast(`${text.foundUpdate} ${result.latest_tag}`, 'success')
      } else {
        showToast(text.latestAlready, 'success')
      }
    } catch (error) {
      const message = String(error)
      setUpdateError(message)
      showToast(`${text.checkFailed}${message}`, 'error')
    } finally {
      setChecking(false)
    }
  }

  const handleOpenUpdate = async () => {
    const targetUrl = updateInfo?.selected_artifact?.url || updateInfo?.manifest_url
    if (!targetUrl) {
      showToast(text.noDownloadUrl, 'warning')
      return
    }
    await openUrl(targetUrl)
  }

  const handleShowUpdateDetails = async () => {
    if (!updateInfo?.update_available) return
    const accepted = await appUpdateDialog(updateInfo)
    if (accepted) await handleOpenUpdate()
  }

  const artifact = updateInfo?.selected_artifact

  return (
    <div className={cn('h-full w-full flex flex-col overflow-y-auto no-scrollbar', isMobile ? 'p-1 pb-3' : 'p-8')}>
      <div className={cn('max-w-3xl mx-auto w-full', isMobile ? 'space-y-4' : 'space-y-8')}>
        <div className={cn('flex flex-col items-center justify-center', isMobile ? 'space-y-2 pt-2' : 'space-y-4 pt-12')}>
          <motion.div
            initial={{ scale: 0.8, opacity: 0 }}
            animate={{ scale: 1, opacity: 1 }}
            transition={{ duration: 0.5 }}
            className={cn(
              'bg-primary text-primary-foreground rounded-2xl flex items-center justify-center shadow-lg shadow-primary/20',
              isMobile ? 'w-16 h-16' : 'w-24 h-24',
            )}
          >
            <Info className={cn(isMobile ? 'w-8 h-8' : 'w-12 h-12')} />
          </motion.div>
          <motion.h1
            initial={{ y: 20, opacity: 0 }}
            animate={{ y: 0, opacity: 1 }}
            transition={{ delay: 0.2 }}
            className={cn('font-bold tracking-tight', isMobile ? 'text-2xl' : 'text-4xl')}
          >
            {text.appName}
          </motion.h1>
          <motion.div
            initial={{ y: 20, opacity: 0 }}
            animate={{ y: 0, opacity: 1 }}
            transition={{ delay: 0.3 }}
            className="flex items-center space-x-2 text-muted-foreground text-center"
          >
            <span className={cn('px-2 py-1 bg-muted rounded-md font-medium', isMobile ? 'text-xs' : 'text-sm')}>
              {text.version} {version} ({text.beta})
            </span>
          </motion.div>
        </div>

        <motion.div
          initial={{ y: 20, opacity: 0 }}
          animate={{ y: 0, opacity: 1 }}
          transition={{ delay: 0.35 }}
          className={cn('glass-panel rounded-2xl border border-border/50', isMobile ? 'p-4' : 'p-6')}
        >
          <div className="flex items-center justify-between gap-3">
            <div>
              <div className="flex items-center gap-2">
                {updateInfo?.update_available ? (
                  <AlertCircle className="w-5 h-5 text-amber-500" />
                ) : (
                  <CheckCircle2 className="w-5 h-5 text-green-500" />
                )}
                <h2 className={cn('font-semibold', isMobile ? 'text-lg' : 'text-xl')}>{text.updateTitle}</h2>
              </div>
              <p className="text-sm text-muted-foreground mt-1">{text.updateDesc}</p>
            </div>
            <button
              onClick={handleCheckUpdate}
              disabled={checking}
              className="shrink-0 inline-flex items-center gap-2 px-3 py-2 rounded-lg bg-primary text-primary-foreground text-sm font-medium hover:bg-primary/90 disabled:opacity-60"
            >
              <RefreshCw className={cn('w-4 h-4', checking && 'animate-spin')} />
              {checking ? text.checking : text.check}
            </button>
          </div>

          {updateError && (
            <div className="mt-4 text-sm text-destructive bg-destructive/10 border border-destructive/20 rounded-lg p-3">
              {updateError}
            </div>
          )}

          {updateInfo && (
            <div className="mt-4 space-y-3 text-sm">
              <div className="grid grid-cols-2 gap-3 text-muted-foreground">
                <div>
                  <span className="block text-xs">{text.currentVersion}</span>
                  <span className="font-medium text-foreground">{updateInfo.current_version}</span>
                </div>
                <div>
                  <span className="block text-xs">{text.latestVersion}</span>
                  <span className="font-medium text-foreground">{updateInfo.latest_tag}</span>
                </div>
              </div>

              {updateInfo.update_available ? (
                <div className="rounded-lg border border-amber-500/25 bg-amber-500/10 p-3">
                  <p className="font-medium text-foreground">{updateInfo.summary || text.updateAvailable}</p>
                  {artifact && (
                    <div className="mt-2 space-y-1 text-muted-foreground">
                      <p>{text.matchedPackage}{artifact.filename}</p>
                      <p>{text.size}{formatBytes(artifact.size_bytes)}</p>
                      <p className="break-all">SHA256: {artifact.sha256.slice(0, 16)}...</p>
                      {artifact.install_hint && <p>{artifact.install_hint}</p>}
                    </div>
                  )}
                  <button
                    onClick={handleOpenUpdate}
                    className="mt-3 inline-flex items-center gap-2 px-3 py-2 rounded-lg bg-primary text-primary-foreground text-sm font-medium hover:bg-primary/90"
                  >
                    <Download className="w-4 h-4" />
                    {text.download}
                  </button>
                  <button
                    onClick={handleShowUpdateDetails}
                    className="ml-2 mt-3 inline-flex items-center gap-2 px-3 py-2 rounded-lg border border-border text-sm font-medium hover:bg-muted/60"
                  >
                    查看更新内容
                  </button>
                  {updateInfo.changelog?.length > 0 && (
                    <ul className="mt-3 space-y-1.5 text-muted-foreground">
                      {updateInfo.changelog.slice(0, 5).map((item, index) => (
                        <li key={`${item}-${index}`} className="flex gap-2">
                          <span className="mt-2 h-1.5 w-1.5 shrink-0 rounded-full bg-amber-500/70" />
                          <span>{item}</span>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              ) : (
                <div className="rounded-lg border border-green-500/25 bg-green-500/10 p-3 text-green-600">
                  {text.latestAlready}
                </div>
              )}
            </div>
          )}
        </motion.div>

        <motion.div
          initial={{ y: 20, opacity: 0 }}
          animate={{ y: 0, opacity: 1 }}
          transition={{ delay: 0.4 }}
          className={cn('grid md:grid-cols-2', isMobile ? 'gap-3 mt-5' : 'gap-6 mt-12')}
        >
          <div className={cn('glass-panel rounded-2xl border border-border/50 hover:border-primary/50 transition-colors', isMobile ? 'p-4' : 'p-6')}>
            <div className="flex items-center space-x-3 mb-4">
              <ShieldCheck className="w-5 h-5 text-primary" />
              <h2 className={cn('font-semibold', isMobile ? 'text-lg' : 'text-xl')}>{text.copyright}</h2>
            </div>
            <div className="space-y-2 text-muted-foreground">
              <p>Copyright (c) {new Date().getFullYear()}</p>
              <p className="font-medium text-foreground">{text.company}</p>
              <p>{text.reserved}</p>
            </div>
          </div>

          <div className={cn('glass-panel rounded-2xl border border-border/50 hover:border-primary/50 transition-colors', isMobile ? 'p-4' : 'p-6')}>
            <div className="flex items-center space-x-3 mb-4">
              <Code className="w-5 h-5 text-primary" />
              <h2 className={cn('font-semibold', isMobile ? 'text-lg' : 'text-xl')}>{text.developer}</h2>
            </div>
            <div className="space-y-3 text-muted-foreground">
              <div className="flex items-center justify-between">
                <span>{text.mainDeveloper}</span>
                <span className="font-medium text-foreground">mryunqi</span>
              </div>
              <div className="flex items-center space-x-2">
                <MessageCircle className="w-4 h-4" />
                <span>QQ:</span>
                <a href="tencent://message/?uin=434658198" className="text-primary hover:underline">
                  434658198
                </a>
              </div>
              <div className="flex items-center space-x-2">
                <Mail className="w-4 h-4" />
                <span>{text.email}</span>
                <a href="mailto:mryunqi@qq.com" className="text-primary hover:underline">
                  mryunqi@qq.com
                </a>
              </div>
            </div>
          </div>
        </motion.div>

        <motion.div
          initial={{ y: 20, opacity: 0 }}
          animate={{ y: 0, opacity: 1 }}
          transition={{ delay: 0.5 }}
          className={cn('text-center text-sm text-muted-foreground', isMobile ? 'mt-4' : 'mt-8')}
        >
          <p>{text.disclaimer1}</p>
          <p className="mt-2">{text.disclaimer2}</p>
        </motion.div>

        <motion.div
          initial={{ y: 20, opacity: 0 }}
          animate={{ y: 0, opacity: 1 }}
          transition={{ delay: 0.6 }}
          className={cn('flex justify-center', isMobile ? 'mt-5 pb-3' : 'mt-12')}
        >
          <div className={cn('flex flex-col items-center bg-muted/50 rounded-2xl border border-border/50 text-center', isMobile ? 'w-full p-4' : 'p-6')}>
            <div className="flex items-center space-x-2 mb-2 text-primary">
              <Clock className="w-5 h-5" />
              <h3 className={cn('font-semibold', isMobile ? 'text-base' : 'text-lg')}>{text.expires}</h3>
            </div>
            <div className={cn('font-mono font-bold text-foreground', isMobile ? 'text-lg' : 'text-2xl')}>
              {timeLeft}
            </div>
            <div className="text-xs text-muted-foreground mt-2">
              {text.expiresAt}
            </div>
          </div>
        </motion.div>
      </div>
    </div>
  )
}
