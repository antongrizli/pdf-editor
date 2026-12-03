/** Full-window hint while files are dragged over it. It takes no pointer events (see `.drop-overlay`),
 * so `document.elementFromPoint` sees the thumbnail strip underneath. */
export default function DropOverlay({ label }: { label: string }) {
  return (
    <div className="drop-overlay" role="status" aria-live="polite">
      {label}
    </div>
  )
}
