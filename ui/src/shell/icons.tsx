import { createElement } from 'react'

type IconNode = [tag: 'path' | 'circle' | 'line' | 'rect' | 'polyline' | 'polygon', attributes: Record<string, string>]

// Glyphs from Lucide. See LUCIDE-LICENSE.txt.
const NODES = {
  'plus': [['path', {d: 'M5 12h14M12 5v14'}]],
  'signature': [['path', {d: 'M3 18c4-2 7-11 5-12-3-2-5 12-1 12 2 0 4-5 5-5 1 0 0 5 2 5s3-3 4-3c1 0 1 3 3 3'}]],
  'scan-search': [
    ['path', {d: 'M4 8V4h4m8 0h4v4m0 8v4h-4m-8 0H4v-4'}],
    ['circle', {cx: '11', cy: '11', r: '3'}],
    ['line', {x1: '13', y1: '13', x2: '16', y2: '16'}],
  ],
  'shape-line': [['line', {x1: '4', y1: '20', x2: '20', y2: '4'}]],
  'shape-arrow': [['line', {x1: '4', y1: '20', x2: '20', y2: '4'}], ['polyline', {points: '10 4 20 4 20 14'}]],
  'shape-rectangle': [['rect', {x: '3', y: '5', width: '18', height: '14', rx: '1'}]],
  'shape-ellipse': [['path', {d: 'M21 12c0 4-4 7-9 7s-9-3-9-7 4-7 9-7 9 3 9 7Z'}]],

  'image': [
    ['rect', {width: '18', height: '18', x: '3', y: '3', rx: '2', ry: '2'}],
    ['circle', {cx: '9', cy: '9', r: '2'}],
    ['path', {d: 'm21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21'}],
  ],
  'sticky-note': [
    ['path', {d: 'M16 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V8Z'}],
    ['path', {d: 'M15 3v4a2 2 0 0 0 2 2h4'}],
  ],
  'text-cursor-input': [
    ['path', {d: 'M5 4h1a3 3 0 0 1 3 3 3 3 0 0 1 3-3h1'}],
    ['path', {d: 'M13 20h-1a3 3 0 0 1-3-3 3 3 0 0 1-3 3H5'}],
    ['path', {d: 'M5 16H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2h1'}],
    ['path', {d: 'M13 8h7a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2h-7'}],
    ['path', {d: 'M9 7v10'}],
  ],
  'pencil': [
    ['path', {d: 'M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z'}],
    ['path', {d: 'm15 5 4 4'}],
  ],
  'highlighter': [
    ['path', {d: 'm9 11-6 6v3h9l3-3'}],
    ['path', {d: 'm22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4'}],
  ],
  'underline': [
    ['path', {d: 'M6 4v6a6 6 0 0 0 12 0V4'}],
    ['line', {x1: '4', x2: '20', y1: '20', y2: '20'}],
  ],
  'strikethrough': [
    ['path', {d: 'M16 4H9a3 3 0 0 0-2.83 4'}],
    ['path', {d: 'M14 12a4 4 0 0 1 0 8H6'}],
    ['line', {x1: '4', x2: '20', y1: '12', y2: '12'}],
  ],
  'mouse-pointer-2': [
    ['path', {d: 'M4.037 4.688a.495.495 0 0 1 .651-.651l16 6.5a.5.5 0 0 1-.063.947l-6.124 1.58a2 2 0 0 0-1.438 1.435l-1.579 6.126a.5.5 0 0 1-.947.063z'}],
  ],
  'type': [
    ['path', {d: 'M4 7V4h16v3'}],
    ['path', {d: 'M9 20h6M12 4v16'}],
  ],
  'file': [
    ['path', {d: 'M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z'}],
    ['path', {d: 'M14 2v6h6'}],
  ],
  'file-x': [
    ['path', {d: 'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8l6 6v12a2 2 0 0 1-2 2Z'}],
    ['path', {d: 'M14 2v6h6M10 12l4 4m0-4-4 4'}],
  ],
  'folder-open': [
    ['path', {d: 'm6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2'}],
  ],
  'save': [
    ['path', {d: 'M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z'}],
    ['path', {d: 'M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7'}],
    ['path', {d: 'M7 3v4a1 1 0 0 0 1 1h7'}],
  ],
  'file-down': [
    ['path', {d: 'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z'}],
    ['path', {d: 'M14 2v5a1 1 0 0 0 1 1h5'}],
    ['path', {d: 'M12 18v-6'}],
    ['path', {d: 'm9 15 3 3 3-3'}],
  ],
  'undo-2': [
    ['path', {d: 'M9 14 4 9l5-5'}],
    ['path', {d: 'M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11'}],
  ],
  'redo-2': [
    ['path', {d: 'm15 14 5-5-5-5'}],
    ['path', {d: 'M20 9H9.5A5.5 5.5 0 0 0 4 14.5A5.5 5.5 0 0 0 9.5 20H13'}],
  ],
  'zoom-in': [
    ['circle', {cx: '11', cy: '11', r: '8'}],
    ['line', {x1: '21', x2: '16.65', y1: '21', y2: '16.65'}],
    ['line', {x1: '11', x2: '11', y1: '8', y2: '14'}],
    ['line', {x1: '8', x2: '14', y1: '11', y2: '11'}],
  ],
  'zoom-out': [
    ['circle', {cx: '11', cy: '11', r: '8'}],
    ['line', {x1: '21', x2: '16.65', y1: '21', y2: '16.65'}],
    ['line', {x1: '8', x2: '14', y1: '11', y2: '11'}],
  ],
  'move-horizontal': [
    ['path', {d: 'm18 8 4 4-4 4'}],
    ['path', {d: 'M2 12h20'}],
    ['path', {d: 'm6 8-4 4 4 4'}],
  ],
  'chevron-up': [
    ['path', {d: 'm18 15-6-6-6 6'}],
  ],
  'chevron-down': [
    ['path', {d: 'm6 9 6 6 6-6'}],
  ],
  'rotate-ccw': [
    ['path', {d: 'M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8'}],
    ['path', {d: 'M3 3v5h5'}],
  ],
  'rotate-cw': [
    ['path', {d: 'M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8'}],
    ['path', {d: 'M21 3v5h-5'}],
  ],
  'trash-2': [
    ['path', {d: 'M10 11v6'}],
    ['path', {d: 'M14 11v6'}],
    ['path', {d: 'M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6'}],
    ['path', {d: 'M3 6h18'}],
    ['path', {d: 'M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2'}],
  ],
  'file-plus': [
    ['path', {d: 'M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z'}],
    ['path', {d: 'M14 2v5a1 1 0 0 0 1 1h5'}],
    ['path', {d: 'M9 15h6'}],
    ['path', {d: 'M12 18v-6'}],
  ],
  'file-input': [
    ['path', {d: 'M4 11V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.706.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-1'}],
    ['path', {d: 'M14 2v5a1 1 0 0 0 1 1h5'}],
    ['path', {d: 'M2 15h10'}],
    ['path', {d: 'm9 18 3-3-3-3'}],
  ],
  'file-output': [
    ['path', {d: 'M4.226 20.925A2 2 0 0 0 6 22h12a2 2 0 0 0 2-2V8a2.4 2.4 0 0 0-.706-1.706l-3.588-3.588A2.4 2.4 0 0 0 14 2H6a2 2 0 0 0-2 2v3.127'}],
    ['path', {d: 'M14 2v5a1 1 0 0 0 1 1h5'}],
    ['path', {d: 'm5 11-3 3'}],
    ['path', {d: 'm5 17-3-3h10'}],
  ],
  'ellipsis': [
    ['circle', {cx: '12', cy: '12', r: '1'}],
    ['circle', {cx: '19', cy: '12', r: '1'}],
    ['circle', {cx: '5', cy: '12', r: '1'}],
  ],
  'x': [
    ['path', {d: 'm18 6-12 12M6 6l12 12'}],
  ],
  'printer': [
    ['path', {d: 'M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2'}],
    ['path', {d: 'M6 9V3a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v6'}],
    ['rect', {x: '6', y: '14', width: '12', height: '8', rx: '1'}],
  ],
  'check': [
    ['path', {d: 'M20 6 9 17l-5-5'}],
  ],
  'panel-left': [
    ['rect', {width: '18', height: '18', x: '3', y: '3', rx: '2'}],
    ['path', {d: 'M9 3v18'}],
  ],
  'panel-right': [
    ['rect', {width: '18', height: '18', x: '3', y: '3', rx: '2'}],
    ['path', {d: 'M15 3v18'}],
  ],
} satisfies Record<string, IconNode[]>

export type IconName = keyof typeof NODES
export const ICON_NAMES: readonly IconName[] = Object.keys(NODES) as IconName[]

export default function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      {NODES[name].map(([tag, attrs], i) => createElement(tag, { key: i, ...attrs }))}
    </svg>
  )
}
