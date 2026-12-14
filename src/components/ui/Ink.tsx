import { useEffect, useId, useState } from 'react'
import { motion, useMotionValue, useReducedMotion, useSpring } from 'framer-motion'

export function BookMark({ size = 32 }: { size?: number }) {
    return <svg aria-hidden="true" className="book-mark" viewBox="0 0 40 40" width={size} height={size} fill="currentColor">
        <path d="M1 12 Q12 12 19 23 V36 Q12 28 1 28Z" opacity=".65" />
        <path d="M6 4 Q16 8 19 20 V32 Q15 22 6 19Z" />
        <path d="M39 12 Q28 12 21 23 V36 Q28 28 39 28Z" />
        <path d="M28 1 Q29 8 35 9 Q29 10 28 17 Q27 10 21 9 Q27 8 28 1Z" />
    </svg>
}

// A fan of individually curved leaves. Only the two groups move with the pointer.
const leaves = Array.from({ length: 20 }, (_, i) => {
    const t = i / 19
    const x = 160 - t * 70
    return `M0 48 Q${72 - 36*t} ${-5 - 106*t} ${x} ${-21 - 95*t} L${x - 12 + 17*t} ${35 - 88*t} Q${64 - 22*t} ${30 - 82*t} 0 60Z`
})
const stars = [[-211,16,4],[-144,-63,10],[-37,-115,4],[18,-79,10],[74,-143,5],[168,-85,7],[216,-48,3],[193,38,6],[-96,86,3],[129,76,4]]

export function InkBook() {
    const id = useId().replace(/:/g, '')
    const reduced = useReducedMotion()
    const x = useMotionValue(0)
    const shift = useSpring(x, { stiffness: 90, damping: 18 })
    return (
        <svg className="ink-book" aria-hidden="true" viewBox="-260 -165 520 295"
            onPointerMove={e => {
                if (reduced || e.pointerType !== 'mouse') return
                const rect = e.currentTarget.getBoundingClientRect()
                x.set(((e.clientX - rect.left) / rect.width - .5) * 30)
            }}
            onPointerLeave={() => x.set(0)}>
            <defs>
                <linearGradient id={id+'page'} x1=".08" x2=".96" y1=".9" y2=".1">
                    <stop stopColor="var(--ink-deep)" />
                    <stop offset=".55" stopColor="var(--ink)" />
                    <stop offset="1" stopColor="var(--ink-pale)" />
                </linearGradient>
                <radialGradient id={id+'shadow'}>
                    <stop stopColor="var(--ink)" stopOpacity=".24"/>
                    <stop offset="1" stopColor="var(--ink)" stopOpacity="0"/>
                </radialGradient>
            </defs>
            <ellipse cx="0" cy="90" rx="153" ry="15" fill={`url(#${id}shadow)`} />
            <g fill="none" stroke="var(--ink)" strokeWidth=".8" opacity=".38">
                <ellipse rx="225" ry="61" transform="rotate(-14)" strokeDasharray="3 5" />
                <ellipse rx="197" ry="85" transform="rotate(21)" />
            </g>
            <motion.g style={{ x: shift }}>
                <g className="ink-flight">
                    <circle cy="-43" cx="-11" r="41" fill="#ffa065" />
                    {[-1,1].map(side => (
                        <g key={side} transform={`scale(${side} 1)`}>
                            {leaves.map((d,i) => (
                                <path key={i} d={d} className="ink-leaf"
                                    style={{animationDelay: i * 22 + 'ms'}}
                                    stroke="var(--ink-edge)" strokeWidth="1.2" strokeLinejoin="round"
                                    fill={`url(#${id}page)`} />
                            ))}
                        </g>
                    ))}
                </g>
                {stars.map(([a,b,r], i) => (
                    <g key={a} transform={`translate(${a} ${b}) scale(${r / 10})`}>
                        <path d="M0 -13 Q1 -1 10 0 Q1 1 0 13 Q-1 1 -10 0 Q-1 -1 0 -13"
                            fill={i % 3 === 1 ? '#ff904c' : 'var(--ink)'} className="ink-star"
                            style={{animationDelay: i * -0.4 + 's'}} />
                    </g>
                ))}
            </motion.g>
        </svg>
    )
}

export function TaskPulse() {
    return <span aria-hidden="true" className="task-pulse">
        {Array.from({ length: 16 }, (_, i) => <i key={i} style={{animationDelay: (i%4 + Math.floor(i/4)) * .1 + 's'}} />)}
    </span>
}

export function Elapsed() {
    const [seconds, setSeconds] = useState(0)
    useEffect(() => {
        const start = Date.now()
        const id = setInterval(() => setSeconds(Math.floor((Date.now() - start) / 1000)), 1000)
        return () => clearInterval(id)
    }, [])
    return <span className="elapsed">{seconds}s</span>
}
