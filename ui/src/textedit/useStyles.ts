import { useSyncExternalStore } from 'react'
import { stylesStore } from './styles'

export function useStyles() {
  return useSyncExternalStore(stylesStore.subscribe, stylesStore.get)
}
