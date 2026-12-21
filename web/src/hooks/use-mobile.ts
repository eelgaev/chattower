import { useSyncExternalStore } from "react"

const phone = window.matchMedia("(max-width: 767px)")

export function useIsMobile() {
  return useSyncExternalStore(
    (changed) => {
      phone.addEventListener("change", changed)
      return () => phone.removeEventListener("change", changed)
    },
    () => phone.matches
  )
}
