import type { Rgb } from './markupTools'

interface Props {
  width?: number
  closed: boolean
  fill?: Rgb
  disabled: boolean
  onWidth?(width: number): void
  onFill(fill: Rgb | undefined): void
}

export default function ShapeStyle({ width, closed, fill, disabled, onWidth, onFill }: Props) {
  return (
    <>
      {width !== undefined && onWidth && (
        <div role="group" aria-label="Stroke width" className="shape-style">
          <button type="button" disabled={disabled || width <= 0.5} aria-label="Thinner stroke" onClick={() => onWidth(Math.max(0.5, width - 1))}>−</button>
          <span>{width} pt</span>
          <button type="button" disabled={disabled || width >= 20} aria-label="Thicker stroke" onClick={() => onWidth(Math.min(20, width + 1))}>+</button>
        </div>
      )}
      {closed && (
        <div role="group" aria-label="Shape fill" className="shape-style">
          <button type="button" aria-pressed={fill !== undefined} disabled={disabled} onClick={() => onFill(fill ? undefined : [120, 200, 255])}>Fill</button>
          {fill && <input type="color" aria-label="Fill colour" disabled={disabled}
            value={`#${fill.map((value) => value.toString(16).padStart(2, '0')).join('')}`}
            onChange={(event) => {
              const hex = event.target.value
              onFill([1, 3, 5].map((start) => parseInt(hex.slice(start, start + 2), 16)) as Rgb)
            }} />}
        </div>
      )}
    </>
  )
}
