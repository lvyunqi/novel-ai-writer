import { useLayoutEffect, useSyncExternalStore, type RefObject } from 'react';

function mediaHook(query: string) {
    function observe(callback: () => void) {
        const match = window.matchMedia(query);
        match.addEventListener('change', callback);
        return () => match.removeEventListener('change', callback);
    }
    return function useMediaMatch() {
        return useSyncExternalStore(observe, () => window.matchMedia(query).matches, () => false);
    };
}

export const useCompactLayout = mediaHook('(max-width: 1099px)');
// The desktop navigation, directory and assistant together occupy about 980px.
export const useSingleWritingPanel = mediaHook('(max-width: 1399px)');

// Some WebViews resize the layout viewport, others only the visual viewport.
// Use the visible rectangle once. Ignore pinch zoom so native panning still works.
export function useVisibleViewport(shell: RefObject<HTMLElement | null>, enabled: boolean) {
    useLayoutEffect(() => {
        const node = shell.current;
        if (!enabled || !node) return;
        const view = window.visualViewport;
        let frame = 0;
        let width = window.innerWidth;
        let baseline = window.innerHeight;
        const measure = () => {
            frame = 0;
            if (view && Math.abs(view.scale - 1) > 0.02) return;
            const height = Math.min(window.innerHeight, view?.height || window.innerHeight);
            const editing = document.activeElement?.matches('input, textarea, [contenteditable="true"]');
            if (!editing || width !== window.innerWidth) baseline = window.innerHeight;
            width = window.innerWidth;
            node.style.setProperty('--visible-height', height + 'px');
            node.style.setProperty('--visible-top', (view?.offsetTop || 0) + 'px');
            node.toggleAttribute('data-keyboard', Boolean(editing && Math.max(baseline, window.innerHeight) - height > 90));
        };
        const schedule = () => { if (!frame) frame = requestAnimationFrame(measure); };
        measure();
        window.addEventListener('resize', schedule);
        view?.addEventListener('resize', schedule);
        view?.addEventListener('scroll', schedule);
        document.addEventListener('focusin', schedule);
        document.addEventListener('focusout', schedule);
        return () => {
            cancelAnimationFrame(frame);
            window.removeEventListener('resize', schedule);
            view?.removeEventListener('resize', schedule);
            view?.removeEventListener('scroll', schedule);
            document.removeEventListener('focusin', schedule);
            document.removeEventListener('focusout', schedule);
            node.style.removeProperty('--visible-height');
            node.style.removeProperty('--visible-top');
            node.removeAttribute('data-keyboard');
        };
    }, [shell, enabled]);
}

export function getRuntimeUserAgent(): string {
    if (typeof navigator === 'undefined') return '';
    return navigator.userAgent || '';
}

export function isAndroidPlatform(userAgent = getRuntimeUserAgent()): boolean {
    return /Android/i.test(userAgent);
}

export function isIOSPlatform(userAgent = getRuntimeUserAgent()): boolean {
    return /iPhone|iPad|iPod/i.test(userAgent);
}

export function isMobilePlatform(userAgent = getRuntimeUserAgent()): boolean {
    return isAndroidPlatform(userAgent) || isIOSPlatform(userAgent);
}
