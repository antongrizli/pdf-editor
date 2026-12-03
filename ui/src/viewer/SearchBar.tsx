import { forwardRef, useState } from 'react'
import Icon from '../shell/icons'

interface Props {
  onSearch(query: string): void
  hitCount: number
  active: number
  onStep(delta: 1 | -1): void
}

const SearchBar = forwardRef<HTMLInputElement, Props>(function SearchBar({ onSearch, hitCount, active, onStep }, ref) {
  const [query, setQuery] = useState('')
  return (
    <div className="searchbar">
      <input
        ref={ref}
        type="search"
        aria-label="Search"
        placeholder="Search"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter') onSearch(query)
        }}
      />
      <span aria-live="polite">{hitCount > 0 ? `${active + 1} / ${hitCount}` : '0 / 0'}</span>
      <button className="icon-btn" type="button" aria-label="Previous match" disabled={hitCount === 0} onClick={() => onStep(-1)}>
        <Icon name="chevron-up" />
      </button>
      <button className="icon-btn" type="button" aria-label="Next match" disabled={hitCount === 0} onClick={() => onStep(1)}>
        <Icon name="chevron-down" />
      </button>
    </div>
  )
})

export default SearchBar
