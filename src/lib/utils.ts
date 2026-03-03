import { type ClassValue, clsx } from "clsx"
import { twMerge } from "tailwind-merge"

/**
 * 合并 Tailwind 类名的工具函数
 * 这个函数将 clsx 和 tailwind-merge 结合起来，
 * 解决在组件中动态添加类名时的样式冲突问题。
 */
export function cn(...inputs: ClassValue[]) {
    return twMerge(clsx(inputs))
}
