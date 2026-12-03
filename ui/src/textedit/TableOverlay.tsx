import type { RectPt, TextTable } from '../api/types'

const style = ({ x, y, w, h }: RectPt, scale: number) => ({
  left: x * scale, top: y * scale, width: w * scale, height: h * scale,
})

/** Faint guides over detected tables: the table's outline and the room each cell has. */
export default function TableOverlay({ tables, scale, activeBlock }: {
  tables: TextTable[]
  scale: number
  /** The block being edited, when it is a table cell. */
  activeBlock?: number
}) {
  if (tables.length === 0) return null
  return (
    <div className="table-overlay" aria-hidden="true">
      {tables.map((table) => (
        <div key={table.id}>
          <div className="table-outline" style={style(table.rect, scale)} />
          {table.cells.map((cell) => (
            <div
              key={`${cell.row}:${cell.col}`}
              className={'table-cell-guide' + (cell.block === activeBlock ? ' table-cell-active' : '')}
              style={style(cell.rect, scale)}
            />
          ))}
          {table.emptyCellRects?.map((rect) => (
            <div key={`empty:${rect.x}:${rect.y}`} className="table-cell-guide" style={style(rect, scale)} />
          ))}
        </div>
      ))}
    </div>
  )
}
