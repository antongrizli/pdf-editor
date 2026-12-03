import type { FormInfo } from '../api/types'

interface Props {
  info: FormInfo | undefined
  filling: boolean
  onFill(): void
}

/** "This form has N fields" with a Fill form button, and the XFA note; nothing for a document without a form. */
export default function FormBanner({ info, filling, onFill }: Props) {
  if (!info || info.fields === 0) return null
  if (filling && !info.xfa) return null
  return (
    <div className="banner form-banner" role="status">
      {!filling && (
        <>
          <span>This form has {info.fields} {info.fields === 1 ? 'field' : 'fields'}.</span>
          <button type="button" onClick={onFill}>Fill form</button>
        </>
      )}
      {info.xfa && <span>Values are not recalculated in forms that use XFA.</span>}
    </div>
  )
}
