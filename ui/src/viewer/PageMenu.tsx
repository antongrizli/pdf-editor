import type { PageAction } from '../document/pageActions'
import MenuPopup from './MenuPopup'

interface Props {
  x: number
  y: number
  onAction(a: PageAction): void
  onClose(): void
}

const ITEMS: [PageAction, string][] = [
  ['rotateLeft', 'Rotate Left'],
  ['rotateRight', 'Rotate Right'],
  ['insertBlankBefore', 'Insert Blank Page Before'],
  ['insertBlankAfter', 'Insert Blank Page After'],
  ['insertFromFile', 'Insert Pages from File…'],
  ['extract', 'Extract Pages…'],
  ['delete', 'Delete Pages'],
]

const MENU_ITEMS = ITEMS.map(([id, label]) => ({ id, label }))

export default function PageMenu({ onAction, ...props }: Props) {
  return <MenuPopup {...props} label="Page actions" items={MENU_ITEMS} onSelect={(id) => onAction(id as PageAction)} />
}
