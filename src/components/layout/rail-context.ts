import { createContext, useContext } from 'react';

export const RailContext = createContext(false);

export function useInsideRail() {
  return useContext(RailContext);
}
