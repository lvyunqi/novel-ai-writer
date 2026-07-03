import { motion } from 'framer-motion'
import { Info, Mail, MessageCircle, Code, ShieldCheck, Clock } from 'lucide-react'
import { useState, useEffect } from 'react'
import { isMobilePlatform } from '../lib/platform'
import { cn } from '../lib/utils'

export function About() {
  const isMobile = isMobilePlatform()
  const [timeLeft, setTimeLeft] = useState<string>('')

  useEffect(() => {
    const expirationDate = new Date('2026-10-31T23:00:00Z').getTime();

    const calculateTimeLeft = () => {
      const now = new Date().getTime();
      const difference = expirationDate - now;

      if (difference <= 0) {
        setTimeLeft('已过期');
        return;
      }

      const days = Math.floor(difference / (1000 * 60 * 60 * 24));
      const hours = Math.floor((difference % (1000 * 60 * 60 * 24)) / (1000 * 60 * 60));
      const minutes = Math.floor((difference % (1000 * 60 * 60)) / (1000 * 60));
      const seconds = Math.floor((difference % (1000 * 60)) / 1000);

      setTimeLeft(`${days}天 ${hours}小时 ${minutes}分钟 ${seconds}秒`);
    };

    calculateTimeLeft();
    const timer = setInterval(calculateTimeLeft, 1000);

    return () => clearInterval(timer);
  }, []);
  return (
    <div className={cn("h-full w-full flex flex-col overflow-y-auto no-scrollbar", isMobile ? "p-1 pb-3" : "p-8")}>
      <div className={cn("max-w-3xl mx-auto w-full", isMobile ? "space-y-4" : "space-y-8")}>
        {/* Header */}
        <div className={cn("flex flex-col items-center justify-center", isMobile ? "space-y-2 pt-2" : "space-y-4 pt-12")}>
          <motion.div
            initial={{ scale: 0.8, opacity: 0 }}
            animate={{ scale: 1, opacity: 1 }}
            transition={{ duration: 0.5 }}
            className={cn(
              "bg-primary text-primary-foreground rounded-2xl flex items-center justify-center shadow-lg shadow-primary/20",
              isMobile ? "w-16 h-16" : "w-24 h-24"
            )}
          >
            <Info className={cn(isMobile ? "w-8 h-8" : "w-12 h-12")} />
          </motion.div>
          <motion.h1
            initial={{ y: 20, opacity: 0 }}
            animate={{ y: 0, opacity: 1 }}
            transition={{ delay: 0.2 }}
            className={cn("font-bold tracking-tight", isMobile ? "text-2xl" : "text-4xl")}
          >
            ACME 织梦
          </motion.h1>
          <motion.div
            initial={{ y: 20, opacity: 0 }}
            animate={{ y: 0, opacity: 1 }}
            transition={{ delay: 0.3 }}
            className="flex items-center space-x-2 text-muted-foreground text-center"
          >
            <span className={cn("px-2 py-1 bg-muted rounded-md font-medium", isMobile ? "text-xs" : "text-sm")}>
              版本 0.1.0 (测试版)
            </span>
          </motion.div>
        </div>

        {/* Info Cards */}
        <motion.div
          initial={{ y: 20, opacity: 0 }}
          animate={{ y: 0, opacity: 1 }}
          transition={{ delay: 0.4 }}
          className={cn("grid md:grid-cols-2", isMobile ? "gap-3 mt-5" : "gap-6 mt-12")}
        >
          {/* Company Card */}
          <div className={cn("glass-panel rounded-2xl border border-border/50 hover:border-primary/50 transition-colors", isMobile ? "p-4" : "p-6")}>
            <div className="flex items-center space-x-3 mb-4">
              <ShieldCheck className="w-5 h-5 text-primary" />
              <h2 className={cn("font-semibold", isMobile ? "text-lg" : "text-xl")}>版权信息</h2>
            </div>
            <div className="space-y-2 text-muted-foreground">
              <p>版权所有 © {new Date().getFullYear()}</p>
              <p className="font-medium text-foreground">云上极致(深圳)互联网有限公司</p>
              <p>保留所有权利。</p>
            </div>
          </div>

          {/* Developer Card */}
          <div className={cn("glass-panel rounded-2xl border border-border/50 hover:border-primary/50 transition-colors", isMobile ? "p-4" : "p-6")}>
            <div className="flex items-center space-x-3 mb-4">
              <Code className="w-5 h-5 text-primary" />
              <h2 className={cn("font-semibold", isMobile ? "text-lg" : "text-xl")}>开发者信息</h2>
            </div>
            <div className="space-y-3 text-muted-foreground">
              <div className="flex items-center justify-between">
                <span>主要开发者:</span>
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
                <span>邮箱:</span>
                <a href="mailto:mryunqi@qq.com" className="text-primary hover:underline">
                  mryunqi@qq.com
                </a>
              </div>
            </div>
          </div>
        </motion.div>

        {/* Disclaimer */}
        <motion.div
          initial={{ y: 20, opacity: 0 }}
          animate={{ y: 0, opacity: 1 }}
          transition={{ delay: 0.5 }}
          className={cn("text-center text-sm text-muted-foreground", isMobile ? "mt-4" : "mt-8")}
        >
          <p>当前为 Beta 测试版本，功能可能还不稳定，感谢您的使用和支持！</p>
          <p className="mt-2">使用遇到问题，请通过上方联系方式反馈。</p>
        </motion.div>

        {/* Expiration Timer */}
        <motion.div
          initial={{ y: 20, opacity: 0 }}
          animate={{ y: 0, opacity: 1 }}
          transition={{ delay: 0.6 }}
          className={cn("flex justify-center", isMobile ? "mt-5 pb-3" : "mt-12")}
        >
          <div className={cn("flex flex-col items-center bg-muted/50 rounded-2xl border border-border/50 text-center", isMobile ? "w-full p-4" : "p-6")}>
            <div className="flex items-center space-x-2 mb-2 text-primary">
              <Clock className="w-5 h-5" />
              <h3 className={cn("font-semibold", isMobile ? "text-base" : "text-lg")}>测试版授权倒计时</h3>
            </div>
            <div className={cn("font-mono font-bold text-foreground", isMobile ? "text-lg" : "text-2xl")}>
              {timeLeft}
            </div>
            <div className="text-xs text-muted-foreground mt-2">
              到期时间: 2026年10月31日 23:00:00 (UTC)
            </div>
          </div>
        </motion.div>
      </div>
    </div>
  )
}
