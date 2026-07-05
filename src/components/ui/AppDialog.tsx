import { useCallback, useEffect, useState } from 'react'
import { motion, AnimatePresence } from 'framer-motion'
import { AlertTriangle, CheckCircle2, Download, Info, ShieldAlert, X } from 'lucide-react'
import { cn } from '../../lib/utils'
import type { AppUpdateInfo } from '../../lib/api'

type DialogVariant = 'info' | 'success' | 'warning' | 'error' | 'update'

type DialogRequest = {
  id: number
  title: string
  message?: string
  details?: string[]
  variant?: DialogVariant
  confirmText?: string
  cancelText?: string
  showCancel?: boolean
  updateInfo?: AppUpdateInfo
  resolve: (accepted: boolean) => void
}

type DialogInput = Omit<DialogRequest, 'id' | 'resolve'>
type DialogListener = (request: DialogRequest) => void

let nextDialogId = 1
const listeners = new Set<DialogListener>()

function emitDialog(input: DialogInput): Promise<boolean> {
  return new Promise((resolve) => {
    const request: DialogRequest = {
      id: nextDialogId++,
      variant: 'info',
      confirmText: '确定',
      cancelText: '取消',
      showCancel: false,
      ...input,
      resolve,
    }
    listeners.forEach(listener => listener(request))
  })
}

export function appAlert(input: DialogInput): Promise<boolean> {
  return emitDialog({ showCancel: false, confirmText: '知道了', ...input })
}

export function appConfirm(input: DialogInput): Promise<boolean> {
  return emitDialog({ showCancel: true, confirmText: '确定', cancelText: '取消', ...input })
}

export function appUpdateDialog(updateInfo: AppUpdateInfo): Promise<boolean> {
  return emitDialog({
    title: `发现新版本 ${updateInfo.latest_tag}`,
    variant: 'update',
    showCancel: true,
    confirmText: updateInfo.selected_artifact ? '下载更新' : '打开更新页',
    cancelText: '暂不提醒',
    updateInfo,
  })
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

const variantStyles: Record<DialogVariant, { icon: typeof Info; iconClass: string; badge: string }> = {
  info: { icon: Info, iconClass: 'text-primary', badge: 'bg-primary/10 border-primary/20' },
  success: { icon: CheckCircle2, iconClass: 'text-green-500', badge: 'bg-green-500/10 border-green-500/20' },
  warning: { icon: AlertTriangle, iconClass: 'text-amber-500', badge: 'bg-amber-500/10 border-amber-500/20' },
  error: { icon: ShieldAlert, iconClass: 'text-red-500', badge: 'bg-red-500/10 border-red-500/20' },
  update: { icon: Download, iconClass: 'text-primary', badge: 'bg-primary/10 border-primary/20' },
}

function DialogBody({ dialog }: { dialog: DialogRequest }) {
  const update = dialog.updateInfo
  const artifact = update?.selected_artifact
  if (update) {
    return (
      <div className="space-y-4">
        <div className="grid grid-cols-2 gap-3 rounded-xl border border-border/50 bg-muted/20 p-3 text-sm">
          <div>
            <div className="text-xs text-muted-foreground">当前版本</div>
            <div className="font-semibold text-foreground">{update.current_version}</div>
          </div>
          <div>
            <div className="text-xs text-muted-foreground">最新版本</div>
            <div className="font-semibold text-foreground">{update.latest_tag}</div>
          </div>
        </div>
        <div className="rounded-xl border border-primary/15 bg-primary/5 p-3">
          <div className="text-sm font-semibold text-foreground">更新内容</div>
          {update.changelog?.length ? (
            <ul className="mt-2 space-y-1.5 text-sm leading-relaxed text-muted-foreground">
              {update.changelog.slice(0, 8).map((item, index) => (
                <li key={`${item}-${index}`} className="flex gap-2">
                  <span className="mt-2 h-1.5 w-1.5 shrink-0 rounded-full bg-primary/70" />
                  <span>{item}</span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="mt-2 text-sm text-muted-foreground">{update.summary || '本次版本包含稳定性与体验优化。'}</p>
          )}
        </div>
        {artifact ? (
          <div className="rounded-xl border border-border/50 bg-background/70 p-3 text-sm text-muted-foreground">
            <div className="font-medium text-foreground">已为当前系统匹配</div>
            <div className="mt-2 break-all">{artifact.filename}</div>
            <div className="mt-1">大小：{formatBytes(artifact.size_bytes)}</div>
            <div className="mt-1 break-all">SHA256：{artifact.sha256.slice(0, 24)}...</div>
            {artifact.install_hint && <div className="mt-1">{artifact.install_hint}</div>}
          </div>
        ) : (
          <div className="rounded-xl border border-amber-500/25 bg-amber-500/10 p-3 text-sm text-amber-500">
            当前系统暂未匹配到可直接下载的安装包，将打开更新清单页面。
          </div>
        )}
      </div>
    )
  }

  return (
    <div className="space-y-3">
      {dialog.message && <p className="whitespace-pre-wrap text-sm leading-relaxed text-muted-foreground">{dialog.message}</p>}
      {dialog.details?.length ? (
        <ul className="space-y-1.5 text-sm text-muted-foreground">
          {dialog.details.map((item, index) => (
            <li key={`${item}-${index}`} className="flex gap-2">
              <span className="mt-2 h-1.5 w-1.5 shrink-0 rounded-full bg-primary/70" />
              <span>{item}</span>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  )
}

export function AppDialogHost() {
  const [queue, setQueue] = useState<DialogRequest[]>([])
  const dialog = queue[0]

  useEffect(() => {
    const listener: DialogListener = request => setQueue(prev => [...prev, request])
    listeners.add(listener)
    return () => {
      listeners.delete(listener)
    }
  }, [])

  const closeDialog = useCallback((accepted: boolean) => {
    if (!dialog) return
    dialog.resolve(accepted)
    setQueue(prev => prev.slice(1))
  }, [dialog])

  useEffect(() => {
    if (!dialog) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') closeDialog(false)
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [dialog, closeDialog])

  const styles = variantStyles[dialog?.variant || 'info']
  const Icon = styles.icon

  return (
    <AnimatePresence>
      {dialog && (
        <motion.div
          className="fixed inset-0 z-[100] flex items-center justify-center p-4"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
        >
          <button
            className="absolute inset-0 bg-background/75 backdrop-blur-md"
            aria-label="关闭弹窗"
            onClick={() => closeDialog(false)}
          />
          <motion.div
            role="dialog"
            aria-modal="true"
            className="relative w-full max-w-lg overflow-hidden rounded-2xl border border-border/60 bg-card shadow-2xl"
            initial={{ opacity: 0, y: 18, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 18, scale: 0.96 }}
            transition={{ type: 'spring', stiffness: 360, damping: 30 }}
          >
            <div className="flex items-start gap-3 border-b border-border/50 bg-muted/20 p-5">
              <div className={cn('flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border', styles.badge)}>
                <Icon className={cn('h-5 w-5', styles.iconClass)} />
              </div>
              <div className="min-w-0 flex-1">
                <h3 className="text-lg font-bold text-foreground">{dialog.title}</h3>
                {dialog.variant === 'update' && dialog.updateInfo?.released_at && (
                  <p className="mt-1 text-xs text-muted-foreground">发布时间：{dialog.updateInfo.released_at.replace('T', ' ').replace('Z', ' UTC')}</p>
                )}
              </div>
              <button
                onClick={() => closeDialog(false)}
                className="rounded-lg p-1.5 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                aria-label="关闭"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <div className="max-h-[62vh] overflow-y-auto p-5 custom-scrollbar">
              <DialogBody dialog={dialog} />
            </div>
            <div className="flex flex-col-reverse gap-2 border-t border-border/50 bg-muted/10 p-4 sm:flex-row sm:justify-end">
              {dialog.showCancel && (
                <button
                  onClick={() => closeDialog(false)}
                  className="rounded-xl border border-border px-4 py-2 text-sm font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                >
                  {dialog.cancelText || '取消'}
                </button>
              )}
              <button
                onClick={() => closeDialog(true)}
                className="rounded-xl bg-primary px-4 py-2 text-sm font-bold text-primary-foreground shadow-md shadow-primary/20 transition-colors hover:bg-primary/90"
              >
                {dialog.confirmText || '确定'}
              </button>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  )
}
