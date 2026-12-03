//! Regroups the table cells that `group_blocks` split off into rows and columns.

use std::collections::HashSet;

use super::group::{Block, Rules};
use super::model::{TextBlock, TextTable, TextTableCell};
use crate::RectPt;

/// Cell origins within this many points are one column; baselines likewise are one row.
const COLUMN_TOLERANCE_PT: f32 = 3.0;
const ROW_TOLERANCE_PT: f32 = 3.0;
/// Space kept between a cell's room and the next column's text.
const COLUMN_GUTTER_PT: f32 = 4.0;

struct Cell {
    block: u32,
    rect: RectPt,
    baseline: f32,
    /// The cell the grid lines draw around the block, when they draw one.
    slot: Option<RectPt>,
}

/// Distinct sorted positions, merging values closer than `tolerance`.
fn clusters(mut values: Vec<f32>, tolerance: f32) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    let mut out: Vec<f32> = Vec::new();
    for value in values {
        if out.last().is_none_or(|last| value - last > tolerance) {
            out.push(value);
        }
    }
    out
}

fn index_of(positions: &[f32], value: f32, tolerance: f32) -> u32 {
    positions
        .iter()
        .rposition(|position| *position <= value + tolerance)
        .unwrap_or(0) as u32
}

pub(super) fn build_tables(
    page: u32,
    revision: u64,
    groups: &[Block],
    blocks: &[TextBlock],
    rules: &Rules,
    page_width: f32,
) -> Vec<TextTable> {
    let mut numbers: Vec<usize> = groups.iter().filter_map(|group| group.table).collect();
    numbers.sort_unstable();
    numbers.dedup();
    let mut tables = Vec::new();
    for number in numbers {
        let cells: Vec<Cell> = groups
            .iter()
            .zip(blocks)
            .filter(|(group, _)| group.table == Some(number))
            .map(|(group, block)| Cell {
                block: block.id,
                rect: block.rect,
                baseline: group.baseline(),
                slot: group.cell,
            })
            .collect();
        // Cells with grid lines are placed by the edges of their drawn cell; the others by their
        // text's left edge and baseline.
        let col_key = |cell: &Cell| cell.slot.map_or(cell.rect.x, |slot| slot.x);
        let row_key = |cell: &Cell| cell.slot.map_or(cell.baseline, |slot| slot.y);
        let columns = clusters(cells.iter().map(col_key).collect(), COLUMN_TOLERANCE_PT);
        let rows = clusters(cells.iter().map(row_key).collect(), ROW_TOLERANCE_PT);
        if columns.len() < 2 || rows.len() < 2 {
            continue;
        }
        let mut placed: Vec<TextTableCell> = cells
            .iter()
            .map(|cell| {
                let col = index_of(&columns, col_key(cell), COLUMN_TOLERANCE_PT);
                if let Some(slot) = cell.slot {
                    return TextTableCell {
                        row: index_of(&rows, row_key(cell), ROW_TOLERANCE_PT),
                        col,
                        block: cell.block,
                        rect: slot,
                    };
                }
                let right = columns
                    .get(col as usize + 1)
                    .map_or(cell.rect.x + cell.rect.w, |next| {
                        (next - COLUMN_GUTTER_PT).max(cell.rect.x + cell.rect.w)
                    });
                TextTableCell {
                    row: index_of(&rows, cell.baseline, ROW_TOLERANCE_PT),
                    col,
                    block: cell.block,
                    rect: RectPt {
                        w: (right - cell.rect.x).max(cell.rect.w),
                        ..cell.rect
                    },
                }
            })
            .collect();
        placed.sort_by_key(|cell| (cell.row, cell.col));
        let left = placed
            .iter()
            .map(|c| c.rect.x)
            .fold(f32::INFINITY, f32::min);
        let top = placed
            .iter()
            .map(|c| c.rect.y)
            .fold(f32::INFINITY, f32::min);
        let right = placed
            .iter()
            .map(|c| c.rect.x + c.rect.w)
            .fold(f32::NEG_INFINITY, f32::max);
        let bottom = placed
            .iter()
            .map(|c| c.rect.y + c.rect.h)
            .fold(f32::NEG_INFINITY, f32::max);
        let rect = RectPt {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        };
        let empty_cell_rects = if cells.iter().all(|cell| cell.slot.is_some()) {
            empty_ruled_slots(rules, page_width, &placed, &rows, &columns, rect)
        } else {
            Vec::new()
        };
        tables.push(TextTable {
            id: tables.len() as u32,
            page,
            revision,
            rect,
            rows: rows.len() as u32,
            cols: columns.len() as u32,
            cells: placed,
            empty_cell_rects,
        });
    }
    tables
}

fn empty_ruled_slots(
    rules: &Rules,
    page_width: f32,
    occupied: &[TextTableCell],
    rows: &[f32],
    columns: &[f32],
    bounds: RectPt,
) -> Vec<RectPt> {
    let occupied: HashSet<_> = occupied.iter().map(|cell| (cell.row, cell.col)).collect();
    let mut empty = Vec::new();
    for (row, &top) in rows.iter().enumerate() {
        let bottom = rows.get(row + 1).copied().unwrap_or(bounds.y + bounds.h);
        for (column, &left) in columns.iter().enumerate() {
            if occupied.contains(&(row as u32, column as u32)) {
                continue;
            }
            let right = columns
                .get(column + 1)
                .copied()
                .unwrap_or(bounds.x + bounds.w);
            let center = RectPt {
                x: (left + right) / 2.0,
                y: (top + bottom) / 2.0,
                w: 0.0,
                h: 0.0,
            };
            if let Some(slot) = rules.enclosing_cell(center, page_width) {
                // A continuation of a merged cell has its origin at a different row or column.
                if index_of(rows, slot.y, ROW_TOLERANCE_PT) == row as u32
                    && index_of(columns, slot.x, COLUMN_TOLERANCE_PT) == column as u32
                {
                    empty.push(slot);
                }
            }
        }
    }
    empty
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::group::Rule;

    #[test]
    fn finds_a_drawn_empty_slot_without_splitting_a_merged_cell() {
        let occupied = [(0, 0), (1, 0), (1, 1)].map(|(row, col)| TextTableCell {
            row,
            col,
            block: 0,
            rect: RectPt {
                x: col as f32 * 40.0,
                y: row as f32 * 20.0,
                w: 40.0,
                h: 20.0,
            },
        });
        let bounds = RectPt {
            x: 0.0,
            y: 0.0,
            w: 80.0,
            h: 40.0,
        };
        for (separator_start, expected) in [(0.0, 1), (20.0, 0)] {
            let rules = Rules::new(
                [0.0, 20.0, 40.0]
                    .map(|at| Rule {
                        horizontal: true,
                        at,
                        from: 0.0,
                        to: 80.0,
                    })
                    .into_iter()
                    .chain([0.0, 40.0, 80.0].map(|at| Rule {
                        horizontal: false,
                        at,
                        from: if at == 40.0 { separator_start } else { 0.0 },
                        to: 40.0,
                    }))
                    .collect(),
            );
            let found =
                empty_ruled_slots(&rules, 200.0, &occupied, &[0.0, 20.0], &[0.0, 40.0], bounds);
            assert_eq!(found.len(), expected);
            if let Some(rect) = found.first() {
                assert_eq!(
                    *rect,
                    RectPt {
                        x: 40.0,
                        y: 0.0,
                        w: 40.0,
                        h: 20.0
                    }
                );
            }
        }
    }
}
